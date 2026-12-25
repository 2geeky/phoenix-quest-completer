//! Optional presence and completion cues. Quest credit still comes from REST.

use std::{cell::{Cell, RefCell}, collections::BTreeMap, rc::Rc};
use crate::{Options, ACTIVE, running, current_user, game_active, jitter, log, now, paused, quest};
use crate::sunbird::plugin::{
   discord_write::{ActivitySuppression, GameSession, start_game_session,
      start_game_session_protected, suppress_game_activity_for},
   log::Level,
   ui::{Sound, play_sound},
};

struct Context {
   account: u64,
   hide: bool,
}

struct Playing {
   held: Option<GameSession>,
   app: u64,
   tail_until: Option<u64>,
}

struct Hidden {
   context: Rc<Context>,
   held: Rc<ActivitySuppression>,
}

struct Pending {
   id: String,
   ticket: Rc<()>,
}

impl Pending {
   fn current(&self, ctx: &Rc<Context>) -> bool {
      current(ctx) && PENDING.with_borrow(|items| items.get(&self.id)
         .is_some_and(|ticket| Rc::ptr_eq(ticket, &self.ticket)))
   }
}

impl Drop for Pending {
   fn drop(&mut self) {
      PENDING.with_borrow_mut(|items| {
         if items.get(&self.id).is_some_and(|ticket| Rc::ptr_eq(ticket, &self.ticket)) {
            items.remove(&self.id);
         }
      });
   }
}

thread_local! {
   static CONTEXT: RefCell<Option<Rc<Context>>> = const { RefCell::new(None) };
   static PLAYING: RefCell<BTreeMap<String, Playing>> = const { RefCell::new(BTreeMap::new()) };
   static PENDING: RefCell<BTreeMap<String, Rc<()>>> = const { RefCell::new(BTreeMap::new()) };
   static FAILED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   static HIDDEN: RefCell<Option<Hidden>> = const { RefCell::new(None) };
   static COMPLETED: Cell<bool> = const { Cell::new(false) };
   static QUEUE_NOTIFIED: Cell<bool> = const { Cell::new(false) };
}

pub fn clear() {
   CONTEXT.set(None);
   PENDING.with_borrow_mut(BTreeMap::clear);
   PLAYING.with_borrow_mut(BTreeMap::clear);
   HIDDEN.set(None);
   FAILED.with_borrow_mut(Vec::clear);
   COMPLETED.set(false);
   QUEUE_NOTIFIED.set(false);
}

pub fn hiding_changed() {
   // Retain the owner until sync can discard tails from a different account.
   CONTEXT.with_borrow_mut(|slot| {
      if let Some(ctx) = slot {
         *ctx = Rc::new(Context { account: ctx.account, hide: ctx.hide });
      }
   });
   PENDING.with_borrow_mut(BTreeMap::clear);
   // Keep tail metadata, but close presence before releasing protection.
   PLAYING.with_borrow_mut(|items| for item in items.values_mut() { item.held.take(); });
   HIDDEN.set(None);
   FAILED.with_borrow_mut(Vec::clear);
}

fn game_running(id: &str) -> bool {
   ACTIVE.with_borrow(|items| items.iter().any(|item| item.id == id && item.kind == quest::Kind::Game
      && item.started && !item.done && !paused(&item.id, &item.name)))
}

fn context() -> Option<Rc<Context>> {
   let Some(account) = current_user().filter(|_| running()) else { clear(); return None; };
   let hide = Options::load().hide_activity;
   if CONTEXT.with_borrow(|slot| slot.as_ref().is_some_and(|ctx| ctx.account != account)) {
      PLAYING.with_borrow_mut(BTreeMap::clear);
      hiding_changed();
      CONTEXT.set(None);
   } else if CONTEXT.with_borrow(|slot| slot.as_ref().is_some_and(|ctx| ctx.hide != hide)) {
      hiding_changed();
      CONTEXT.set(None);
   }
   Some(CONTEXT.with_borrow_mut(|slot|
      Rc::clone(slot.get_or_insert_with(|| Rc::new(Context { account, hide })))))
}

fn current(ctx: &Rc<Context>) -> bool {
   running() && current_user() == Some(ctx.account) && Options::load().hide_activity == ctx.hide
      && CONTEXT.with_borrow(|slot| slot.as_ref().is_some_and(|now| Rc::ptr_eq(now, ctx)))
}

fn wanted(id: &str, ctx: &Rc<Context>) -> bool {
   current(ctx) && (game_active(id, ctx.account) || PLAYING.with_borrow(|items|
      items.get(id).and_then(|item| item.tail_until).is_some_and(|until| until > now())))
}

async fn sync_hidden(ctx: &Rc<Context>, valid: impl Fn() -> bool) -> Result<Option<Rc<ActivitySuppression>>, String> {
   if !valid() { return Err("session changed".into()); }
   if !ctx.hide { return Ok(None); }
   if let Some(held) = HIDDEN.with_borrow(|slot| slot.as_ref().filter(|hidden|
      Rc::ptr_eq(&hidden.context, ctx)).map(|hidden| Rc::clone(&hidden.held))) {
      return Ok(Some(held));
   }
   let result = suppress_game_activity_for(ctx.account).await;
   if !valid() { return Err("session changed".into()); }
   if let Some(held) = HIDDEN.with_borrow(|slot| slot.as_ref().map(|hidden| Rc::clone(&hidden.held))) {
      return Ok(Some(held));
   }
   let held = result?;
   let held = HIDDEN.with_borrow_mut(|slot| {
      Rc::clone(&slot.get_or_insert_with(|| Hidden {
         context: Rc::clone(ctx), held: Rc::new(held),
      }).held)
   });
   Ok(Some(held))
}

async fn prepare_in(id: &str, app: u64, ctx: Rc<Context>) {
   if !wanted(id, &ctx)
      || PLAYING.with_borrow(|items| items.get(id).is_some_and(|item| item.held.is_some()))
      || FAILED.with_borrow(|items| items.iter().any(|item| item == id))
      || PENDING.with_borrow(|items| items.contains_key(id)) { return; }
   let ticket = Rc::new(());
   PENDING.with_borrow_mut(|items| { items.insert(id.to_owned(), Rc::clone(&ticket)); });
   let pending = Pending { id: id.to_owned(), ticket };
   let protection = match sync_hidden(&ctx, || pending.current(&ctx) && wanted(id, &ctx)).await {
      Ok(held) if pending.current(&ctx) && wanted(id, &ctx) => held,
      Ok(_) => return,
      Err(err) => {
         if pending.current(&ctx) && wanted(id, &ctx) {
            PLAYING.with_borrow_mut(BTreeMap::clear);
            FAILED.with_borrow_mut(|items| items.push(id.to_owned()));
            log(Level::Warn, &format!("activity could not be hidden: {err}; local presence stays off"));
         }
         return;
      },
   };
   let result = if let Some(held) = &protection {
      start_game_session_protected(app, held).await
   } else { start_game_session(app).await };
   if !pending.current(&ctx) || !wanted(id, &ctx) { return; }
   match result {
      Ok(held) => PLAYING.with_borrow_mut(|items| {
         let item = items.entry(id.to_owned()).or_insert(Playing { held: None, app, tail_until: None });
         item.held = Some(held);
      }),
      Err(err) => {
         FAILED.with_borrow_mut(|items| items.push(id.to_owned()));
         log(Level::Warn, &format!("local game session unavailable: {err}; REST reporting continues"));
      },
   }
}

pub async fn prepare(id: &str, app: u64, account: u64) {
   let Some(ctx) = context().filter(|ctx| ctx.account == account) else { return; };
   prepare_in(id, app, ctx).await;
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "finite minutes clamped to 0..=8")]
fn tail_ms(minutes: f64, fraction: u64) -> u64 {
   if !minutes.is_finite() { return 0; }
   let maximum = (minutes.clamp(0.0, 8.0) * 60_000.0) as u64;
   maximum * (40 + fraction.min(60)) / 100
}

fn cue(sound: Sound) {
   if Options::load().play_sound && let Err(err) = play_sound(sound) {
      log(Level::Warn, &format!("completion sound: {}", err.name()));
   }
}

pub fn started() { cue(Sound::Complete); }

pub fn completed(id: &str) {
   COMPLETED.set(true);
   QUEUE_NOTIFIED.set(false);
   let options = Options::load();
   let tail = tail_ms(options.play_session_tail, jitter(61));
   let tail = if tail == 0 { 0 } else { tail.saturating_add(crate::random_delay_ms(options.random_delay)) };
   PLAYING.with_borrow_mut(|items| {
      if tail == 0 { items.remove(id); }
      else if let Some(item) = items.get_mut(id) { item.tail_until = Some(now().saturating_add(tail)); }
   });
   cue(Sound::Complete);
}

/// Reuse the host's soft cue for a terminal quest failure. The setting keeps
/// this optional, just like completion sounds.
pub fn failed() {
   cue(Sound::Complete);
}

/// Soft cue for a failed Variety title. It follows the same Play Sound setting
/// as ordinary quest failures.
pub fn variety_failed() {
   cue(Sound::Complete);
}

/// Terminal cue after the Variety run reaches its final selected title.
pub fn variety_finished() {
   cue(Sound::QueueComplete);
}

fn has_game() -> bool {
   PLAYING.with_borrow(|items| !items.is_empty()) || ACTIVE.with_borrow(|items|
      items.iter().any(|item| item.kind == quest::Kind::Game && item.started && !item.done && !paused(&item.id, &item.name)))
}

pub async fn sync() {
   let Some(ctx) = context() else { return; };
   PLAYING.with_borrow_mut(|items| items.retain(|id, item| {
      match item.tail_until { Some(until) => until > now(), None => game_running(id) }
   }));
   PENDING.with_borrow_mut(|items| items.retain(|id, _| wanted(id, &ctx)));

   if has_game() {
      if let Err(err) = sync_hidden(&ctx, || current(&ctx) && has_game()).await {
         if current(&ctx) {
            PLAYING.with_borrow_mut(BTreeMap::clear);
            HIDDEN.set(None);
            log(Level::Warn, &format!("hide activity: {err}; local presence stays off"));
         }
         return;
      }
      if !current(&ctx) { return; }
      let restart: Vec<_> = PLAYING.with_borrow(|items| items.iter()
         .filter(|(_, item)| item.held.is_none()).map(|(id, item)| (id.clone(), item.app)).collect());
      for (id, app) in restart { prepare_in(&id, app, Rc::clone(&ctx)).await; }
   } else { HIDDEN.set(None); }
   let finished = ACTIVE.with_borrow(|items| !items.is_empty() && items.iter().all(|item|
      item.done || matches!(item.kind, quest::Kind::Stream | quest::Kind::Unsupported)));
   if finished && COMPLETED.get() && !QUEUE_NOTIFIED.replace(true) {
      crate::sunbird::plugin::host::sleep(200).await;
      if current(&ctx) { cue(Sound::QueueComplete); }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn tail_stays_in_range_and_rejects_non_finite_values() {
      assert_eq!(tail_ms(2.0, 0), 48_000);
      assert_eq!(tail_ms(2.0, 60), 120_000);
      assert_eq!(tail_ms(-1.0, 60), 0);
      assert_eq!(tail_ms(f64::NAN, 60), 0);
      assert_eq!(tail_ms(f64::INFINITY, 60), 0);
      assert_eq!(tail_ms(1000.0, 1000), 480_000);
   }
}

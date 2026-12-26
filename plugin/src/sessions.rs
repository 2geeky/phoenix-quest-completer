//! Optional presence and completion cues. Quest credit still comes from REST.

use std::{cell::{Cell, RefCell}, collections::BTreeMap, rc::Rc};
use crate::{Options, run_state, running, current_user, game_active, jitter, log, now, paused, quest};
use crate::host::{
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
   run_state().queue(|items| items.iter().any(|item| item.id == id && item.kind == quest::Kind::Game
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

/// Soft cue for a failed badge run. It follows the same Play Sound setting as
/// ordinary quest failures.
pub fn badge_failed() {
   cue(Sound::Complete);
}

/// Terminal cue after the badge run sends its final batch.
pub fn badge_finished() {
   cue(Sound::QueueComplete);
}

fn has_game() -> bool {
   PLAYING.with_borrow(|items| !items.is_empty()) || run_state().queue(|items|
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
   let finished = run_state().queue(|items| !items.is_empty() && items.iter().all(|item|
      item.done || matches!(item.kind, quest::Kind::Stream | quest::Kind::Unsupported)));
   if finished && COMPLETED.get() && !QUEUE_NOTIFIED.replace(true) {
      crate::host::runtime::sleep(200).await;
      if current(&ctx) { cue(Sound::QueueComplete); }
   }
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::{
      Engine, RANDOM_STATE, OptionsKey, on_setting_changed,
      fixtures::item, host::{self, run}, sunbird::plugin::settings::Value,
   };
   use std::{future::Future, pin::Pin};

   fn set(key: &str, value: Value) {
      host::with(|h| h.settings.insert(key.into(), value));
   }
   fn hide_activity(on: bool) { set("hideActivity", Value::Switch(on)); }
   // The tail fraction comes from the clock. Below 997 ms it is the 40% floor.
   fn clock(ms: u64) { host::with(|h| h.clock = ms); }
   fn user(id: impl Into<Option<u64>>) { host::with(|h| h.user = id.into()); }
   fn ready(future: Pin<&mut impl Future<Output = ()>>) -> bool { host::poll(future).is_ready() }
   fn started(id: &str) -> crate::Active {
      let mut active = item(id, quest::Kind::Game);
      active.started = true;
      active
   }
   fn setup() {
      clock(500);
      user(11);
      run_state().engine.set(Engine::Running);
      run_state().begin_tick();
      hide_activity(true);
      set("playSound", Value::Switch(true));
      set("randomDelay", Value::Number(0.0));
      set("playSessionTail", Value::Number(2.0));
      run_state().set_queue(vec![started("q")]);
   }
   fn events() -> Vec<&'static str> {
      host::with(|h| h.events.iter().filter_map(|event| match event.as_str() {
         "hide" => Some("hide"),
         "restore" => Some("restore"),
         "start" => Some("start"),
         "close" => Some("close"),
         _ if event.starts_with("sound") && event.ends_with("QueueComplete") => Some("queue"),
         _ if event.starts_with("sound") => Some("tone"),
         _ => None,
      }).collect())
   }
   fn forget_events() { host::with(|h| h.events.clear()); }

   #[test]
   fn tail_stays_in_range_and_rejects_non_finite_values() {
      assert_eq!(tail_ms(2.0, 0), 48_000);
      assert_eq!(tail_ms(2.0, 60), 120_000);
      assert_eq!(tail_ms(-1.0, 60), 0);
      assert_eq!(tail_ms(f64::NAN, 60), 0);
      assert_eq!(tail_ms(f64::INFINITY, 60), 0);
      assert_eq!(tail_ms(1000.0, 1000), 480_000);
   }

   #[test]
   fn tail_holds_presence_without_progress_then_closes_and_restores() {
      setup();
      run(prepare("q", 123, 11));
      assert_eq!(events(), ["hide", "start"]);
      run_state().queue_mut(|a| a[0].done = true);
      completed("q"); run(sync());
      assert_eq!(events(), ["hide", "start", "tone", "queue"]);
      clock(49_000); run(sync());
      assert_eq!(events(), ["hide", "start", "tone", "queue", "close", "restore"]);
      run(sync()); assert_eq!(events().len(), 6);
   }
   #[test]
   fn stop_releases_tail_and_privacy_immediately() {
      setup();
      run(prepare("q", 123, 11)); completed("q");
      run_state().engine.set(Engine::Stopped); clear();
      assert_eq!(events(), ["hide", "start", "tone", "close", "restore"]);
   }
   #[test]
   fn pause_releases_running_presence_and_disabled_sound_stays_silent() {
      setup();
      set("playSound", Value::Switch(false));
      run(prepare("q", 123, 11)); run_state().set_paused(vec!["q".to_owned()]); run(sync());
      assert_eq!(events(), ["hide", "start", "close", "restore"]);
      completed("q"); assert_eq!(events().len(), 4);
   }
   #[test]
   fn failed_quest_uses_the_optional_soft_sound() {
      setup();
      forget_events();
      failed(); assert_eq!(events(), ["tone"]);
      set("playSound", Value::Switch(false));
      failed(); assert_eq!(events(), ["tone"]);
   }
   #[test]
   fn badge_failed_and_finished_use_the_optional_cues() {
      setup();
      forget_events();
      badge_failed(); badge_finished();
      assert_eq!(events(), ["tone", "queue"]);
      set("playSound", Value::Switch(false));
      badge_failed(); badge_finished();
      assert_eq!(events(), ["tone", "queue"]);
   }
   #[test]
   fn activity_start_plays_the_configured_cue() {
      setup();
      crate::sessions::started(); assert_eq!(events(), ["tone"]);
      set("playSound", Value::Switch(false));
      crate::sessions::started(); assert_eq!(events(), ["tone"]);
   }
   #[test]
   fn session_tail_adds_random_delay_after_its_base_duration() {
      setup();
      set("randomDelay", Value::Number(15.0));
      RANDOM_STATE.set(7); let extra = crate::random_delay_ms(15.0); RANDOM_STATE.set(7);
      assert!(extra > 0);
      run(prepare("q", 123, 11));
      run_state().queue_mut(|a| a[0].done = true); completed("q");
      clock(48_499 + extra); run(sync()); assert!(!events().contains(&"close"));
      clock(48_500 + extra); run(sync()); assert_eq!(events().iter().filter(|e| **e == "close").count(), 1);
   }
   #[test]
   fn account_switch_after_settings_read_never_starts_presence() {
      setup();
      user(Some(22)); run(prepare("q", 123, 11));
      assert!(events().is_empty());
   }
   #[test]
   fn unavailable_ipc_is_not_retried_each_heartbeat() {
      setup();
      host::with(|h| h.session_fails = true);
      run(prepare("q", 123, 11)); run(prepare("q", 123, 11));
      assert_eq!(events(), ["hide", "start"]);
      clear(); assert_eq!(events(), ["hide", "start", "restore"]);
   }
   #[test]
   fn zero_tail_closes_immediately_and_option_change_restores_privacy() {
      setup();
      run(prepare("q", 123, 11));
      hide_activity(false); set("playSessionTail", Value::Number(0.0));
      run(sync()); assert_eq!(events(), ["hide", "start", "close", "restore", "start"]);
      completed("q"); assert_eq!(events(), ["hide", "start", "close", "restore", "start", "close", "tone"]);
   }
   #[test]
   fn missing_identity_closes_before_restore() {
      setup();
      run(prepare("q",123,11)); user(None); run(sync());
      assert_eq!(events(),["hide","start","close","restore"]);
   }
   #[test]
   fn account_change_replaces_owner_before_reuse() {
      setup();
      run(prepare("q",123,11)); user(Some(22));
      run(prepare("q",123,22));
      assert_eq!(events(),["hide","start","close","restore","hide","start"]);
      assert_eq!(host::with(|h| h.publications.clone()),[11,22]); clear();
   }
   #[test]
   fn stop_restart_discards_old_acquisition_without_poisoning_new_run() {
      setup();
      host::with(|h| h.hide_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); clear(); host::with(|h| h.hide_held = false);
      run(prepare("q",123,11)); assert!(ready(old.as_mut()));
      assert_eq!(host::with(|h| h.publications.clone()),[11]); clear();
      assert_eq!(events().iter().filter(|e| **e=="hide").count(),1);
   }
   #[test]
   fn option_change_rejects_pending_hide() {
      setup();
      host::with(|h| h.hide_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); hide_activity(false);
      run(sync()); host::with(|h| h.hide_held = false); assert!(ready(old.as_mut()));
      assert!(host::with(|h| h.publications.is_empty())); clear();
   }
   #[test]
   fn switching_during_hide_publishes_nothing_on_new_account() {
      setup();
      host::with(|h| h.hide_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); user(Some(22)); host::with(|h| h.hide_held = false);
      assert!(ready(old.as_mut())); assert!(host::with(|h| h.publications.is_empty()));
      assert_eq!(host::with(|h| h.hide_calls.clone()),[11]); clear();
   }
   #[test]
   fn switch_during_rpc_has_zero_wrong_account_publications() {
      setup();
      host::with(|h| h.session_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); user(Some(22)); run(sync());
      host::with(|h| h.session_held = false); assert!(ready(old.as_mut()));
      assert!(host::with(|h| h.publications.is_empty()));
      assert_eq!(host::with(|h| h.session_calls.clone()),[11]); clear();
   }
   #[test]
   fn concurrent_same_quest_reserves_only_one_start() {
      setup();
      host::with(|h| h.session_held = true); let mut first=Box::pin(prepare("q",123,11));
      let mut second=Box::pin(prepare("q",123,11));
      assert!(!ready(first.as_mut())); assert!(ready(second.as_mut()));
      assert_eq!(events(),["hide","start"]); host::with(|h| h.session_held = false);
      assert!(ready(first.as_mut())); clear();
      assert_eq!(events(),["hide","start","close","restore"]);
   }
   #[test]
   fn cancelled_future_releases_reservation_and_allows_retry() {
      setup();
      host::with(|h| h.hide_held = true); let mut first=Box::pin(prepare("q",123,11));
      assert!(!ready(first.as_mut())); drop(first); host::with(|h| h.hide_held = false);
      run(prepare("q",123,11)); assert_eq!(events(),["hide","start"]); clear();
   }
   #[test]
   fn late_rpc_failure_does_not_mark_replacement_failed() {
      setup();
      host::with(|h| h.session_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); clear(); host::with(|h| h.session_fails = true); host::with(|h| h.session_held = false);
      assert!(ready(old.as_mut())); host::with(|h| h.session_fails = false); run(prepare("q",123,11));
      assert_eq!(host::with(|h| h.publications.clone()),[11]); clear();
   }
   #[test]
   fn stale_sync_failure_cannot_clear_replacement() {
      setup();
      host::with(|h| h.hide_held = true); let mut old=Box::pin(sync()); assert!(!ready(old.as_mut()));
      clear(); host::with(|h| h.hide_held = false); run(prepare("q",123,11));
      host::with(|h| h.hide_fails = true); assert!(ready(old.as_mut())); host::with(|h| h.hide_fails = false);
      assert_eq!(events(),["hide","start"]); clear();
   }
   #[test]
   fn failed_hiding_never_falls_back_to_unprotected_presence() {
      setup();
      host::with(|h| h.hide_fails = true); run(prepare("q",123,11));
      assert!(events().is_empty()); assert!(host::with(|h| h.publications.is_empty()));
      host::with(|h| h.hide_fails = false); clear(); run(prepare("q",123,11));
      assert_eq!(events(),["hide","start"]); clear();
   }
   #[test]
   fn two_sessions_share_protection_in_both_completion_orders() {
      for reverse in [false,true] {
       setup();
      run_state().queue_mut(|a| a.push(started("r")));
       host::with(|h| h.session_held = true); let mut q=Box::pin(prepare("q",123,11));
       let mut r=Box::pin(prepare("r",456,11));
       assert!(!ready(q.as_mut())); assert!(!ready(r.as_mut())); host::with(|h| h.session_held = false);
       if reverse {assert!(ready(r.as_mut()));assert!(ready(q.as_mut()));}
       else {assert!(ready(q.as_mut()));assert!(ready(r.as_mut()));}
       drop(q); drop(r); clear();
       assert_eq!(events(),["hide","start","start","close","close","restore"]); forget_events();
      }
   }
   #[test]
   fn pause_then_resume_rejects_pending_rpc_and_preserves_new_session() {
      setup();
      host::with(|h| h.session_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); run_state().engine.set(Engine::Stopped); clear(); run_state().engine.set(Engine::Running);
      host::with(|h| h.session_held = false); run(prepare("q",123,11)); assert!(ready(old.as_mut()));
      assert_eq!(events().iter().filter(|e| **e=="close").count(),1);
      clear(); assert_eq!(events().iter().filter(|e| **e=="close").count(),2);
   }
   #[test]
   fn hide_off_then_on_during_rpc_does_not_reuse_old_context() {
      setup();
      host::with(|h| h.session_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); hide_activity(false); run(sync());
      hide_activity(true); run(sync());
      host::with(|h| h.session_held = false); assert!(ready(old.as_mut())); run(prepare("q",123,11));
      clear(); assert_eq!(events().iter().filter(|e| **e=="close").count(),2);
   }
   #[test]
   fn tail_deadline_survives_hide_transition() {
      setup();
      run(prepare("q",123,11)); run_state().queue_mut(|a|a[0].done=true);
      completed("q"); hide_activity(false); run(sync());
      assert!(events().ends_with(&["close","restore","start","queue"]));
      clock(49_000); run(sync()); assert_eq!(events().last(),Some(&"close")); clear();
   }
   #[test]
   fn audio_error_does_not_prevent_cleanup_or_next_operation() {
      setup();
      host::with(|h| h.sound_fails = true); run(prepare("q",123,11));
      completed("q"); clear(); assert!(events().ends_with(&["tone","close","restore"]));
      run(prepare("q",123,11)); assert!(events().ends_with(&["hide","start"])); clear();
   }
   #[test]
   fn per_quest_pause_during_rpc_does_not_replace_resumed_session() {
      setup();
      host::with(|h| h.session_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); run_state().set_paused(vec!["q".to_owned()]); run(sync());
      run_state().set_paused(Vec::new()); host::with(|h| h.session_held = false); run(prepare("q",123,11));
      assert!(ready(old.as_mut())); assert_eq!(events().iter().filter(|e| **e=="close").count(),1);
      clear(); assert_eq!(events().iter().filter(|e| **e=="close").count(),2);
   }
   #[test]
   fn late_acquisition_releases_its_guard_without_waiting_for_another_tick() {
      setup();
      host::with(|h| h.hide_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); clear(); host::with(|h| h.hide_held = false);
      assert!(ready(old.as_mut())); assert_eq!(events(),["hide","restore"]);
   }
   #[test]
   fn old_queue_cue_cannot_sound_in_same_account_restart() {
      setup();
      run_state().queue_mut(|a|a[0].done=true); completed("q");
      host::with(|h| h.sleep_held = true); let mut old=Box::pin(sync()); assert!(!ready(old.as_mut()));
      clear(); run(prepare("q",123,11)); host::with(|h| h.sleep_held = false);
      assert!(ready(old.as_mut())); assert!(!events().contains(&"queue")); clear();
   }
   #[test]
   fn completed_pending_quest_cannot_clear_an_unrelated_session() {
      setup();
      host::with(|h| h.hide_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut())); host::with(|h| h.hide_held = false);
      run_state().queue_mut(|a| {a[0].done=true; a.push(started("r"));});
      run(prepare("r",456,11)); assert!(ready(old.as_mut()));
      assert_eq!(events(),["hide","start"]);
      clear(); assert!(events().ends_with(&["close","restore"]));
   }
   #[test]
   fn concurrent_acquisitions_share_guard_in_both_return_orders() {
      for reverse in [false,true] {
       setup();
      run_state().queue_mut(|a| a.push(started("r")));
       host::with(|h| h.hide_held = true); let mut q=Box::pin(prepare("q",123,11));
       let mut r=Box::pin(prepare("r",456,11));
       assert!(!ready(q.as_mut())); assert!(!ready(r.as_mut())); host::with(|h| h.hide_held = false);
       if reverse {assert!(ready(r.as_mut()));assert!(ready(q.as_mut()));}
       else {assert!(ready(q.as_mut()));assert!(ready(r.as_mut()));}
       drop(q); drop(r); assert_eq!(events(),["hide","start","start"]);
       clear(); assert_eq!(events(),["hide","start","start","close","close","restore"]);
       forget_events();
      }
   }
   #[test]
   fn switch_between_acquisition_and_rpc_is_rejected_before_publication_attempt() {
      setup();
      host::with(|h| h.switch_before_session = Some(22)); run(prepare("q",123,11));
      assert!(host::with(|h| h.session_calls.is_empty())); assert!(host::with(|h| h.publications.is_empty()));
      clear(); assert_eq!(events(),["hide","restore"]);
   }
   #[test]
   fn delayed_hiding_callback_invalidates_pending_rpc_even_if_option_returns_to_same_value() {
      setup();
      host::with(|h| h.session_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut()));
      hide_activity(false);
      hide_activity(true);
      run(on_setting_changed(OptionsKey::HideActivity));
      host::with(|h| h.session_held = false); assert!(ready(old.as_mut()));
      assert_eq!(events().iter().filter(|e| **e=="close").count(),1,
         "pending RPC survived an observed hiding change");
      clear();
   }
   #[test]
   fn hiding_callback_closes_live_tail_before_restore_and_keeps_deadline() {
      setup();
      run(prepare("q",123,11)); run_state().queue_mut(|a|a[0].done=true); completed("q"); clock(20_000);
      run(on_setting_changed(OptionsKey::HideActivity));
      assert_eq!(events(),["hide","start","tone","close","restore","hide","start","queue"]);
      clock(49_000); run(sync());
      assert!(events().ends_with(&["close","restore"])); clear();
   }
   #[test]
   fn hiding_callback_invalidates_pending_acquisition_and_allows_retry() {
      setup();
      host::with(|h| h.hide_held = true); let mut old=Box::pin(prepare("q",123,11));
      assert!(!ready(old.as_mut()));
      let mut callback=Box::pin(on_setting_changed(OptionsKey::HideActivity));
      assert!(!ready(callback.as_mut())); host::with(|h| h.hide_held = false);
      assert!(ready(old.as_mut())); assert!(host::with(|h| h.session_calls.is_empty()));
      assert!(ready(callback.as_mut())); run(prepare("q",123,11));
      assert_eq!(host::with(|h| h.session_calls.len()),1); clear();
   }

   #[test]
   fn hiding_callback_after_account_change_does_not_reopen_previous_tail() {
      setup();
      run(prepare("q",123,11));
      run_state().queue_mut(|a|a[0].done=true); completed("q");
      user(Some(22));
      run(on_setting_changed(OptionsKey::HideActivity));
      assert_eq!(host::with(|h| h.publications.clone()),[11]);
      assert_eq!(host::with(|h| h.session_calls.clone()),[11]);
      clear();
   }
}

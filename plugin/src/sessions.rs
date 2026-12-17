//! Optional presence and completion cues. Quest credit still comes from REST.

use std::{cell::{Cell, RefCell}, collections::BTreeMap};
use crate::{Options, ACTIVE, RUNNING, current_user, game_active, jitter, log, now, paused, quest};
use crate::sunbird::plugin::{
   discord_write::{ActivitySuppression, GameSession, start_game_session, suppress_game_activity},
   log::Level,
   stores::{Cell as StoreCell, sql},
   ui::{Sound, play_sound},
};
use sunbird_sdk::{USER_SETTINGS, UserSettings};

struct Playing {
   _held: GameSession,
   tail_until: Option<u64>,
}

thread_local! {
   static PLAYING: RefCell<BTreeMap<String, Playing>> = const { RefCell::new(BTreeMap::new()) };
   static FAILED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   static HIDDEN: RefCell<Option<ActivitySuppression>> = const { RefCell::new(None) };
   static COMPLETED: Cell<bool> = const { Cell::new(false) };
   static QUEUE_NOTIFIED: Cell<bool> = const { Cell::new(false) };
}

pub fn clear() {
   PLAYING.with_borrow_mut(BTreeMap::clear);
   HIDDEN.set(None);
   FAILED.with_borrow_mut(Vec::clear);
   COMPLETED.set(false);
   QUEUE_NOTIFIED.set(false);
}

fn game_running(id: &str) -> bool {
   ACTIVE.with_borrow(|items| items.iter().any(|item| item.id == id && item.kind == quest::Kind::Game
      && item.started && !item.done && !paused(&item.id, &item.name)))
}

async fn sync_hidden(account: u64) -> bool {
   if !Options::load().hide_activity {
      HIDDEN.set(None);
      return true;
   }
   if HIDDEN.with_borrow(Option::is_some) { return true; }
   let Ok(rows) = sql(USER_SETTINGS.to_owned(), Vec::new()).await else {
      return false;
   };
   if current_user() != Some(account) || !RUNNING.get() { return false; }
   let Some(StoreCell::Blob(proto)) = rows.rows.first().and_then(|row| row.first()) else {
      return false;
   };
   match suppress_game_activity(UserSettings::new(proto).shows_current_game().unwrap_or(true)) {
      Ok(held) => { HIDDEN.set(Some(held)); true },
      Err(err) => { log(Level::Warn, &format!("hide activity: {err}")); false },
   }
}

pub async fn prepare(id: &str, app: u64, account: u64) {
   if PLAYING.with_borrow(|items| items.contains_key(id)) || FAILED.with_borrow(|items| items.iter().any(|item| item == id)) {
      return;
   }
   if !sync_hidden(account).await {
      log(Level::Warn, "activity could not be hidden; local presence stays off");
      FAILED.with_borrow_mut(|items| items.push(id.to_owned()));
      return;
   }
   if !game_active(id, account) { return; }
   match start_game_session(app).await {
      Ok(held) if game_active(id, account) => {
         PLAYING.with_borrow_mut(|items| { items.insert(id.to_owned(), Playing { _held: held, tail_until: None }); });
      },
      Ok(_) => {},
      Err(err) => {
         FAILED.with_borrow_mut(|items| items.push(id.to_owned()));
         log(Level::Warn, &format!("local game session unavailable: {err}; REST reporting continues"));
      },
   }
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

pub fn completed(id: &str) {
   COMPLETED.set(true);
   QUEUE_NOTIFIED.set(false);
   let tail = tail_ms(Options::load().play_session_tail, jitter(61));
   PLAYING.with_borrow_mut(|items| {
      if tail == 0 { items.remove(id); }
      else if let Some(item) = items.get_mut(id) { item.tail_until = Some(now().saturating_add(tail)); }
   });
   cue(Sound::Complete);
}

pub async fn sync() {
   PLAYING.with_borrow_mut(|items| items.retain(|id, item| {
      RUNNING.get() && match item.tail_until { Some(until) => until > now(), None => game_running(id) }
   }));
   let has_game = PLAYING.with_borrow(|items| !items.is_empty()) || ACTIVE.with_borrow(|items|
      items.iter().any(|item| item.kind == quest::Kind::Game && item.started && !item.done && !paused(&item.id, &item.name)));
   if has_game && RUNNING.get() {
      if let Some(account) = current_user() && !sync_hidden(account).await {
         PLAYING.with_borrow_mut(BTreeMap::clear);
      }
   } else { HIDDEN.set(None); }
   let finished = ACTIVE.with_borrow(|items| !items.is_empty() && items.iter().all(|item|
      item.done || matches!(item.kind, quest::Kind::Stream | quest::Kind::Unsupported)));
   if finished && COMPLETED.get() && !QUEUE_NOTIFIED.replace(true) {
      crate::sunbird::plugin::host::sleep(200).await;
      if RUNNING.get() { cue(Sound::QueueComplete); }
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

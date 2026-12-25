//! OrionQuests for Sunbird: enrolls quests, advances the REST-completable
//! task types, and claims rewards. Ported from nyxxbit/discord-quest-completer
//! (MIT, Copyright (c) 2026 Gabriel Bertolassi, Copyright (c) 2026 nyxxbit).

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::BTreeMap,
   future::Future,
   pin::Pin,
   task::Poll,
};

use exports::sunbird::plugin::ui_handler;

use sunbird::plugin::{
   commands::{
      Argument,
      Choice as OptionChoice,
      Command,
      CommandOption,
      CommandShape,
      Outcome,
      Invocation,
      OptionKind,
      OptionValue,
      Value as CommandValue,
      ChoiceValue,
      declare_command,
      Suggestion,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   log::{
      Level,
      write,
   },
   types::Place,
   ui::{
      Panel,
      PanelButton,
      PanelProgress,
      UserPanel,
      add_user_panel,
      toast,
   },
};

mod achievement;
mod cooldown;
mod progress;
mod quest;
mod traffic;
mod sessions;
mod variety;

/// How often the quest list is refetched.
const SCAN_MS: u64 = 30_000;
/// Upstream's per-task failure cap.
const MAX_FAILURES: u32 = 5;
/// Keep the bypass guidance visible long enough to read, then let the panel
/// return to the compact failure count on its next refresh.
const BYPASS_HINT_MS: u64 = 120_000;
/// The host adds an overflow marker to subtitle rows, but title text is cut
/// directly. Keep the title within the card and mark omitted details here.
const PANEL_TITLE_LIMIT: usize = 32;
/// Upstream's slider ranges: game 1 to 3, video 1 to 4.
const MAX_GAME_CONCURRENCY: usize = 3;
const MAX_VIDEO_CONCURRENCY: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Command,
   Tick,
   Sessions,
   Pause,
   Resume,
   Stop,
   Details,
   Settings,
   Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Engine {
   Stopped,
   Running,
   Finished,
   Paused(u64),
}

#[derive(Clone, Copy)]
enum Scan {
   Idle,
   Busy,
   Failed,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "autoStart",
      title = "Start on load",
      description = "Run the engine as soon as the plugin loads",
      default = false
   )]
   auto_start:          bool,
   #[setting(
      key = "autoEnroll",
      title = "Enroll quests",
      description = "Accept quests before running them",
      default = false
   )]
   auto_enroll:         bool,
   #[setting(
      key = "orbQuestsOnly",
      title = "Orb quests only",
      description = "Leave quests without an Orb reward alone",
      default = false
   )]
   orb_quests_only:     bool,
   #[setting(
      key = "hideActivity",
      title = "Hide Activity",
      description = "Hide game activity while game quests and session tails run. Restore the previous value after Stop or plugin unload",
      default = false
   )]
   hide_activity: bool,
   #[setting(
      key = "randomDelay",
      title = "Random Delay",
      description = "Maximum extra delay in seconds for parallel starts and session tails (0-3600)",
      default = 15.0
   )]
   random_delay: f64,
   #[setting(
      key = "varietyGapSeconds",
      title = "Variety Wait Between Games",
      description = "Seconds to wait between Variety games in each slot (0-3600). Default 20",
      default = 20.0
   )]
   variety_gap_seconds: f64,
   #[setting(
      key = "varietySecondsPerGame",
      title = "Variety Seconds per Game",
      description = "Seconds per game in Variety (1-3600). Default 60. Applies to the next run. Short sessions may not earn badge credit",
      default = 60.0
   )]
   variety_seconds_per_game: f64,
   #[setting(
      key = "varietyKnownGames",
      title = "Variety Games Already Credited",
      description = "Known games already credited by Discord (0-101). Use while the badge count is delayed",
      default = 0.0
   )]
   variety_known_games: f64,
   #[setting(
      key = "varietyGameConcurrency",
      title = "Variety Game Concurrency",
      description = "How many Variety games run at once (1-3). Applies to the next run",
      default = 2.0
   )]
   variety_game_concurrency: f64,
   #[setting(
      key = "playSessionTail",
      title = "Play Session Tail",
      description = "Keep local Rich Presence after a game quest completes for 40-100% of this many minutes (0-8). Sends no additional progress requests. Stop clears it immediately",
      default = 2.0
   )]
   play_session_tail: f64,
   #[setting(
      key = "gameConcurrency",
      title = "Game Concurrency",
      description = "How many game, activity and achievement quests run at once (1-3)",
      default = 1.0
   )]
   game_concurrency:    f64,
   #[setting(
      key = "videoConcurrency",
      title = "Video Concurrency",
      description = "How many video quests run at once (1-4; higher finishes faster)",
      default = 2.0
   )]
   video_concurrency:   f64,
   #[setting(
      key = "tryToClaimReward",
      title = "Try To Claim Reward",
      description = "Claim a quest automatically once it completes, which can show a captcha",
      default = false
   )]
   try_to_claim_reward: bool,
   #[setting(
      key = "achievementBypass",
      title = "Achievement bypass",
      description = "Use the OAuth and discordsays path for achievement quests that refuse heartbeats",
      default = false
   )]
   achievement_bypass:  bool,
   #[setting(
      key = "verbose",
      title = "Verbose Logging",
      description = "Log each task write",
      default = false
   )]
   verbose:             bool,
   #[setting(
      key = "playSound",
      title = "Play Sound",
      description = "Play a soft tone when an activity starts, completes or fails and three ascending tones when the queue finishes",
      default = false
   )]
   play_sound: bool,
   #[setting(
      key = "notify",
      title = "Notify",
      description = "Toast when a quest completes",
      default = true
   )]
   notify:              bool,
}

#[derive(Clone)]
struct Active {
   id:          String,
   name:        String,
   key:         String,
   target:      i64,
   app_id:      Option<String>,
   kind:        quest::Kind,
   /// Whether this quest holds a lane slot for its whole run, as upstream's
   /// scheduler lanes do. A per-quest pause releases the slot. Queue pause retains it.
   started:     bool,
   progress:    i64,
   next_due:    u64,
   last_post:   u64,
   video_suspended_at: Option<u64>,
   failures:    u32,
   done:        bool,
   completed:   bool,
   claimed:     bool,
   /// Whether the one automatic claim attempt already settled.
   claim_attempted: bool,
   orbs:        quest::Orbs,
   sealed:      Option<String>,
   bypass_tried: bool,
   note:        String,
}

impl Active {
   fn video_timestamp(&self, stamp: u64) -> f64 {
      (self.progress as f64 + (stamp.saturating_sub(self.last_post) as f64) / 1000.0)
         .min(self.target as f64)
   }

   fn start_slot(&mut self, stamp: u64) {
      if self.kind == quest::Kind::Video {
         self.last_post = match self.video_suspended_at.take() {
            Some(since) => self.last_post.saturating_add(stamp.saturating_sub(since)),
            None => stamp,
         };
      }
      self.started = true;
   }

   fn pause_slot(&mut self, stamp: u64) {
      if self.started && self.kind == quest::Kind::Video {
         self.video_suspended_at = Some(stamp);
      }
      self.started = false;
   }

   fn preserve_slot_state(&mut self, current: &Self) {
      self.started = current.started;
      self.video_suspended_at = current.video_suspended_at;
      if current.video_suspended_at.is_some() { self.last_post = current.last_post; }
   }
}

thread_local! {
   static ACCOUNT: Cell<Option<u64>> = const { Cell::new(None) };
   static ENGINE: Cell<Engine> = const { Cell::new(Engine::Stopped) };
   // Only the deferred engine loop can begin a tick. A quick resume must
   // never reactivate a request left over from the previous tick.
   static CANCELLED: Cell<bool> = const { Cell::new(false) };
   static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
   static PAUSED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   static SKIPPED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   static STREAM_KEY: RefCell<Option<String>> = const { RefCell::new(None) };
   static DETAILS: Cell<bool> = const { Cell::new(false) };
   static SCAN: Cell<Scan> = const { Cell::new(Scan::Idle) };
   static LAST_SCAN: Cell<u64> = const { Cell::new(0) };
   static INITIAL_STARTS: Cell<[(usize, u64); 2]> = const { Cell::new([(0, 0); 2]) };
   static RANDOM_STATE: Cell<u64> = const { Cell::new(0) };
   /// Expiry for the short achievement-bypass hint in the progress bar.
   static BYPASS_HINT_UNTIL: Cell<u64> = const { Cell::new(0) };
   static COMMAND: RefCell<Option<Vec<Command>>> = const { RefCell::new(None) };
   /// The status card next to the account controls, present for the plugin's lifetime.
   static PANEL: RefCell<Option<UserPanel>> = const { RefCell::new(None) };
   /// Until when the debug preview keeps the card up, in epoch milliseconds.
   static PREVIEW_UNTIL: Cell<u64> = const { Cell::new(0) };
   /// Whether the card is currently on screen, so idle ticks skip the host.
   static PANEL_SHOWN: Cell<bool> = const { Cell::new(false) };
}

fn log(level: Level, text: &str) {
   write(level, &format!("phoenix-quests: {text}"));
}

pub(crate) fn log_info(text: &str) {
   log(Level::Info, text);
}

fn jitter(span: u64) -> u64 {
   // Deterministic, so a tick loop never needs a random source.
   (now() / 997) % span.max(1)
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss,
   reason = "finite seconds are clamped to 0..=3600")]
fn random_delay_ms(seconds: f64) -> u64 {
   if !seconds.is_finite() { return 0; }
   let maximum = (seconds.clamp(0.0, 3_600.0) * 1_000.0) as u64;
   if maximum == 0 { return 0; }
   RANDOM_STATE.with(|state| {
      let mut value = state.get();
      if value == 0 { value = now() ^ current_user().unwrap_or(1) ^ 0x9e37_79b9_7f4a_7c15; }
      value ^= value << 13;
      value ^= value >> 7;
      value ^= value << 17;
      state.set(value);
      value % (maximum + 1)
   })
}

fn paused(id: &str, name: &str) -> bool {
   PAUSED.with_borrow(|paused| {
      paused.iter().any(|item| {
         item == id || name.to_lowercase().contains(&item.to_lowercase())
      })
   })
}

fn pause_slot_stamp() -> u64 {
   match ENGINE.get() { Engine::Paused(since) => since, _ => now() }
}

fn skipped(id: &str) -> bool {
   SKIPPED.with_borrow(|skipped| skipped.iter().any(|item| item == id))
}

fn progress_of(quest: &quest::Quest, key: &str) -> i64 {
   quest
      .progress
      .iter()
      .find(|(name, _)| name == key)
      .map_or(0, |(_, value)| *value)
}

/// Channel membership rarely changes, and building a key may walk 20 guilds,
/// so one success is reused for the session.
async fn cached_stream_key() -> Result<String, String> {
   if let Some(key) = STREAM_KEY.with_borrow(Clone::clone) {
      return Ok(key);
   }
   let key = quest::stream_key().await?;
   if !tick_active() { return Err("Queue inactive".to_owned()); }
   STREAM_KEY.with_borrow_mut(|slot| *slot = Some(key.clone()));
   Ok(key)
}

fn store(active: Active) {
   if !tick_active() { return; }
   let (completed, failed) = ACTIVE.with_borrow_mut(|active_list| {
      if let Some(slot) = active_list.iter_mut().find(|item| item.id == active.id) {
         // A stale response must not reclaim a slot released by a quest filter.
         let started = slot.started;
         let completed = (active.completed && !slot.completed).then(|| active.id.clone());
         let failed = (active.done && !active.completed && !slot.done)
            .then(|| format!("{} failed: {}", active.name, active.note));
         *slot = active;
         slot.started = started;
         return (completed, failed);
      }
      (None, None)
   });
   if let Some(id) = completed { sessions::completed(&id); }
   if let Some(reason) = failed {
      // The panel only counts failures, so the log is where the reason lives.
      log(Level::Warn, &reason);
      sessions::failed();
   }
}

fn done(id: &str, note: &str, completed: bool) {
   if !tick_active() { return; }
   let mut newly_failed = false;
   let mut failed_name = String::new();
   let newly_completed = ACTIVE.with_borrow_mut(|active_list| {
      if let Some(active) = active_list.iter_mut().find(|item| item.id == id) {
         let newly_completed = completed && !active.completed;
         newly_failed = !completed && !active.done;
         active.done = true;
         active.completed |= completed;
         active.note = note.to_owned();
         if newly_failed { failed_name = active.name.clone(); }
         return newly_completed;
      }
      false
   });
   if newly_completed { sessions::completed(id); }
   if newly_failed {
      log(Level::Warn, &format!("{failed_name} failed: {note}"));
      if note.contains("turn off achievement bypass") {
         BYPASS_HINT_UNTIL.set(now().saturating_add(BYPASS_HINT_MS));
      }
      sessions::failed();
   }
}

fn status_text() -> String {
   if let Some(run) = variety::snapshot() {
      let mut lines = vec![title(), format!("{}/{} · {} failed", run.number, run.total, run.failed)];
      if let Some(name) = run.name { lines.push(format!("🎮 {name}")); }
      if let Some(advice) = run.advice { lines.push(advice.to_owned()); }
      if let Some(error) = run.error { lines.push(error); }
      if let Some(seconds) = run.eta_seconds { lines.push(format!("ETA: {}", estimate(seconds))); }
      return lines.join("\n");
   }
   ACTIVE.with_borrow(|items| {
      let queue = Queue::new(items);
      let stamp = now();
      let mut lines = vec![title(), queue.summary(stamp, false)];
      let (left, total) = queue.counts();
      if total > 0 {
         lines.push(format!("{}/{} done     {} failed", queue.completed.len(), total, queue.failed.len()));
      }
      let mut section = |name: &str, rows: Vec<String>| {
         if !rows.is_empty() {
            lines.push(format!("\n{name}"));
            lines.extend(rows);
         }
      };
      let name = |item: &&Active| format!("{} {}", task_label(item.kind), item.name);
      let active = queue.video.held.iter().chain(&queue.game.held);
      let waiting = queue.video.waiting.iter().chain(&queue.game.waiting);
      if left > 0 {
         let mut rows: Vec<_> = active.map(|item| task_line(item, stamp, &item.name)).collect();
         if running() {
            section("ACTIVE", std::mem::take(&mut rows));
         }
         rows.extend(queue.paused.iter().map(name));
         section("PAUSED", rows);
         section("QUEUED", waiting.map(name).collect());
      }
      let filters = PAUSED.with_borrow(Clone::clone);
      section("PAUSE FILTERS", filters);
      section("FAILED", queue.failed.iter().map(|item| format!("{} · {}", name(item), item.note)).collect());
      section("COMPLETED", queue.completed.iter().map(name).collect());
      section("UNSUPPORTED", queue.unsupported.iter().map(|item| {
         format!("{}\n  {} · {}", item.name, unsupported_reason(&item.key), item.key)
      }).collect());
      lines.join("\n")
   })
}

fn running() -> bool {
   ENGINE.get() == Engine::Running
}

fn tick_active() -> bool {
   running() && !CANCELLED.get()
}

fn title() -> String {
   if let Some(run) = variety::snapshot() {
      return format!("Phoenix Variety · {}", run.state.label());
   }
   let state = match ENGINE.get() {
      Engine::Running => "Running",
      Engine::Paused(_) => "Paused",
      Engine::Stopped => "Stopped",
      Engine::Finished => "Finished",
   };
   format!("Phoenix Quests · {state}")
}

fn unsupported_reason(key: &str) -> &'static str {
   match key {
      "PLAY_ON_PLAYSTATION" => "Requires PlayStation",
      "PLAY_ON_XBOX" => "Requires Xbox",
      "ACHIEVEMENT_IN_GAME" => "Requires an in-game achievement",
      _ if key.starts_with("STREAM") => "Requires streaming",
      _ => "No supported task",
   }
}

fn is_unsupported(kind: quest::Kind) -> bool {
   matches!(kind, quest::Kind::Stream | quest::Kind::Unsupported)
}

fn unsupported_summary(keys: impl Iterator<Item = String>) -> String {
   let mut counts = BTreeMap::new();
   let mut total = 0;
   for key in keys {
      *counts.entry(key).or_insert(0) += 1;
      total += 1;
   }
   if total == 0 {
      return String::new();
   }
   let mut summary = format!("{total} unsupported quests");
   for (key, count) in counts {
      summary.push_str(&format!("\n{key}: {count}"));
   }
   summary
}

fn task_label(kind: quest::Kind) -> &'static str {
   match kind {
      quest::Kind::Video => "🍿",
      quest::Kind::Game => "🎮",
      quest::Kind::Activity => "Activity",
      quest::Kind::Achievement => "Achievement",
      quest::Kind::Stream | quest::Kind::Unsupported => "Unsupported",
   }
}

/// Time to the numeric target, assuming one second of credit per second.
fn remaining(active: &Active, stamp: u64) -> Option<u64> {
   if active.failures > 0 || active.progress < 0 || active.progress >= active.target {
      return None;
   }
   match active.key.as_str() {
      "WATCH_VIDEO" | "WATCH_VIDEO_ON_MOBILE" | "PLAY_ON_DESKTOP" | "PLAY_ACTIVITY" => {
         let seconds = u64::try_from(active.target - active.progress).ok()?;
         Some(seconds.max(active.next_due.saturating_sub(stamp).div_ceil(1_000)))
      },
      _ => None,
   }
}

fn estimate(seconds: u64) -> String {
   let minutes = seconds.div_ceil(60);
   match seconds {
      0..60 => "<1m".to_owned(),
      60..3600 => format!("~{minutes}m"),
      _ => format!("~{}h {:02}m", minutes / 60, minutes % 60),
   }
}

#[derive(Default)]
struct Lane<'a> {
   held: Vec<&'a Active>,
   waiting: Vec<&'a Active>,
}

impl Lane<'_> {
   fn duration(&self, limit: usize, stamp: u64) -> Option<u64> {
      if self.held.len() > limit {
         return None;
      }
      let mut slots = vec![0u64; limit];
      for (slot, active) in slots.iter_mut().zip(&self.held) {
         *slot = remaining(active, stamp)?;
      }
      // Reserve held slots first, even when waiting entries come first in the queue.
      for active in &self.waiting {
         let slot = slots.iter_mut().min()?;
         *slot = slot.checked_add(remaining(active, stamp)?)?;
      }
      slots.into_iter().max()
   }
}

fn task_line(active: &Active, stamp: u64, name: &str) -> String {
   let label = task_label(active.kind);
   let progress = if active.target > 0 {
      let value = i128::from(active.progress.clamp(0, active.target));
      format!("{}%", value * 100 / i128::from(active.target))
   } else {
      "?".to_owned()
   };
   let mut line = format!("{label} {progress} · {name}");
   if running() && let Some(seconds) = remaining(active, stamp) {
      line.push_str(&format!(" · ⌛ {seconds}s"));
   }
   line
}

fn slot_line(active: &Active, stamp: u64) -> String {
   let suffix = if running() {
      remaining(active, stamp).map(|seconds| format!(" · ⌛ {seconds}s")).unwrap_or_default()
   } else { String::new() };
   let prefix = format!("{} {} · ", task_label(active.kind), task_progress(active));
   let limit = 40usize.saturating_sub(prefix.chars().count() + suffix.chars().count());
   let name = short_name_dots(&active.name, limit.max(4));
   format!("{prefix}{name}{suffix}")
}

fn task_progress(active: &Active) -> String {
   if active.target > 0 {
      let value = i128::from(active.progress.clamp(0, active.target));
      format!("{}%", value * 100 / i128::from(active.target))
   } else { "?".to_owned() }
}

fn short_name(name: &str, limit: usize) -> String {
   let mut chars = name.chars().map(|ch| if ch.is_control() { ' ' } else { ch });
   let mut short: String = chars.by_ref().take(limit).collect();
   if chars.next().is_some() {
      short.push('…');
   }
   short
}

fn short_name_dots(name: &str, limit: usize) -> String {
   let clean = name.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect::<String>();
   if clean.chars().count() <= limit { return clean; }
   let keep = limit.saturating_sub(3);
   format!("{}...", clean.chars().take(keep).collect::<String>())
}

fn scan_line(stamp: u64) -> String {
   let delay = LAST_SCAN.get().saturating_add(SCAN_MS).saturating_sub(stamp).div_ceil(1_000);
   match SCAN.get() {
      Scan::Busy => "Scanning…".to_owned(),
      Scan::Failed => format!("Retry in {delay}s"),
      Scan::Idle if LAST_SCAN.get() == 0 || delay == 0 => "Scan due".to_owned(),
      Scan::Idle => format!("Scan in {delay}s"),
   }
}

#[derive(Default)]
struct Queue<'a> {
   video: Lane<'a>,
   game: Lane<'a>,
   completed: Vec<&'a Active>,
   failed: Vec<&'a Active>,
   unsupported: Vec<&'a Active>,
   paused: Vec<&'a Active>,
   orbs: i64,
   video_limit: usize,
   game_limit: usize,
}

impl<'a> Queue<'a> {
   fn new(items: &'a [Active]) -> Self {
      let options = Options::load();
      let mut queue = Self {
         video_limit: lane_limit(options.video_concurrency, MAX_VIDEO_CONCURRENCY),
         game_limit: lane_limit(options.game_concurrency, MAX_GAME_CONCURRENCY),
         ..Self::default()
      };
      for item in items {
         if is_unsupported(item.kind) {
            if !item.completed { queue.unsupported.push(item); }
         } else if item.completed {
            queue.completed.push(item);
         } else if item.done {
            queue.failed.push(item);
         } else if paused(&item.id, &item.name) {
            queue.paused.push(item);
         } else {
            if !item.claimed {
               // A premium quote alone does not establish account eligibility.
               queue.orbs = queue.orbs.saturating_add(item.orbs.base);
            }
            let lane = if item.kind == quest::Kind::Video { &mut queue.video } else { &mut queue.game };
            if item.started { lane.held.push(item); } else { lane.waiting.push(item); }
         }
      }
      queue
   }

   fn counts(&self) -> (usize, usize) {
      let left = self.video.held.len() + self.video.waiting.len()
         + self.game.held.len() + self.game.waiting.len() + self.paused.len();
      (left, left + self.completed.len() + self.failed.len())
   }

   fn append_orbs(&self, line: &mut String) {
      if self.orbs > 0 {
         line.push_str(&format!(" · 🔮 {} left", self.orbs));
      }
   }

   fn summary(&self, stamp: u64, panel: bool) -> String {
      let (left, total) = self.counts();
      let mut line = if total == 0 {
         "Queue empty".to_owned()
      } else if left == 0 {
         if self.failed.is_empty() { "Queue complete" } else { "Queue ended" }.to_owned()
      } else if left == self.paused.len() {
         format!("Queue paused · {left} left")
      } else {
         format!("{left} left")
      };
      if running() && left > 0 && self.paused.is_empty()
         && let Some(video) = self.video.duration(self.video_limit, stamp)
         && let Some(game) = self.game.duration(self.game_limit, stamp)
      {
         line.push_str(&format!(" · {}", estimate(video.max(game))));
      }
      if panel && running() {
         line.push_str(&format!(" · {}", scan_line(stamp)));
      } else if !panel || matches!(ENGINE.get(), Engine::Paused(_)) {
         self.append_orbs(&mut line);
      }
      line
   }
}

fn queue_finished(items: &[Active]) -> bool {
   let queue = Queue::new(items);
   let (left, total) = queue.counts();
   total > 0 && left == 0
}

#[expect(
   clippy::cast_precision_loss,
   reason = "the panel bar takes a fraction of a small quest count"
)]
fn panel_view(active_list: &[Active]) -> Panel {
   if let Some(run) = variety::snapshot() {
      return variety_panel(&run);
   }
   let expanded = DETAILS.get();
   let stamp = now();
   let queue = Queue::new(active_list);
   let (_, total) = queue.counts();
   let completed = queue.completed.len();
   let failed = queue.failed.len();
   let bypass_hint = BYPASS_HINT_UNTIL.get() > stamp
      && queue.failed.iter().any(|item| item.note.contains("turn off achievement bypass"));
   let value = panel_progress_value(active_list);
   let (left, _) = queue.counts();
   let wait = cooldown::until(current_user()).saturating_sub(stamp).div_ceil(1_000);
   let mut title = match ENGINE.get() {
      Engine::Finished if failed == 0 => "Completed".to_owned(),
      Engine::Finished => "Queue ended".to_owned(),
      Engine::Paused(_) => "Paused".to_owned(),
      Engine::Stopped => "Stopped".to_owned(),
      Engine::Running if matches!(SCAN.get(), Scan::Failed) => "Scan failed · Retry pending".to_owned(),
      Engine::Running if total == 0 && matches!(SCAN.get(), Scan::Busy) => "Scanning…".to_owned(),
      Engine::Running if total > 0 && left == 0 => "Completed".to_owned(),
      Engine::Running => "Running".to_owned(),
   };
   let eta = if running() && left > 0 && queue.paused.is_empty() {
      queue.video.duration(queue.video_limit, stamp)
         .zip(queue.game.duration(queue.game_limit, stamp))
         .map(|(video, game)| estimate(video.max(game)))
   } else { None };
   let mut lines = Vec::new();
   if expanded {
      if matches!(ENGINE.get(), Engine::Running) {
         title.push_str(&format!(" · 🍿 {}/{} · 🎮 {}/{}",
            queue.video.held.len(), queue.video_limit, queue.game.held.len(), queue.game_limit));
         queue.append_orbs(&mut title);
      }
      for active in queue.game.held.iter().chain(&queue.video.held) {
         lines.push(slot_line(active, stamp));
      }
   }
   if wait > 0 && matches!(ENGINE.get(), Engine::Running) {
      if expanded {
         lines.push(format!("🔒 Signups in {}:{:02}", wait / 60, wait % 60));
      } else {
         title.push_str(&format!(" · 🔒 Signups in {}:{:02}", wait / 60, wait % 60));
      }
   }
   let buttons = panel_buttons(ENGINE.get(), expanded);
   let compact_state = match ENGINE.get() {
      Engine::Running if matches!(SCAN.get(), Scan::Failed) => "scan failed · retry pending",
      Engine::Running if total > 0 && left == 0 => "completed",
      Engine::Running => "running",
      Engine::Paused(_) => "paused",
      Engine::Finished if failed == 0 => "completed",
      Engine::Finished => "queue ended",
      Engine::Stopped => "stopped",
   };
   let compact_line = if wait > 0 && matches!(ENGINE.get(), Engine::Running) {
      format!("{compact_state} · 🔒 Signups in {}:{:02}", wait / 60, wait % 60)
   } else {
      compact_state.to_owned()
   };
   let compact_running = matches!(ENGINE.get(), Engine::Running);
   Panel {
      image: None,
      title: if expanded || !compact_running { short_name(&title, PANEL_TITLE_LIMIT) } else { String::new() },
      subtitle: if expanded { lines.join("\n") } else { compact_line },
      progress: (total > 0).then(|| PanelProgress {
         value,
         start: if failed > 0 {
            let summary = format!("{completed}/{total} · {failed} failed");
            if bypass_hint { format!("{summary} · turn off achievement bypass") } else { summary }
         } else { format!("{completed}/{total}") },
         end: eta.unwrap_or_default(),
      }),
      buttons,
   }
}

fn panel_buttons(state: Engine, expanded: bool) -> Vec<PanelButton> {
   let button = |tag: Hook, label: &str| PanelButton {
      tag: tag.into(),
      label: label.to_owned(),
      icon: None,
      active: false,
   };
   let mut buttons = vec![button(Hook::Details, if expanded { "Less" } else { "Details" })];
   match state {
      Engine::Running => buttons.push(button(Hook::Pause, "Pause")),
      Engine::Paused(_) => {
         buttons.push(button(Hook::Stop, "Stop"));
         buttons.push(button(Hook::Resume, "Resume"));
      },
      Engine::Stopped | Engine::Finished => buttons.push(button(Hook::Close, "Close")),
   }
   buttons
}

fn variety_buttons(state: Engine) -> Vec<PanelButton> {
   let button = |tag: Hook, label: &str| PanelButton {
      tag: tag.into(),
      label: label.to_owned(),
      icon: None,
      active: false,
   };
   let mut buttons = vec![button(Hook::Settings, "Settings")];
   match state {
      Engine::Running => buttons.push(button(Hook::Pause, "Pause")),
      Engine::Paused(_) => {
         buttons.push(button(Hook::Stop, "Stop"));
         buttons.push(button(Hook::Resume, "Resume"));
      },
      Engine::Stopped | Engine::Finished => buttons.push(button(Hook::Close, "Close")),
   }
   buttons
}

fn variety_panel(run: &variety::Snapshot) -> Panel {
   let expanded = DETAILS.get();
   let state = match run.state {
      variety::State::Running | variety::State::Loading => Engine::Running,
      variety::State::Paused => Engine::Paused(0),
      variety::State::Completed | variety::State::Failed => Engine::Finished,
   };
   let mut footer = format!("{}/{}", run.number, run.total);
   if run.failed > 0 { footer.push_str(&format!(" · {} failed", run.failed)); }
   if let Some(advice) = run.advice { footer.push_str(&format!(" · {advice}")); }
   footer = short_name_dots(&footer, if expanded { 72 } else { 34 });
   let state_line = format!("variety · {}", run.state.label().to_lowercase());
   let detail = run.waiting_seconds.map(|seconds| format!("⌛ Waiting · {seconds}s"))
      .or_else(|| run.name.as_ref().map(|name| {
         let suffix = run.game_seconds.map(|seconds| format!(" · ⌛ {seconds}s")).unwrap_or_default();
         let limit = 40usize.saturating_sub(4 + suffix.chars().count());
         format!("🎮 {}{suffix}", short_name_dots(name, limit.max(4)))
      }))
      .unwrap_or_default();
   Panel {
      image: None,
      title: state_line,
      subtitle: detail,
      progress: Some(PanelProgress {
         value: run.progress,
         start: footer,
         end: if run.state == variety::State::Paused { String::new() }
            else { run.eta_seconds.map(estimate).unwrap_or_default() },
      }),
      buttons: variety_buttons(state),
   }
}

fn panel_progress_value(active_list: &[Active]) -> f32 {
   let mut total = 0.0_f64;
   let mut current = 0.0_f64;
   for item in active_list.iter().filter(|item| !is_unsupported(item.kind)) {
      let target = item.target.max(1) as f64;
      total += target;
      let progress = if item.completed {
         target
      } else if item.done {
         0.0
      } else {
         item.progress.clamp(0, item.target.max(0)) as f64
      };
      current += progress.min(target);
   }
   if total == 0.0 { 0.0 } else { (current / total) as f32 }
}

fn draw_panel() {
   let visible = ENGINE.get() != Engine::Stopped
      || variety::present()
      || now() < PREVIEW_UNTIL.get();
   if !visible && !PANEL_SHOWN.get() {
      return;
   }
   if !visible {
      DETAILS.set(false);
   }
   PANEL_SHOWN.set(visible);
   PANEL.with_borrow(|panel| {
      let Some(panel) = panel else {
         return;
      };
      if visible {
         panel.update(Some(&ACTIVE.with_borrow(|items| panel_view(items))));
      } else {
         panel.update(None);
      }
   });
}

fn start() {
   if variety::present() {
      variety::resume();
      draw_panel();
      return;
   }
   if ACCOUNT.get().is_none() { ACCOUNT.set(current_user()); }
   match ENGINE.replace(Engine::Running) {
      Engine::Paused(since) => {
         let elapsed = now().saturating_sub(since);
         INITIAL_STARTS.update(|mut lanes| {
            for (count, due) in &mut lanes { if *count > 0 { *due = due.saturating_add(elapsed); } }
            lanes
         });
         ACTIVE.with_borrow_mut(|items| {
            for item in items {
               // Paused time earns no video progress.
               if item.video_suspended_at.is_none() {
                  item.last_post = item.last_post.saturating_add(elapsed);
               }
               item.next_due = item.next_due.saturating_add(elapsed);
            }
         });
      },
      Engine::Finished => {
         INITIAL_STARTS.set([(0, 0); 2]);
         // A new run starts from the server's current uncompleted quests.
         // Terminal entries from the previous run must not inflate its count.
         ACTIVE.set(Vec::new());
         DETAILS.set(true);
         LAST_SCAN.set(0);
         BYPASS_HINT_UNTIL.set(0);
      },
      Engine::Stopped => {
         INITIAL_STARTS.set([(0, 0); 2]);
         DETAILS.set(true);
         LAST_SCAN.set(0);
         BYPASS_HINT_UNTIL.set(0);
      },
      Engine::Running => return,
   }
   PREVIEW_UNTIL.set(0);
   draw_panel();
}

fn pause_queue() {
   if variety::present() {
      variety::pause();
      draw_panel();
      return;
   }
   if running() {
      ENGINE.set(Engine::Paused(now()));
      CANCELLED.set(true);
      sessions::clear();
      SCAN.set(Scan::Idle);
      draw_panel();
   }
}

fn stop() {
   ENGINE.set(Engine::Stopped);
   CANCELLED.set(true);
   sessions::clear();
   variety::clear();
   PREVIEW_UNTIL.set(0);
   ACTIVE.set(Vec::new());
   PAUSED.set(Vec::new());
   SKIPPED.set(Vec::new());
   STREAM_KEY.set(None);
   LAST_SCAN.set(0);
   INITIAL_STARTS.set([(0, 0); 2]);
   SCAN.set(Scan::Idle);
   BYPASS_HINT_UNTIL.set(0);
   draw_panel();
}

async fn quest_types() -> Result<String, String> {
   let account = current_user().ok_or("no confirmed account for the quest scan")?;
   let quests = quest::fetch().await?;
   if current_user() != Some(account) {
      return Err("account changed during quest scan".to_owned());
   }
   let orb_only = Options::load().orb_quests_only;
   let keys = quests
      .iter()
      .filter(|quest| {
         !quest.completed && !quest.claimed
            && (!orb_only || quest.orbs.any())
            && !skipped(&quest.id)
            && !paused(&quest.id, &quest.name)
      })
      .filter_map(quest::pick)
      .filter(|task| is_unsupported(task.kind))
      .map(|task| task.key);
   let summary = unsupported_summary(keys);
   Ok(if summary.is_empty() { "0 unsupported quests".to_owned() } else { summary })
}

fn variety_busy() -> bool {
   variety::snapshot().is_some_and(|run|
      matches!(run.state, variety::State::Loading | variety::State::Running | variety::State::Paused))
}

async fn start_variety(mode: variety::StartMode) -> String {
   if !matches!(ENGINE.get(), Engine::Stopped | Engine::Finished) || variety_busy() {
      return "Stop or close the current run before starting Variety".to_owned();
   }
   stop();
   ACCOUNT.set(current_user());
   DETAILS.set(true);
   let options = Options::load();
   let result = variety::start(options.variety_seconds_per_game, options.variety_gap_seconds, options.variety_game_concurrency, mode).await;
   draw_panel();
   match result {
      Ok(()) => match mode {
         variety::StartMode::Fresh => "Variety started a fresh 0/101 run".to_owned(),
         variety::StartMode::Resume => "Variety resumed with the remaining distinct games".to_owned(),
      },
      Err(error) => format!("Variety: {error}"),
   }
}

async fn refresh() -> Result<bool, String> {
   let account = current_user().ok_or("no confirmed account for the quest scan")?;
   let quests = quest::fetch().await?;
   if !tick_active() { return Ok(false); }
   if current_user() != Some(account) {
      return Err("account changed during quest scan".to_owned());
   }
   let options = Options::load();
   let stamp = now();
   let mut active_list = ACTIVE.with_borrow(|active| active.clone());
   active_list.retain(|item| item.done || quests.iter().any(|quest| quest.id == item.id));

   let mut with_tasks = 0usize;
   let mut runnable = 0usize;
   let mut enrolled_count = 0usize;
   let mut claimed_count = 0usize;
   let mut newly_completed = Vec::new();
   let mut pending = false;
   for (index, quest) in quests.iter().enumerate() {
      if !quest.tasks.is_empty() {
         with_tasks += 1;
      }
      if quest.enrolled {
         enrolled_count += 1;
      }
      if quest.claimed {
         claimed_count += 1;
         if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
            active.claimed = true;
         }
      }
      if !quest.claimed && paused(&quest.id, &quest.name) { pending = true; }
      if quest.claimed || skipped(&quest.id) || paused(&quest.id, &quest.name) {
         continue;
      }
      let Some(task) = quest::pick(quest) else {
         continue;
      };
      runnable += usize::from(!is_unsupported(task.kind));
      if options.orb_quests_only && !quest.orbs.any() {
         continue;
      }
      if is_unsupported(task.kind) {
         let note = unsupported_reason(&task.key);
         if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
            active.orbs = quest.orbs;
            active.key = task.key;
            active.kind = task.kind;
            active.completed = quest.completed;
            if !active.done {
               active.note = note.to_owned();
            }
         } else {
            active_list.push(Active {
               id: quest.id.clone(),
               name: quest.name.clone(),
               key: task.key,
               target: task.target,
               app_id: task.app_id,
               kind: task.kind,
               started: false,
               progress: 0,
               next_due: u64::MAX,
               last_post: stamp,
               video_suspended_at: None,
               failures: 0,
               done: false,
               completed: quest.completed,
               claimed: false,
               claim_attempted: false,
               orbs: quest.orbs,
               sealed: quest.sealed.clone(),
               bypass_tried: false,
               note: note.to_owned(),
            });
         }
         continue;
      }

      let mut enrolled = quest.enrolled;
      if !enrolled && !quest.completed && options.auto_enroll {
         // Discord's enroll route is one shared bucket. A 429 answers for every
         // quest, so wait out its `retry_after` without holding up the scan or
         // the quests already enrolled.
         if now() < cooldown::until(current_user()) {
            pending = true;
            continue;
         }
         let response = quest::enroll(quest, options.verbose, account).await;
         if let Ok(response) = &response && response.status == 429 {
            let wait = traffic::cooldown(response).unwrap_or(60_000);
            cooldown::record(account, now().saturating_add(wait))?;
         }
         if !tick_active() { return Ok(false); }
         if current_user() != Some(account) {
            return Err("account changed during enrollment".to_owned());
         }
         match response {
            Ok(response) if (200..300).contains(&response.status) => enrolled = true,
            Ok(response) if matches!(response.status, 403 | 404 | 410) => {
               SKIPPED.with_borrow_mut(|skipped| skipped.push(quest.id.clone()));
               continue;
            },
            Ok(response) if response.status == 429 => {
               pending = true;
               let wait = traffic::cooldown(&response).unwrap_or(60_000);
               log(
                  Level::Warn,
                  &format!(
                     "enroll {}: rate limited, next enroll in {}s",
                     quest.name,
                     wait.div_ceil(1_000)
                  ),
               );
               continue;
            },
            Ok(response) => {
               log(
                  Level::Warn,
                  &format!("enroll {} returned HTTP {}", quest.name, response.status),
               );
            },
            Err(err) => log(Level::Warn, &format!("enroll {}: {err}", quest.name)),
         }
      }
      if !enrolled {
         pending |= options.auto_enroll && !quest.completed;
         continue;
      }

      let progress = progress_of(quest, &task.key);
      if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
         active.name = quest.name.clone();
         active.orbs = quest.orbs;
         active.key = task.key.clone();
         active.target = task.target;
         active.app_id = task.app_id.clone();
         active.kind = task.kind;
         active.progress = active.progress.max(progress);
         if quest.completed {
            if !active.completed { newly_completed.push(active.id.clone()); }
            active.done = true;
            active.completed = true;
            active.note = "completed".to_owned();
         }
      } else {
         active_list.push(Active {
            id: quest.id.clone(),
            name: quest.name.clone(),
            key: task.key,
            target: task.target,
            app_id: task.app_id,
            kind: task.kind,
            started: false,
            progress,
            next_due: stamp + 1_500 + (index as u64 % 3) * 1_200,
            last_post: stamp,
            video_suspended_at: None,
            failures: 0,
            done: quest.completed,
            completed: quest.completed,
            claimed: quest.claimed,
            claim_attempted: false,
            orbs: quest.orbs,
            sealed: quest.sealed.clone(),
            bypass_tried: false,
            note: if quest.completed {
               "completed".to_owned()
            } else {
               String::new()
            },
         });
      }
   }
   LAST_SCAN.set(stamp);
   ACTIVE.with_borrow(|current| {
      for item in &mut active_list {
         if let Some(latest) = current.iter().find(|latest| latest.id == item.id) {
            item.preserve_slot_state(latest);
         }
      }
   });
   ACTIVE.set(active_list);
   for id in newly_completed { sessions::completed(&id); }
   let queued = ACTIVE.with_borrow(Vec::len);
   log(
      Level::Info,
      &format!(
         "scan: {} quests, {with_tasks} with tasks, {runnable} runnable, \
          {enrolled_count} enrolled, {claimed_count} claimed, {queued} queued",
         quests.len()
      ),
   );
   if with_tasks == 0 && !quests.is_empty() && let Some(sample) = quest::first_config() {
      log(Level::Warn, &format!("scan sample: {sample}"));
   }
   Ok(!pending)
}

async fn claim_done() {
   if !Options::load().try_to_claim_reward {
      return;
   }
   let pending = ACTIVE.with_borrow(|active_list| {
      active_list
         .iter()
         .filter(|item| item.done && item.completed && !item.claimed)
         .filter(|item| !item.claim_attempted)
         .cloned()
         .collect::<Vec<_>>()
   });
   for active in pending {
      ACTIVE.with_borrow_mut(|active_list| {
         if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
            item.claim_attempted = true;
         }
      });
      let quest = quest::Quest {
         id: active.id.clone(),
         name: active.name.clone(),
         enrolled: true,
         completed: true,
         claimed: false,
         orbs: active.orbs,
         tasks: Vec::new(),
         progress: Vec::new(),
         sealed: active.sealed.clone(),
      };
      let result = quest::claim(&quest).await;
      if !tick_active() { return; }
      match result {
         Ok(claim) if claim.claimed => {
            ACTIVE.with_borrow_mut(|active_list| {
               if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
                  item.claimed = true;
                  item.note = "claimed".to_owned();
               }
            });
            if Options::load().notify {
               toast(&format!("Claimed · {}", short_name(&active.name, 24)));
            }
         },
         Ok(claim) if claim.captcha => {
            done(&active.id, "claim needs a captcha", false);
         },
         Ok(claim) => {
            done(
               &active.id,
               claim.message.as_deref().unwrap_or("claim failed"),
              false,
            );
         },
         Err(err) => done(&active.id, &err, false),
      }
   }
}

/// A rejected achievement heartbeat, or no channel to build a stream key
/// from, cannot credit the task. Use the OAuth fallback when enabled, or mark
/// a terminal failure when it is disabled.
async fn achievement_fallback(active: &Active, bypass: bool, reason: &str) {
   if !bypass {
      // The heartbeat path has already exhausted its retries. Keep this
      // terminal when bypass is disabled so the queue cannot spin forever at
      // zero progress. The panel adds the same short hint to the failure row.
      done(&active.id, &format!("{reason} · turn off achievement bypass"), false);
      return;
   }
   if active.bypass_tried {
      done(&active.id, "the achievement bypass failed before", false);
      return;
   }
   let mut next = active.clone();
   next.bypass_tried = true;
   store(next);
   let Some(app_id) = active.app_id.clone() else {
      done(&active.id, "achievement quest has no application", false);
      return;
   };
   let result = achievement::bypass(&active.id, &app_id, active.target).await;
   if !tick_active() { return; }
   match result {
      Ok(()) => {
         done(&active.id, &format!("achievement bypassed ({})", active.name), true);
         if Options::load().notify {
            toast(&format!("Completed · {}", short_name(&active.name, 24)));
         }
      },
      Err(err) => done(&active.id, &err, false),
   }
}

/// Keep retry accounting tied to credited progress, not to a numeric response.
/// Discord can return `value: 0` repeatedly while refusing to credit a beat.
fn apply_heartbeat_progress(next: &mut Active, active: &Active, value: Option<i64>) {
   match value {
      Some(value) => {
         next.progress = next.progress.max(value);
         next.failures = if next.progress > active.progress {
            0
         } else {
            active.failures.saturating_add(1)
         };
      },
      None => next.failures = active.failures.saturating_add(1),
   }
}

fn game_active(id: &str, account: u64) -> bool {
   tick_active()
      && current_user() == Some(account)
      && ACTIVE.with_borrow(|items| {
         items.iter().any(|item| {
            item.id == id && item.started && !item.done && !paused(&item.id, &item.name)
         })
      })
}

async fn play_game(active: Active, stamp: u64) {
   let Some(account) = current_user() else {
      return;
   };
   if !game_active(&active.id, account) {
      return;
   }
   let Some(app_id) = active.app_id.as_deref().filter(|id| {
      id.parse::<u64>().is_ok_and(|id| id != 0)
   }) else {
      done(&active.id, "desktop play needs a valid application id", false);
      return;
   };
   sessions::prepare(&active.id, app_id.parse().unwrap_or(0), account).await;
   if !game_active(&active.id, account) { return; }
   let response = quest::play(&active.id, &active.key, app_id, account, false).await;
   if !game_active(&active.id, account) {
      return;
   }
   match response {
      Ok(progress) if (200..300).contains(&progress.status) => {
         let mut next = active.clone();
         next.last_post = stamp;
         next.next_due = stamp + 60_000;
         if let Some(value) = progress.value {
            next.progress = next.progress.max(value);
         }
         next.failures = if next.progress > active.progress {
            0
         } else {
            active.failures + 1
         };
         if progress.completed {
            // End the reporting session. Completion comes from Discord's
            // completed_at, even if this final best-effort request fails.
            let _ = quest::play(&active.id, &active.key, app_id, account, true).await;
            if !game_active(&active.id, account) {
               return;
            }
            next.done = true;
            next.completed = true;
            next.note = "completed".to_owned();
            if Options::load().notify {
               toast(&format!("Completed · {}", short_name(&next.name, 24)));
            }
         } else if next.failures >= MAX_FAILURES {
            next.done = true;
            next.note = "Discord did not confirm desktop play progress".to_owned();
         }
         store(next);
      },
      Ok(progress) => fail(active, stamp, &format!("desktop play HTTP {}", progress.status)),
      Err(err) => fail(active, stamp, &err),
   }
}

async fn process(index: usize, stamp: u64) {
   let Some(active) = ACTIVE.with_borrow(|active_list| active_list.get(index).cloned()) else {
      return;
   };
   if active.done || active.next_due > stamp || paused(&active.id, &active.name) {
      return;
   }
   let options = Options::load();
   match active.kind {
      quest::Kind::Game => play_game(active, stamp).await,
      quest::Kind::Video => {
         let timestamp = active.video_timestamp(stamp);
         if options.verbose {
            log(Level::Info, &format!("video {} at {timestamp:.1}s", active.name));
         }
         let result = quest::video(&active.id, &active.key, timestamp).await;
         if !tick_active() || paused(&active.id, &active.name)
            || !ACTIVE.with_borrow(|items| items.iter().any(|item| item.id == active.id && item.started))
         { return; }
         match result {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               next.progress = progress.value.unwrap_or(timestamp as i64);
               next.last_post = stamp;
               next.failures = 0;
               next.next_due = stamp + 7_000 + jitter(2_500);
               if !progress.completed && next.progress >= next.target {
                  next.failures = active.failures + 1;
                  if next.failures >= MAX_FAILURES {
                     next.done = true;
                     next.note = "Discord did not confirm video completion".to_owned();
                  }
               }
               if progress.completed {
                  next.done = true;
                  next.completed = true;
                  next.note = "completed".to_owned();
                  if options.notify {
                     toast(&format!("Completed · {}", short_name(&next.name, 24)));
                  }
               }
               store(next);
            },
            Ok(progress) => fail(active, stamp, &format!("video HTTP {}", progress.status)),
            Err(err) => fail(active, stamp, &err),
         }
      },
      quest::Kind::Activity => {
         let result = cached_stream_key().await;
         if !tick_active() { return; }
         let stream_key = match result {
            Ok(key) => key,
            Err(err) => {
               fail(active, stamp, &err);
               return;
            },
         };
         let terminal = active.progress >= active.target;
         if options.verbose {
            log(Level::Info, &format!("heartbeat {} ({terminal})", active.name));
         }
         let result = quest::heartbeat(
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await;
         if !tick_active() { return; }
         match result {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               next.last_post = stamp;
               next.next_due = stamp + 19_000 + jitter(3_000);
               apply_heartbeat_progress(&mut next, &active, progress.value);
               if terminal {
                  next.done = true;
                  next.completed = true;
                  next.note = "completed".to_owned();
                  if options.notify {
                     toast(&format!("Completed · {}", short_name(&next.name, 24)));
                  }
               } else if next.progress >= next.target {
                  // Discord expects one last beat marked terminal after the
                  // target is reached.
                  next.next_due = stamp + 500;
                  next.note = "sending the terminal beat".to_owned();
               } else if next.failures >= MAX_FAILURES {
                  next.done = true;
                  next.note = "Discord stopped crediting heartbeats".to_owned();
               }
               store(next);
            },
            Ok(progress) => fail(active, stamp, &format!("heartbeat HTTP {}", progress.status)),
            Err(err) => fail(active, stamp, &err),
         }
      },
      quest::Kind::Achievement => {
         let result = cached_stream_key().await;
         if !tick_active() { return; }
         let stream_key = match result {
            Ok(key) => key,
            Err(err) => {
               achievement_fallback(&active, options.achievement_bypass, &err).await;
               return;
            },
         };
         let terminal = active.progress >= active.target;
         let result = quest::heartbeat(
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await;
         if !tick_active() { return; }
         match result {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               next.last_post = stamp;
               next.next_due = stamp + 19_000 + jitter(3_000);
               apply_heartbeat_progress(&mut next, &active, progress.value);
               if terminal {
                  next.done = true;
                  next.completed = true;
                  next.note = "completed".to_owned();
                  if options.notify {
                     toast(&format!("Completed · {}", short_name(&next.name, 24)));
                  }
               } else if next.progress >= next.target {
                  // Discord expects one last beat marked terminal after the
                  // target is reached.
                  next.next_due = stamp + 500;
                  next.note = "sending the terminal beat".to_owned();
               } else if next.failures >= MAX_FAILURES {
                  // Upstream treats exhausted heartbeat retries as a reason to
                  // try the Discord Says path, not as a dead quest.
                  achievement_fallback(
                     &active,
                     options.achievement_bypass,
                     "heartbeat credited nothing",
                  )
                  .await;
                  return;
               }
               store(next);
            },
            Ok(progress) => {
               if terminal {
                  // The target was already credited. Upstream ignores a failed
                  // terminal beat and completes locally instead of falling
                  // into the OAuth path.
                  let mut next = active.clone();
                  next.done = true;
                  next.completed = true;
                  next.note = "completed".to_owned();
                  if options.notify {
                     toast(&format!("Completed · {}", short_name(&next.name, 24)));
                  }
                  store(next);
                  return;
               }
               let routing = matches!(progress.status, 400 | 403 | 404 | 409 | 410);
               if routing || active.failures + 1 >= MAX_FAILURES {
                  achievement_fallback(
                     &active,
                     options.achievement_bypass,
                     &format!("heartbeat HTTP {}", progress.status),
                  )
                  .await;
               } else {
                  fail(active, stamp, &format!("heartbeat HTTP {}", progress.status));
               }
            },
            Err(err) => {
               if terminal {
                  let mut next = active.clone();
                  next.done = true;
                  next.completed = true;
                  next.note = "completed".to_owned();
                  if options.notify {
                     toast(&format!("Completed · {}", short_name(&next.name, 24)));
                  }
                  store(next);
               } else if active.failures + 1 >= MAX_FAILURES {
                  achievement_fallback(&active, options.achievement_bypass, &err).await;
               } else {
                  fail(active, stamp, &err);
               }
            },
         }
      },
      quest::Kind::Stream | quest::Kind::Unsupported => {
         done(
            &active.id,
            "this task needs game presence, which this plugin cannot send",
            false,
         );
      },
   }
}

fn fail(active: Active, stamp: u64, reason: &str) {
   let mut next = active;
   next.failures += 1;
   next.next_due = stamp + 5_000 + jitter(5_000);
   next.note = reason.to_owned();
   if next.failures >= MAX_FAILURES {
      next.done = true;
      next.note = format!("giving up: {reason}");
   }
   store(next);
}

/// One quest's work for this tick.
type Job = Pin<Box<dyn Future<Output = ()>>>;

/// Awaits every queued job on the guest's executor, waking the whole batch
/// when any of them makes progress.
async fn join_all(mut jobs: Vec<Job>) {
   std::future::poll_fn(|context| {
      jobs.retain_mut(|job| job.as_mut().poll(context).is_pending());
      if jobs.is_empty() {
         Poll::Ready(())
      } else {
         Poll::Pending
      }
   })
   .await;
}

/// Upstream floors a lane's configured limit; Sunbird's settings take free
/// text, so clamp it to the upstream slider range as well.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "a finite setting is floored and clamped to a small lane cap"
)]
fn lane_limit(value: f64, cap: usize) -> usize {
   if value.is_finite() {
      (value.floor() as usize).clamp(1, cap)
   } else {
      1
   }
}

fn initial_start_allowed(lane: (usize, u64), limit: usize, stamp: u64) -> bool {
   lane.0 == 0 || lane.0 >= limit || stamp >= lane.1
}

fn record_initial_start(lane: &mut (usize, u64), limit: usize, stamp: u64, extra: u64) {
   if lane.0 < limit { *lane = (lane.0 + 1, stamp.saturating_add(45_000).saturating_add(extra)); }
}

async fn tick() {
   let stamp = now();
   let mut settled_scan = false;
   if stamp.saturating_sub(LAST_SCAN.get()) >= SCAN_MS {
      SCAN.set(Scan::Busy);
      draw_panel();
      let result = refresh().await;
      if !tick_active() { return; }
      match result {
         Err(err) => {
            SCAN.set(Scan::Failed);
            log(Level::Warn, &format!("scan: {err}"));
            LAST_SCAN.set(stamp);
         },
         Ok(settled) => { SCAN.set(Scan::Idle); settled_scan = settled; },
      }
   }
   claim_done().await;
   if !tick_active() { return; }
   let stamp = now();
   let options = Options::load();
   if settled_scan && ACTIVE.with_borrow(|items| queue_finished(items)) {
      ENGINE.set(Engine::Finished);
      sessions::clear();
      draw_panel();
      return;
   }
   let video_limit = lane_limit(options.video_concurrency, MAX_VIDEO_CONCURRENCY);
   let game_limit = lane_limit(options.game_concurrency, MAX_GAME_CONCURRENCY);
   let mut jobs: Vec<Job> = Vec::new();
   let mut starts = 0;
   let mut initial = INITIAL_STARTS.get();
   ACTIVE.with_borrow_mut(|active_list| {
      // A quest holds its lane slot until it settles, as upstream's lanes do,
      // so the limit is the number of quests in flight, not the number of
      // writes one tick starts.
      let mut held_video = 0usize;
      let mut held_game = 0usize;
      for active in active_list.iter() {
         if active.done
            || !active.started
            || paused(&active.id, &active.name)
            || matches!(
               active.kind,
               quest::Kind::Stream | quest::Kind::Unsupported
            )
         {
            continue;
         }
         if active.kind == quest::Kind::Video {
            held_video += 1;
         } else {
            held_game += 1;
         }
      }
      let mut free_video = video_limit.saturating_sub(held_video);
      let mut free_game = game_limit.saturating_sub(held_game);
      for (index, active) in active_list.iter_mut().enumerate() {
         if active.done
            || active.next_due > stamp
            || paused(&active.id, &active.name)
            || matches!(
               active.kind,
               quest::Kind::Stream | quest::Kind::Unsupported
            )
         {
            continue;
         }
         if !active.started {
            let free = if active.kind == quest::Kind::Video {
               &mut free_video
            } else {
               &mut free_game
            };
            if *free == 0 { continue; }
            let lane = usize::from(active.kind != quest::Kind::Video);
            let limit = if lane == 0 { video_limit } else { game_limit };
            if !initial_start_allowed(initial[lane], limit, stamp) { continue; }
            record_initial_start(&mut initial[lane], limit, stamp, random_delay_ms(options.random_delay));
            *free -= 1;
            active.start_slot(stamp);
            starts += 1;
         }
         jobs.push(Box::pin(process(index, stamp)));
      }
   });
   INITIAL_STARTS.set(initial);
   for _ in 0..starts { sessions::started(); }
   if !jobs.is_empty() { draw_panel(); }
   join_all(jobs).await;
}

struct PhoenixQuests;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, http, gateway],
   description: "Desktop play, video and activity quest progress (OrionQuests fork)",
   version: "0.3.3",
   min_sunbird: "2026.12.17.1900",
   author: "2geeky (Rust fork)",
   source: "https://github.com/2geeky/phoenix-quest-completer",
   platform: "desktop",
)]
impl Plugin for PhoenixQuests {
   async fn init() -> Result<(), String> {
      ACCOUNT.set(current_user());
      let action_choices = ["start", "stop", "status", "preview", "types", "debug", "variety", "pause", "resume"]
         .into_iter()
         .map(|name| OptionChoice {
            name:  name.to_owned(),
            value: ChoiceValue::Text(name.to_owned()),
         })
         .collect();
      let shape = CommandShape::Options(vec![
         CommandOption {
            name:        "action".to_owned(),
            description: "Choose a queue action".to_owned(),
            kind:        OptionKind::Text,
            required:    true,
            choices:     action_choices,
            ..Default::default()
         },
         CommandOption {
            name:        "quest".to_owned(),
            description: "Quest ID or name for pause and resume; enter resume for Variety".to_owned(),
            kind:        OptionKind::Text,
            required:    false,
            autocomplete: true,
            ..Default::default()
         },
      ]);
      let mut commands = Vec::new();
      for name in ["orion", "phoenix"] {
         commands.push(
            declare_command(
               Hook::Command.into(),
               name,
               "Completes Discord quests",
               None,
               &shape,
            )
            .map_err(|err| format!("{err:?}"))?,
         );
      }
      COMMAND.set(Some(commands));
      match add_user_panel(None) {
         Ok(panel) => {
            PANEL.with_borrow_mut(|slot| *slot = Some(panel));
            log(Level::Info, "status panel ready");
         },
         Err(err) => log(
            Level::Warn,
            &format!("no status panel on this build: {}", err.name()),
         ),
      }
      let options = Options::load();
      if options.auto_start {
         start();
      }
      // All queue states share one pair of deferred loops.
      defer(Hook::Tick.into(), 0);
      defer(Hook::Sessions.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag == Hook::Sessions {
         loop {
            sleep(1_000).await;
            sessions::sync().await;
         }
      }
      if tag != Hook::Tick {
         return;
      }
      loop {
         sleep(1_000).await;
         if variety::present() {
            variety::tick().await;
         } else if running() {
            CANCELLED.set(false);
            tick().await;
         }
         draw_panel();
      }
   }

   async fn command_with(tag: Hook, arguments: Vec<Argument>, _place: Place) -> Outcome {
      if tag != Hook::Command {
         return Outcome::None;
      }
      let mut action = String::new();
      let mut target = String::new();
      for argument in arguments {
         match (argument.name.as_str(), argument.value) {
            ("action", CommandValue::Text(text)) => action = text,
            ("resume" | "quest", CommandValue::Text(text)) => target = text,
            _ => {},
         }
      }
      match action.trim().to_lowercase().as_str() {
         "start" => {
            if variety::snapshot().is_some_and(|run|
               matches!(run.state, variety::State::Completed | variety::State::Failed))
            {
               return Outcome::Reply(start_variety(variety::StartMode::Fresh).await);
            }
            start();
            Outcome::Reply(title())
         },
         "stop" => {
            stop();
            Outcome::Reply("Phoenix Quests stopped".to_owned())
         },
         "variety" => {
            let mode = if target.trim().eq_ignore_ascii_case("resume") {
               variety::StartMode::Resume
            } else {
               variety::StartMode::Fresh
            };
            Outcome::Reply(start_variety(mode).await)
         },
         "status" => Outcome::Reply(status_text()),
         "types" => Outcome::Reply(match quest_types().await {
            Ok(summary) => summary,
            Err(err) => format!("types: {err}"),
         }),
         "preview" => {
            PREVIEW_UNTIL.set(now() + 15_000);
            draw_panel();
            Outcome::Reply("Status card previewed for 15 seconds".to_owned())
         },
         "debug" => match quest::snapshot().await {
            Ok(snapshot) => Outcome::Reply(format!(
               "scanned {}, tasks {}, runnable {}, enrolled {}, claimed {}, orb {}\n{}",
               snapshot.scanned,
               snapshot.with_tasks,
               snapshot.runnable,
               snapshot.enrolled,
               snapshot.claimed,
               snapshot.orb_quests,
               snapshot.sample.unwrap_or_else(|| "no sample".to_owned())
            )),
            Err(err) => Outcome::Reply(format!("debug: {err}")),
         },
         "pause" => {
            if target.trim().is_empty() {
               pause_queue();
               return Outcome::Reply(title());
            }
            let needle = target.trim().to_owned();
            PAUSED.with_borrow_mut(|paused| paused.push(needle.clone()));
            let stamp = pause_slot_stamp();
            ACTIVE.with_borrow_mut(|active_list| {
               for active in active_list {
                  if !active.done
                     && (active.id == needle
                        || active
                           .name
                           .to_lowercase()
                           .contains(&needle.to_lowercase()))
                  {
                     active.pause_slot(stamp);
                  }
               }
            });
            sessions::sync().await;
            draw_panel();
            Outcome::Reply(format!("Paused {}", target.trim()))
         },
         "resume" => {
            if target.trim().is_empty() {
               if matches!(ENGINE.get(), Engine::Paused(_)) || variety::present() { start(); }
               return Outcome::Reply(title());
            }
            PAUSED.with_borrow_mut(|paused| {
               paused.retain(|item| !target.to_lowercase().contains(&item.to_lowercase()));
            });
            draw_panel();
            Outcome::Reply(format!("Resumed {}", target.trim()))
         },
         _ => Outcome::Reply(
            "usage: /orion or /phoenix start | stop | status | preview | types | debug | variety [resume] | pause [quest] | resume [quest]"
               .to_owned(),
         ),
      }
   }

   async fn option_suggestions(
      _tag: Hook,
      invocation: Invocation,
      option: String,
      typed: String,
      _place: Place,
   ) -> Vec<Suggestion> {
      if option != "quest" || !invocation.arguments.iter().any(|argument|
         argument.name == "action"
            && matches!(&argument.value, OptionValue::Text(value) if value.eq_ignore_ascii_case("variety")))
      {
         return Vec::new();
      }
      let typed = typed.trim().to_lowercase();
      if "resume".starts_with(&typed) {
         vec![Suggestion { label: "Resume".to_owned(), value: "resume".to_owned() }]
      } else {
         Vec::new()
      }
   }

   async fn invoked(tag: Hook, invocation: Invocation, place: Place) -> Outcome {
      let arguments = invocation.arguments.into_iter().filter_map(|argument| {
         let value = match argument.value {
            OptionValue::Text(text) => CommandValue::Text(text),
            _ => return None,
         };
         Some(Argument { name: argument.name, value })
      }).collect();
      Self::command_with(tag, arguments, place).await
   }

   async fn account_switched(user: u64) {
      // A delayed startup notification can name the account we already use.
      let previous = ACCOUNT.replace(Some(user));
      if previous.is_none() || previous == Some(user) { return; }
      let had_queue = !matches!(ENGINE.get(), Engine::Stopped) || variety::present();
      stop();
      if had_queue {
         toast("Phoenix Quests stopped after an account switch. Restart Sunbird before starting again.");
      }
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      if key == OptionsKey::HideActivity {
         sessions::hiding_changed();
         variety::hiding_changed();
         sessions::sync().await;
      }
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      if !matches!(event, ui_handler::Event::Press) {
         return;
      }
      match tag {
         Hook::Settings => {
            toast("Open Plugins and select Phoenix Quests settings");
         },
         Hook::Details => {
            DETAILS.set(!DETAILS.get());
            draw_panel();
         },
         Hook::Close if variety::snapshot().is_some_and(|run|
            matches!(run.state, variety::State::Completed | variety::State::Failed)) => stop(),
         Hook::Stop if variety::snapshot().is_some_and(|run| run.state == variety::State::Paused) => stop(),
         Hook::Resume if variety::snapshot().is_some_and(|run| run.state == variety::State::Paused) => start(),
         Hook::Close if matches!(ENGINE.get(), Engine::Stopped | Engine::Finished) => {
            stop();
         },
         Hook::Pause => pause_queue(),
         Hook::Resume if matches!(ENGINE.get(), Engine::Paused(_)) => start(),
         Hook::Stop if matches!(ENGINE.get(), Engine::Paused(_)) => {
            stop();
            toast("Phoenix Quests stopped");
         },
         _ => {},
      }
   }

   /// The debug shell's `POST /plugins/phoenix-quests/press` reaches this; with
   /// `preview` it shows the card for 15 seconds without running a quest.
   async fn setting_pressed(key: String) {
      if key != "preview" {
         return;
      }
      PREVIEW_UNTIL.set(now() + 15_000);
      draw_panel();
   }
}

#[cfg(test)]
mod regression_tests {
   #[test]
   fn video_clock_excludes_queue_and_single_quest_pause() {
      let mut video = pending("Video", quest::Kind::Video, 300, false);
      video.last_post = 1_000;
      video.start_slot(46_000);
      assert_eq!(video.video_timestamp(46_000), 0.0);
      video.progress = 30;
      video.last_post = 76_000;
      video.pause_slot(81_000);
      video.start_slot(201_000);
      assert_eq!(video.video_timestamp(201_000), 35.0);
   }

   #[test]
   fn pausing_one_video_during_queue_pause_does_not_count_queue_pause_time() {
      let mut video = pending("Video", quest::Kind::Video, 300, true);
      video.progress = 30;
      video.last_post = 1_000;
      ENGINE.set(Engine::Paused(6_000));
      CLOCK.set(30_000);
      video.pause_slot(pause_slot_stamp());
      ACTIVE.set(vec![video]);
      CLOCK.set(120_000);
      start();
      ACTIVE.with_borrow_mut(|items| {
         items[0].start_slot(126_000);
         assert_eq!(items[0].video_timestamp(126_000), 35.0);
      });
   }

   #[test]
   fn scan_keeps_a_pause_requested_while_enrollment_is_pending() {
      let mut current = pending("Video", quest::Kind::Video, 300, true);
      current.last_post = 1_000;
      let mut scanned = current.clone();
      current.pause_slot(6_000);
      scanned.preserve_slot_state(&current);
      assert!(!scanned.started);
      assert_eq!(scanned.video_suspended_at, Some(6_000));
      scanned.start_slot(126_000);
      assert_eq!(scanned.video_timestamp(126_000), 5.0);
   }

   #[test]
   fn queue_pause_does_not_double_count_a_single_quest_pause() {
      let mut video = pending("Video", quest::Kind::Video, 300, true);
      video.progress = 30;
      video.last_post = 1_000;
      video.pause_slot(6_000);
      ACTIVE.set(vec![video]);
      ENGINE.set(Engine::Paused(20_000));
      CLOCK.set(120_000);
      start();
      ACTIVE.with_borrow_mut(|items| {
         items[0].start_slot(126_000);
         assert_eq!(items[0].video_timestamp(126_000), 35.0);
      });
   }

   #[test]
   fn random_delay_stays_bounded_and_can_vary() {
      RANDOM_STATE.set(1);
      assert_eq!(random_delay_ms(0.0), 0);
      assert_eq!(random_delay_ms(f64::NAN), 0);
      let samples: Vec<_> = (0..20).map(|_| random_delay_ms(15.0)).collect();
      assert!(samples.iter().all(|value| *value <= 15_000));
      assert!(samples.iter().any(|value| *value != samples[0]));
   }

   #[test]
   fn initial_parallel_starts_are_spaced_only_until_slots_are_filled() {
      let mut lane = (0, 0);
      assert!(initial_start_allowed(lane, 3, 1_000));
      record_initial_start(&mut lane, 3, 1_000, 7_000);
      assert!(!initial_start_allowed(lane, 3, 52_999));
      assert!(initial_start_allowed(lane, 3, 53_000));
      record_initial_start(&mut lane, 3, 53_000, 15_000);
      assert!(!initial_start_allowed(lane, 3, 112_999));
      assert!(initial_start_allowed(lane, 3, 113_000));
      record_initial_start(&mut lane, 3, 113_000, 0);
      assert!(initial_start_allowed(lane, 3, 113_000));
   }

   use super::*;

   fn item(id: &str, kind: quest::Kind, completed: bool) -> Active {
      Active {
         id: id.to_owned(), name: id.to_owned(), key: "WATCH_VIDEO".to_owned(),
         target: 120, app_id: None, kind, started: false, progress: 0,
         next_due: 0, last_post: 0, video_suspended_at: None, failures: 0, done: true, completed,
         claimed: false, orbs: quest::Orbs::default(), sealed: None, bypass_tried: false, note: "video HTTP 403".to_owned(),
         claim_attempted: false,
      }
   }

   fn pending(name: &str, kind: quest::Kind, seconds: i64, started: bool) -> Active {
      let key = match kind {
         quest::Kind::Game => "PLAY_ON_DESKTOP",
         quest::Kind::Activity => "PLAY_ACTIVITY",
         quest::Kind::Achievement => "ACHIEVEMENT_IN_ACTIVITY",
         _ => "WATCH_VIDEO",
      };
      Active {
         key: key.to_owned(), target: seconds, started, done: false,
         ..item(name, kind, false)
      }
   }

   #[test]
   fn orbs_show_only_the_remaining_base_reward() {
      use quest::Kind::{Game, Video, Unsupported};
      assert_eq!(status_text(), "Phoenix Quests · Stopped\nQueue empty");
      let mut first = pending("Trailer", Video, 120, true);
      first.orbs.add(100, 120);
      first.orbs.add(50, 0);
      first.orbs.add(-10, -5);
      let mut next = pending("Game", Game, 900, false);
      next.orbs.add(200, 200);
      assert_eq!(Queue::new(std::slice::from_ref(&next)).orbs, 200);
      let mut console = pending("Console", Unsupported, 900, false);
      console.key = "PLAY_ON_PLAYSTATION".to_owned();
      console.orbs = next.orbs;
      PAUSED.set(vec!["paused".to_owned()]);
      let tasks = vec![
         first, console,
         Active { orbs: next.orbs, ..item("Done", Game, true) },
         Active { orbs: next.orbs, ..item("Failed", Game, false) },
         Active { orbs: next.orbs, ..pending("Paused", Game, 60, false) },
         Active { orbs: next.orbs, claimed: true, ..pending("Claimed", Game, 60, false) },
         next,
      ];
      ENGINE.set(Engine::Running);
      for expanded in [false, true] {
         DETAILS.set(expanded);
         let panel = panel_view(&tasks);
         assert_eq!(panel.title, if expanded { "Running · 🍿 1/2 · 🎮 0/1 · 🔮 350 …" } else { "" });
         assert!(!panel.subtitle.contains("boosted"));
      }
      ACTIVE.set(tasks);
      let status = status_text();
      assert!(status.lines().nth(1).unwrap().ends_with("🔮 350 left"));
      assert!(!status.contains("370"));
      assert!(status.contains("Requires PlayStation · PLAY_ON_PLAYSTATION"));
      ACTIVE.with_borrow_mut(|tasks| tasks.iter_mut().for_each(|item| item.done = true));
      assert!(!status_text().contains("🔮"));
   }

   #[test]
   fn parallel_slots_and_queue_use_the_longer_lane() {
      use quest::Kind::{Activity, Game, Video};
      let tasks = [
         pending("Waiting", Video, 180, false),
         pending("First", Video, 120, true),
         Active { progress: 60, ..pending("Second", Video, 120, true) },
         pending("Third", Game, 180, true),
         pending("Fourth", Activity, 120, false),
      ];
      ENGINE.set(Engine::Running);
      DETAILS.set(true);
      LAST_SCAN.set(now());
      ACTIVE.set(tasks.to_vec());
      let status = status_text();
      assert!(status.contains("ACTIVE\n🍿 0% · First · ⌛ 120s\n🍿 50% · Second · ⌛ 60s\n🎮 0% · Third · ⌛ 180s"));
      assert!(status.contains("QUEUED\n🍿 Waiting\nActivity Fourth"));
      assert!(!status.contains("FAILED"));
      let panel = panel_view(&tasks);
      assert_eq!(panel.title, "Running · 🍿 2/2 · 🎮 1/1");
      assert_eq!(panel.subtitle, concat!(
         "🎮 0% · Third · ⌛ 180s\n",
         "🍿 0% · First · ⌛ 120s\n",
         "🍿 50% · Second · ⌛ 60s"
      ));
      assert_eq!(panel.buttons[1].label, "Pause");
      let videos = panel_view(&tasks[..3]);
      assert_eq!(videos.progress.unwrap().end, "~4m");
      DETAILS.set(false);
      let compact = panel_view(&tasks);
      assert_eq!(compact.subtitle, "running");
      assert_eq!(compact.progress.unwrap().end, "~5m");
      assert_eq!(compact.buttons[0].label, "Details");
      assert_eq!(compact.buttons[1].label, "Pause");
   }

   #[test]
   fn uncertain_targets_and_retries_have_no_estimate() {
      let mut task = pending("Task", quest::Kind::Achievement, 1, true);
      ENGINE.set(Engine::Running);
      DETAILS.set(true);
      let panel = panel_view(std::slice::from_ref(&task));
      assert!(panel.title.contains("🎮 1/1"));
      assert!(panel.subtitle.contains("Achievement 0% · Task"));
      assert!(!panel.subtitle.contains("No ETA"));
      task = pending("Task", quest::Kind::Video, 100, true);
      task.failures = 1;
      assert_eq!(remaining(&task, now()), None);
      task.failures = 0;
      task.progress = 100;
      assert_eq!(remaining(&task, now()), None);
      task.progress = 99;
      task.next_due = now() + 8_500;
      assert_eq!(remaining(&task, now()), Some(9));
      task.key = "FUTURE_VIDEO".to_owned();
      assert_eq!(remaining(&task, now()), None);
   }

   #[test]
   fn paused_and_terminal_entries_never_hold_slots() {
      let tasks = [
         pending("Paused", quest::Kind::Video, 10, true),
         Active { started: true, ..item("Done", quest::Kind::Game, true) },
         Active { started: true, ..item("Failed", quest::Kind::Game, false) },
      ];
      PAUSED.set(vec!["paused".to_owned()]);
      ENGINE.set(Engine::Running);
      let panel = panel_view(&tasks);
      assert_eq!(panel.title, "");
      let bar = panel.progress.unwrap();
      assert_eq!(bar.start, "1/3 · 1 failed");
      assert_eq!(bar.end, "");
      assert_eq!(panel_view(&tasks[1..]).title, "");
      assert_eq!(panel_view(&tasks[1..]).subtitle, "completed");
   }

   #[test]
   fn preview_controls_do_not_start_work_and_stop_frees_slots() {
      fn press(tag: Hook) {
         let mut callback = std::pin::pin!(PhoenixQuests::ui_event(tag, ui_handler::Event::Press, ()));
         let mut context = std::task::Context::from_waker(std::task::Waker::noop());
         assert!(std::future::Future::poll(callback.as_mut(), &mut context).is_ready());
      }
      PREVIEW_UNTIL.set(now() + 15_000);
      press(Hook::Details);
      assert!(DETAILS.get() && PANEL_SHOWN.get() && !running());
      let preview = panel_view(&[]);
      assert!(preview.title.contains("Stopped"));
      assert!(preview.subtitle.is_empty());
      assert_eq!(preview.buttons[1].label, "Close");
      press(Hook::Resume);
      assert!(!running());
      press(Hook::Close);
      assert!(!PANEL_SHOWN.get() && !DETAILS.get());
      let mut first = pending("One", quest::Kind::Video, 30, true);
      first.orbs.add(100, 120);
      first.last_post = now();
      first.next_due = now() + 3000;
      ACTIVE.set(vec![first, pending("Two", quest::Kind::Game, 90, true)]);
      start();
      press(Hook::Stop);
      assert!(running(), "a stale Stop must not bypass Pause");
      press(Hook::Details);
      press(Hook::Pause);
      assert!(!running() && PANEL_SHOWN.get() && !tick_active());
      let compact = ACTIVE.with_borrow(|items| panel_view(items));
      assert_eq!(compact.title, "Paused");
      assert_eq!(compact.subtitle, "paused");
      assert_eq!(compact.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(),
         ["Details", "Stop", "Resume"]);
      press(Hook::Details);
      let expanded = ACTIVE.with_borrow(|items| panel_view(items));
      assert_eq!(expanded.subtitle, "🎮 0% · Two\n🍿 0% · One");
      assert!(status_text().contains("PAUSED\n🍿 0% · One\n🎮 0% · Two"));
      CLOCK.set(61_000);
      press(Hook::Resume);
      assert!(running() && DETAILS.get() && !tick_active());
      ACTIVE.with_borrow(|items| {
         assert_eq!(items[0].last_post, now());
         assert_eq!(items[0].next_due, now() + 3000);
      });
      press(Hook::Pause);
      press(Hook::Stop);
      assert!(!running() && !PANEL_SHOWN.get() && ACTIVE.with_borrow(Vec::is_empty));
      assert_eq!(status_text(), "Phoenix Quests · Stopped\nQueue empty");
   }

   #[test]
   fn late_responses_cannot_update_a_paused_or_restarted_queue() {
      let task = pending("Video", quest::Kind::Video, 120, true);
      let update = Active { progress: 10, ..task.clone() };
      ACTIVE.set(vec![task.clone()]);
      start();
      pause_queue();
      for restart in [false, true] {
         if restart { start(); }
         store(update.clone());
         done(&task.id, "late", true);
         ACTIVE.with_borrow(|items| assert!(items[0].progress == 0 && !items[0].done));
      }
      CANCELLED.set(false);
      store(update.clone());
      ACTIVE.with_borrow(|items| assert_eq!(items[0].progress, 10));
      stop();
      store(update);
      done(&task.id, "late", true);
      assert!(ACTIVE.with_borrow(Vec::is_empty));
   }

   #[test]
   fn footer_keeps_separate_labels_and_only_status_lists_unsupported_tasks() {
      use quest::Kind::{Video, Game, Unsupported};
      ENGINE.set(Engine::Running);
      let mut items = vec![item("Done", Video, true); 4];
      items.extend(vec![pending("Waiting", Game, 60, false); 6]);
      items.push(item("Console", Unsupported, false));
      let panel = panel_view(&items);
      let bar = panel.progress.unwrap();
      assert_eq!((bar.start.as_str(), bar.end.as_str()), ("4/10", "~6m"));
      assert!(!panel.subtitle.contains("unsupported"));
      ACTIVE.set(items);
      assert!(status_text().contains("UNSUPPORTED\nConsole"));
   }

   #[test]
   fn scan_and_signup_deadlines_are_independent() {
      ENGINE.set(Engine::Running);
      DETAILS.set(true);
      TEST_USER.set(Some(7));
      cooldown::record(7, now() + 871_000).unwrap();
      assert!(panel_view(&[]).subtitle.contains("🔒 Signups in 14:31"));
      SCAN.set(Scan::Busy);
      let panel = panel_view(&[pending("Clip", quest::Kind::Video, 120, true)]);
      assert_eq!(panel.title, "Running · 🍿 1/2 · 🎮 0/1");
      assert_eq!(panel.subtitle, "🍿 0% · Clip · ⌛ 120s\n🔒 Signups in 14:31");
      DETAILS.set(false);
      let compact = panel_view(&[pending("Clip", quest::Kind::Video, 120, true)]);
      assert_eq!(compact.title, "");
      assert_eq!(compact.subtitle, "running · 🔒 Signups in 14:31");
      assert!(!panel.subtitle.contains("Enrolled quests"));
      SCAN.set(Scan::Failed);
      LAST_SCAN.set(now());
      cooldown::record(7, now()).unwrap();
      assert_eq!(panel_view(&[]).title, "");
      assert_eq!(panel_view(&[]).subtitle, "scan failed · retry pending");
   }

   #[test]
   fn estimates_respect_clamps_and_untrusted_values() {
      assert_eq!(lane_limit(99.0, MAX_VIDEO_CONCURRENCY), 4);
      assert_eq!(lane_limit(2.9, MAX_GAME_CONCURRENCY), 2);
      assert_eq!(lane_limit(f64::NAN, MAX_GAME_CONCURRENCY), 1);
      let mut task = pending("One\nTwo\t三四五六七八九十", quest::Kind::Video, i64::MAX, true);
      task.progress = i64::MAX - 1;
      let line = slot_line(&task, now());
      assert!(line.starts_with("🍿 99% · "));
      assert!(line.contains("One Two 三四五六七八九十") && !line.contains(char::is_control));
      let lane = Lane { held: vec![&task, &task], waiting: vec![] };
      assert_eq!(lane.duration(1, now()), None);
   }

   #[test]
   fn slot_names_leave_display_width_to_the_host() {
      ENGINE.set(Engine::Running);
      let mut task = pending("Sample", quest::Kind::Game, 120, true);
      for name in ["i".repeat(60), "W".repeat(60), "界".repeat(256)] {
         task.name = name;
         let line = slot_line(&task, now());
         assert!(line.starts_with("🎮 0% · ") && line.ends_with(" · ⌛ 120s"));
         assert!(line.chars().count() <= 40);
      }
      task.name.push('尾');
      assert!(slot_line(&task, now()).ends_with(" · ⌛ 120s"));
      ACTIVE.set(vec![task]);
      assert!(status_text().contains("界尾"));
   }

   #[test]
   fn long_panel_title_ends_with_an_ellipsis() {
      ENGINE.set(Engine::Running);
      DETAILS.set(true);
      let mut task = pending("Quest", quest::Kind::Game, 120, true);
      task.orbs.add(123_456, 123_456);
      let panel = panel_view(&[task]);
      assert!(panel.title.ends_with('…'));
      assert!(panel.title.chars().count() <= PANEL_TITLE_LIMIT + 1);
   }

   #[test]
   fn cooldown_belongs_to_the_account_that_received_the_response() {
      cooldown::record(11, 61_000).unwrap();
      assert_eq!(cooldown::until(Some(11)), 61_000);
      assert_eq!(cooldown::until(Some(22)), 0);
      cooldown::record(22, 91_000).unwrap();
      assert_eq!(cooldown::until(Some(11)), 61_000);
      assert_eq!(cooldown::until(Some(22)), 91_000);
      assert_eq!(cooldown::until(None), 0);
   }

   #[test]
   fn legacy_global_cooldown_does_not_block_any_account() {
      sunbird::plugin::storage::set("enroll-after", "999999").unwrap();
      assert_eq!(cooldown::until(Some(33)), 0);
   }

   fn notify_account(user: u64) {
      let mut callback = std::pin::pin!(PhoenixQuests::account_switched(user));
      let mut context = std::task::Context::from_waker(std::task::Waker::noop());
      assert!(std::future::Future::poll(callback.as_mut(), &mut context).is_ready());
   }

   #[test]
   fn startup_account_notification_does_not_report_a_switch() {
      ENGINE.set(Engine::Stopped);
      notify_account(123);
      assert!(TOASTS.with_borrow(Vec::is_empty));
   }

   #[test]
   fn idle_startup_identity_change_does_not_claim_to_stop_quests() {
      ACCOUNT.set(Some(122));
      ENGINE.set(Engine::Stopped);
      notify_account(123);
      assert!(TOASTS.with_borrow(Vec::is_empty));
      assert_eq!(ACCOUNT.get(), Some(123));
   }

   #[test]
   fn repeated_same_account_notifications_keep_the_queue() {
      notify_account(123);
      TOASTS.with_borrow_mut(Vec::clear);
      ENGINE.set(Engine::Running);
      ACTIVE.set(vec![item("same account", quest::Kind::Video, false)]);
      for _ in 0..5 { notify_account(123); }
      assert!(running());
      assert_eq!(ACTIVE.with_borrow(Vec::len), 1);
      assert!(TOASTS.with_borrow(Vec::is_empty));
   }

   #[test]
   fn start_records_the_account_before_any_switch_notification() {
      TEST_USER.set(Some(122));
      start();
      notify_account(123);
      assert!(!running());
      assert_eq!(TOASTS.with_borrow(Vec::len), 1);
   }

   #[test]
   fn starting_a_new_run_discards_terminal_entries_from_the_previous_run() {
      TEST_USER.set(Some(122));
      ENGINE.set(Engine::Finished);
      ACTIVE.set(vec![
         item("old completed", quest::Kind::Game, true),
         pending("new quest", quest::Kind::Game, 120, false),
      ]);
      start();
      assert!(running());
      assert_eq!(ACTIVE.with_borrow(Vec::len), 0);
   }

   #[test]
   fn unknown_startup_identity_does_not_invent_an_account_switch() {
      start();
      notify_account(123);
      assert!(running());
      assert!(TOASTS.with_borrow(Vec::is_empty));
      notify_account(124);
      assert!(!running());
      assert_eq!(TOASTS.with_borrow(Vec::len), 1);
   }

   #[test]
   fn account_switch_still_warns_and_clears_a_paused_queue() {
      ACCOUNT.set(Some(122));
      ENGINE.set(Engine::Paused(now()));
      ACTIVE.set(vec![item("paused account", quest::Kind::Video, false)]);
      notify_account(123);
      assert!(matches!(ENGINE.get(), Engine::Stopped));
      assert!(ACTIVE.with_borrow(Vec::is_empty));
      assert_eq!(TOASTS.with_borrow(Vec::len), 1);
   }

   #[test]
   fn account_switch_stops_and_clears_the_previous_queue() {
      notify_account(122);
      TOASTS.with_borrow_mut(Vec::clear);
      ENGINE.set(Engine::Running);
      ACTIVE.set(vec![item("previous account", quest::Kind::Video, false)]);
      PAUSED.set(vec!["old pause".to_owned()]);
      SKIPPED.set(vec!["old skip".to_owned()]);
      STREAM_KEY.set(Some("old channel".to_owned()));
      LAST_SCAN.set(123);
      let mut callback = std::pin::pin!(PhoenixQuests::account_switched(123));
      let mut context = std::task::Context::from_waker(std::task::Waker::noop());
      assert!(std::future::Future::poll(callback.as_mut(), &mut context).is_ready());
      assert!(!running());
      assert!(ACTIVE.with_borrow(Vec::is_empty));
      assert!(PAUSED.with_borrow(Vec::is_empty));
      assert!(SKIPPED.with_borrow(Vec::is_empty));
      assert!(STREAM_KEY.with_borrow(Option::is_none));
      assert_eq!(LAST_SCAN.get(), 0);
      assert_eq!(TOASTS.with_borrow(Vec::len), 1);
   }

   #[test]
   fn enrollment_cooldown_is_visible_even_without_a_queue() {
      ACTIVE.set(Vec::new());
      PAUSED.set(Vec::new());
      TEST_USER.set(Some(44));
      cooldown::record(44, 61_000).unwrap();
      ENGINE.set(Engine::Running);
      assert_eq!(panel_view(&[]).subtitle, "running · 🔒 Signups in 1:00");
      TEST_USER.set(None);
   }

   #[test]
   fn completion_requires_terminal_work_not_reward_claims() {
      let mut tasks = vec![item("Done", quest::Kind::Video, true)];
      assert!(!queue_finished(&[]));
      assert!(queue_finished(&tasks));
      tasks[0].claimed = true;
      assert!(queue_finished(&tasks));
      tasks.push(pending("Waiting", quest::Kind::Game, 60, false));
      assert!(!queue_finished(&tasks));
      PAUSED.set(vec!["waiting".to_owned()]);
      assert!(!queue_finished(&tasks));
   }

   #[test]
   fn utc_expiry_parser_handles_leap_days_and_fractional_seconds() {
      assert_eq!(quest::expiry_ms("1970-01-01T00:00:00Z"), Some(0));
      assert_eq!(quest::expiry_ms("2000-02-29T12:34:56.789+00:00"), Some(951827696789));
      assert_eq!(quest::expiry_ms("2026-02-29T00:00:00Z"), None);
      assert_eq!(quest::expiry_ms("2026-12-17T25:00:00Z"), None);
      assert_eq!(quest::expiry_ms("2026-12-17T00:00:00+02:00"), None);
   }

   #[test]
   fn failed_quest_is_not_completed_in_panel() {
      ACTIVE.set(vec![item("failed video", quest::Kind::Video, false)]);
      PAUSED.set(Vec::new());
      let panel = ACTIVE.with_borrow(|items| panel_view(items));
      let progress = panel.progress.unwrap();
      assert_eq!(progress.start, "0/1 · 1 failed");
      assert_eq!(progress.value, 0.0, "a failed quest must not fill the completion bar");
      assert_eq!(panel.title, "Stopped");
   }

   #[test]
   fn achievement_bypass_hint_is_appended_to_failed_progress() {
      let mut failed = item("failed achievement", quest::Kind::Achievement, false);
      failed.note = "discordsays progress returned HTTP 500 · turn off achievement bypass".to_owned();
      BYPASS_HINT_UNTIL.set(now() + BYPASS_HINT_MS);
      let panel = panel_view(std::slice::from_ref(&failed));
      assert_eq!(panel.progress.unwrap().start, "0/1 · 1 failed · turn off achievement bypass");
      BYPASS_HINT_UNTIL.set(now().saturating_sub(1));
      let panel = panel_view(std::slice::from_ref(&failed));
      assert_eq!(panel.progress.unwrap().start, "0/1 · 1 failed");
   }

   fn variety_view(state: variety::State) -> variety::Snapshot {
      variety::Snapshot {
         state, name: Some("Game 3".to_owned()), number: 3, total: 101,
         failed: 0, advice: None, error: None, eta_seconds: Some(5_900), progress: 0.02,
         waiting_seconds: None, game_seconds: Some(60),
      }
   }

   #[test]
   fn variety_third_game_uses_quest_controls_and_current_number() {
      let run = variety_view(variety::State::Running);
      DETAILS.set(true);
      let panel = variety_panel(&run);
      assert_eq!(panel.title, "variety · running");
      assert_eq!(panel.subtitle, "🎮 Game 3 · ⌛ 60s");
      assert_eq!(panel.progress.as_ref().unwrap().start, "3/101");
      assert_eq!(panel.progress.as_ref().unwrap().end, "~1h 39m");
      assert_eq!(panel.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Settings", "Pause"]);
      DETAILS.set(false);
      let compact = variety_panel(&run);
      assert_eq!(compact.title, "variety · running");
      assert_eq!(compact.subtitle, "🎮 Game 3 · ⌛ 60s");
      assert_eq!(compact.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Settings", "Pause"]);
   }

   #[test]
   fn variety_pause_and_terminal_controls_match_quests() {
      DETAILS.set(true);
      let paused = variety_panel(&variety_view(variety::State::Paused));
      assert_eq!(paused.title, "variety · paused");
      assert!(paused.progress.unwrap().end.is_empty());
      assert_eq!(paused.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Settings", "Stop", "Resume"]);
      let mut view = variety_view(variety::State::Completed);
      view.number = 101;
      view.eta_seconds = Some(0);
      let completed = variety_panel(&view);
      assert_eq!(completed.title, "variety · completed");
      assert_eq!(completed.progress.unwrap().start, "101/101");
      assert_eq!(completed.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Settings", "Close"]);
   }

   #[test]
   fn variety_failure_footer_includes_actionable_advice() {
      let mut view = variety_view(variety::State::Running);
      view.failed = 1;
      view.advice = Some("Check Discord connection; retry failed games");
      let panel = variety_panel(&view);
      assert_eq!(panel.progress.unwrap().start, "3/101 · 1 failed · Check Discor...");
   }

   #[test]
   fn panel_progress_tracks_partial_work() {
      let mut task = pending("partial video", quest::Kind::Video, 120, true);
      task.progress = 60;
      let panel = panel_view(&[task]);
      assert_eq!(panel.progress.unwrap().value, 0.5);
   }

   #[test]
   fn unsupported_quests_are_counted_by_exact_task_key() {
      let unsupported = |id, key: &str, kind, completed| Active {
         key: key.to_owned(),
         ..item(id, kind, completed)
      };
      ACTIVE.set(vec![
         item("completed video", quest::Kind::Video, true),
         unsupported("first game", "PLAY_ON_DESKTOP", quest::Kind::Game, true),
         unsupported("second game", "PLAY_ON_DESKTOP", quest::Kind::Game, true),
         unsupported("console", "PLAY_ON_CONSOLE", quest::Kind::Unsupported, false),
         unsupported("stream", "STREAM_ON_DESKTOP", quest::Kind::Stream, false),
         unsupported("unknown", "UNKNOWN_TASK", quest::Kind::Unsupported, false),
         unsupported("completed game", "PLAY_ON_DESKTOP", quest::Kind::Game, true),
      ]);
      PAUSED.set(Vec::new());
      let panel = ACTIVE.with_borrow(|items| panel_view(items));
      ENGINE.set(Engine::Finished);
      assert_eq!(ACTIVE.with_borrow(|items| panel_view(items)).title, "Completed");
      assert!(!panel.subtitle.contains("unsupported"));
      let status = status_text();
      for key in ["PLAY_ON_CONSOLE", "STREAM_ON_DESKTOP", "UNKNOWN_TASK"] {
         assert!(status.contains(key));
      }
      assert_eq!(panel.progress.unwrap().value, 1.0);
   }
}

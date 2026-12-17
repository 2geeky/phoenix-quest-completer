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
      Command,
      Outcome,
      Parameter,
      ParameterKind,
      Value as CommandValue,
      declare,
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
mod quest;
mod traffic;
mod sessions;

/// How often the quest list is refetched.
const SCAN_MS: u64 = 30_000;
/// Upstream's per-task failure cap.
const MAX_FAILURES: u32 = 5;
/// Upstream's slider ranges: game 1 to 3, video 1 to 4.
const MAX_GAME_CONCURRENCY: usize = 3;
const MAX_VIDEO_CONCURRENCY: usize = 4;
/// How many characters of a quest name fit in the panel's subtitle.
const PANEL_NAME: usize = 22;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Command,
   Tick,
   Sessions,
   Panel,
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
      default = true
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
      description = "Play a soft tone after a quest completes and three ascending tones when the queue finishes",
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
   /// scheduler lanes do. Clearing it on pause or stop lets a waiting quest in.
   started:     bool,
   progress:    i64,
   next_due:    u64,
   last_post:   u64,
   failures:    u32,
   done:        bool,
   completed:   bool,
   claimed:     bool,
   sealed:      Option<String>,
   bypass_tried: bool,
   note:        String,
}

thread_local! {
   static RUNNING: Cell<bool> = const { Cell::new(false) };
   static ACTIVE: RefCell<Vec<Active>> = RefCell::new(Vec::new());
   static PAUSED: RefCell<Vec<String>> = RefCell::new(Vec::new());
   static SKIPPED: RefCell<Vec<String>> = RefCell::new(Vec::new());
   static STREAM_KEY: RefCell<Option<String>> = const { RefCell::new(None) };
   static LAST_SCAN: Cell<u64> = const { Cell::new(0) };
   static SCANNED: Cell<usize> = const { Cell::new(0) };
   static WITH_TASKS: Cell<usize> = const { Cell::new(0) };
   static RUNNABLE: Cell<usize> = const { Cell::new(0) };
   static ENROLLED: Cell<usize> = const { Cell::new(0) };
   static CLAIMED: Cell<usize> = const { Cell::new(0) };
   static COMMAND: RefCell<Option<Vec<Command>>> = RefCell::new(None);
   /// The status card above the account row, present for the plugin's lifetime.
   static PANEL: RefCell<Option<UserPanel>> = RefCell::new(None);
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

fn paused(id: &str, name: &str) -> bool {
   PAUSED.with_borrow(|paused| {
      paused.iter().any(|item| {
         item == id || name.to_lowercase().contains(&item.to_lowercase())
      })
   })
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
   STREAM_KEY.with_borrow_mut(|slot| *slot = Some(key.clone()));
   Ok(key)
}

fn store(active: Active) {
   let completed = ACTIVE.with_borrow_mut(|active_list| {
      if let Some(slot) = active_list.iter_mut().find(|item| item.id == active.id) {
         // Stopping or pausing while a write is in flight clears the lane slot;
         // the finished write's stale snapshot must not take it back.
         let started = slot.started;
         let completed = (active.completed && !slot.completed).then(|| active.id.clone());
         *slot = active;
         slot.started = started;
         return completed;
      }
      None
   });
   if let Some(id) = completed { sessions::completed(&id); }
}

fn done(id: &str, note: &str, completed: bool) {
   let newly_completed = ACTIVE.with_borrow_mut(|active_list| {
      if let Some(active) = active_list.iter_mut().find(|item| item.id == id) {
         let newly_completed = completed && !active.completed;
         active.done = true;
         active.completed |= completed;
         active.note = note.to_owned();
         return newly_completed;
      }
      false
   });
   if newly_completed { sessions::completed(id); }
}

fn status_text() -> String {
   let running = RUNNING.get();
   let scanned = SCANNED.get();
   let mut lines = vec![
      format!("Phoenix Quests is {}", if running { "running" } else { "stopped" }),
      format!(
         "{scanned} quests in the last scan ({} with tasks, {} runnable, {} enrolled)",
         WITH_TASKS.get(),
         RUNNABLE.get(),
         ENROLLED.get()
      ),
   ];
   ACTIVE.with_borrow(|active_list| {
      if active_list.is_empty() {
         lines.push("Nothing queued.".to_owned());
      }
      for active in active_list {
         let state = if active.done {
            active.note.clone()
         } else if paused(&active.id, &active.name) {
            "paused".to_owned()
         } else {
            format!("{} of {}", active.progress, active.target)
         };
         lines.push(format!("{}: {state}", active.name));
      }
   });
   let paused = PAUSED.with_borrow(|paused| paused.clone());
   if !paused.is_empty() {
      lines.push(format!("Paused: {}", paused.join(", ")));
   }
   lines.join("\n")
}

fn percent(progress: i64, target: i64) -> i64 {
   if target <= 0 {
      100
   } else {
      (progress.clamp(0, target) * 100 / target).clamp(0, 100)
   }
}

fn shortened(name: &str, limit: usize) -> String {
   if name.chars().count() <= limit {
      return name.to_owned();
   }
   let mut short = name.chars().take(limit).collect::<String>();
   short.push_str("...");
   short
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

/// What the status card shows: the unfinished count, the nearest quest, and
/// overall completion. Tasks this plugin cannot drive are left out.
#[expect(
   clippy::cast_precision_loss,
   reason = "the panel bar takes a fraction of a small quest count"
)]
fn panel_view() -> Panel {
   let mut total = 0usize;
   let mut completed = 0usize;
   let mut failed = 0usize;
   let mut unsupported = Vec::new();
   let mut paused_count = 0usize;
   let mut lead: Option<(String, i64)> = None;
   ACTIVE.with_borrow(|active_list| {
      for active in active_list {
         if is_unsupported(active.kind) {
            if !active.completed {
               unsupported.push(active.key.clone());
            }
            continue;
         }
         total += 1;
         if active.completed {
            completed += 1;
            continue;
         }
         if active.done {
            failed += 1;
            continue;
         }
         if paused(&active.id, &active.name) {
            paused_count += 1;
            continue;
         }
         let pct = percent(active.progress, active.target);
         if lead.as_ref().is_none_or(|(_, best)| pct > *best) {
            lead = Some((active.name.clone(), pct));
         }
      }
   });
   let left = total.saturating_sub(completed + failed);
   let mut subtitle = if total == 0 {
      "No quests queued.".to_owned()
   } else if left == 0 && failed == 0 {
      "Supported quests completed.".to_owned()
   } else if left == 0 {
      format!("Queue ended: {completed} completed, {failed} failed.")
   } else if paused_count == left {
      format!("{left} paused.")
   } else {
      format!("{left} left, {completed} completed, {failed} failed")
   };
   if let Some((name, pct)) = lead {
      subtitle.push('\n');
      subtitle.push_str(&format!("{} {pct}%", shortened(&name, PANEL_NAME)));
      if left > 1 {
         subtitle.push_str(&format!(" (+{} more)", left - 1));
      }
   }
   let unsupported = unsupported_summary(unsupported.into_iter());
   if !unsupported.is_empty() {
      subtitle.push('\n');
      subtitle.push_str(&unsupported);
   }
   if failed > 0 {
      subtitle.push_str("\nFailure details: /orion status");
   }
   let wait = cooldown::until(current_user()).saturating_sub(now());
   if wait > 0 {
      subtitle.push_str(&format!("\nEnrollment cooldown: {} min", wait.div_ceil(60_000)));
   }
   Panel {
      image: None,
      title: "Phoenix Quests running".to_owned(),
      subtitle,
      progress: (total > 0).then(|| PanelProgress {
         value: completed as f32 / total as f32,
         start: format!("{completed} completed"),
         end: format!("{total} quests"),
      }),
      buttons: vec![PanelButton {
         tag: Hook::Panel.into(),
         label: "Stop".to_owned(),
         icon: None,
         active: false,
      }],
   }
}

fn preview_view() -> Panel {
   let mut panel = panel_view();
   panel.title = "Phoenix Quests preview".to_owned();
   if ACTIVE.with_borrow(Vec::is_empty) {
      panel.subtitle = "Status card preview\nStart with /orion start".to_owned();
   }
   panel
}

fn draw_panel() {
   let running = RUNNING.get();
   let preview = !running && now() < PREVIEW_UNTIL.get();
   let visible = running || preview;
   if !visible && !PANEL_SHOWN.get() {
      return;
   }
   PANEL_SHOWN.set(visible);
   PANEL.with_borrow(|panel| {
      let Some(panel) = panel else {
         return;
      };
      if running {
         panel.update(Some(&panel_view()));
      } else if preview {
         panel.update(Some(&preview_view()));
      } else {
         panel.update(None);
      }
   });
}

fn start() {
   RUNNING.set(true);
   PREVIEW_UNTIL.set(0);
   draw_panel();
}

fn stop() {
   RUNNING.set(false);
   sessions::clear();
   PREVIEW_UNTIL.set(0);
   ACTIVE.with_borrow_mut(|active_list| {
      for active in active_list {
         active.started = false;
      }
   });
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
            && (!orb_only || quest.orb > 0)
            && !skipped(&quest.id)
            && !paused(&quest.id, &quest.name)
      })
      .filter_map(quest::pick)
      .filter(|task| is_unsupported(task.kind))
      .map(|task| task.key);
   let summary = unsupported_summary(keys);
   Ok(if summary.is_empty() { "0 unsupported quests".to_owned() } else { summary })
}

async fn refresh() -> Result<(), String> {
   let account = current_user().ok_or("no confirmed account for the quest scan")?;
   let quests = quest::fetch().await?;
   if current_user() != Some(account) {
      return Err("account changed during quest scan".to_owned());
   }
   let options = Options::load();
   let stamp = now();
   SCANNED.set(quests.len());
   LAST_SCAN.set(stamp);
   let mut active_list = ACTIVE.with_borrow(|active| active.clone());
   active_list.retain(|item| item.done || quests.iter().any(|quest| quest.id == item.id));

   let mut with_tasks = 0usize;
   let mut runnable = 0usize;
   let mut enrolled_count = 0usize;
   let mut claimed_count = 0usize;
   let mut newly_completed = Vec::new();
   for (index, quest) in quests.iter().enumerate() {
      if !quest.tasks.is_empty() {
         with_tasks += 1;
      }
      if quest.enrolled {
         enrolled_count += 1;
      }
      if quest.claimed {
         claimed_count += 1;
      }
      if quest.claimed || skipped(&quest.id) || paused(&quest.id, &quest.name) {
         continue;
      }
      let Some(task) = quest::pick(quest) else {
         continue;
      };
      runnable += 1;
      if options.orb_quests_only && quest.orb <= 0 {
         continue;
      }
      if matches!(task.kind, quest::Kind::Stream | quest::Kind::Unsupported) {
         let note = "needs game presence, which this plugin cannot send";
         if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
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
               failures: 0,
               done: false,
               completed: quest.completed,
               claimed: false,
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
            continue;
         }
         let response = quest::enroll(quest, options.verbose, account).await;
         if let Ok(response) = &response {
            if response.status == 429 {
               let wait = traffic::cooldown(response).unwrap_or(60_000);
               cooldown::record(account, now().saturating_add(wait))?;
            }
         }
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
         continue;
      }

      let progress = progress_of(quest, &task.key);
      if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
         active.name = quest.name.clone();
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
            failures: 0,
            done: quest.completed,
            completed: quest.completed,
            claimed: quest.claimed,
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
   ACTIVE.set(active_list);
   for id in newly_completed { sessions::completed(&id); }
   WITH_TASKS.set(with_tasks);
   RUNNABLE.set(runnable);
   ENROLLED.set(enrolled_count);
   CLAIMED.set(claimed_count);
   let queued = ACTIVE.with_borrow(Vec::len);
   log(
      Level::Info,
      &format!(
         "scan: {} quests, {with_tasks} with tasks, {runnable} runnable, \
          {enrolled_count} enrolled, {claimed_count} claimed, {queued} queued",
         quests.len()
      ),
   );
   if with_tasks == 0 && !quests.is_empty() {
      if let Some(sample) = quest::first_config() {
         log(Level::Warn, &format!("scan sample: {sample}"));
      }
   }
   Ok(())
}

async fn claim_done() {
   if !Options::load().try_to_claim_reward {
      return;
   }
   let pending = ACTIVE.with_borrow(|active_list| {
      active_list
         .iter()
         .filter(|item| item.done && item.completed && !item.claimed)
         .cloned()
         .collect::<Vec<_>>()
   });
   for active in pending {
      let quest = quest::Quest {
         id: active.id.clone(),
         name: active.name.clone(),
         enrolled: true,
         completed: true,
         claimed: false,
         orb: 0,
         tasks: Vec::new(),
         progress: Vec::new(),
         sealed: active.sealed.clone(),
      };
      match quest::claim(&quest).await {
         Ok(claim) if claim.claimed => {
            ACTIVE.with_borrow_mut(|active_list| {
               if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
                  item.claimed = true;
                  item.note = "claimed".to_owned();
               }
            });
            if Options::load().notify {
               toast(&format!("Phoenix Quests claimed {}", active.name));
            }
         },
         Ok(claim) if claim.captcha => {
            done(&active.id, "claim needs a captcha", true);
         },
         Ok(claim) => {
            done(
               &active.id,
               claim.message.as_deref().unwrap_or("claim failed"),
               true,
            );
         },
         Err(err) => done(&active.id, &err, true),
      }
   }
}

/// A rejected achievement heartbeat, or no channel to build a stream key
/// from, means Discord will not credit beats: upstream falls through to the
/// OAuth bypass instead of counting a failure.
async fn achievement_fallback(active: &Active, bypass: bool, reason: &str) {
   if !bypass {
      // Leave the quest queued instead of dropping it: enabling the setting
      // mid-run must let a later tick try the bypass.
      let mut next = active.clone();
      next.next_due = now() + 60_000;
      next.note = format!("{reason}; enable the achievement bypass");
      store(next);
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
   match achievement::bypass(&active.id, &app_id, active.target).await {
      Ok(()) => {
         done(&active.id, &format!("achievement bypassed ({})", active.name), true);
         if Options::load().notify {
            toast(&format!("Phoenix Quests completed {}", active.name));
         }
      },
      Err(err) => done(&active.id, &err, false),
   }
}

fn game_active(id: &str, account: u64) -> bool {
   RUNNING.get()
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
               toast(&format!("Phoenix Quests completed {}", next.name));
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
         let timestamp = (active.progress as f64
            + (stamp.saturating_sub(active.last_post) as f64) / 1000.0)
            .min(active.target as f64);
         if options.verbose {
            log(Level::Info, &format!("video {} at {timestamp:.1}s", active.name));
         }
         match quest::video(&active.id, &active.key, timestamp).await {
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
                     toast(&format!("Phoenix Quests completed {}", next.name));
                  }
               }
               store(next);
            },
            Ok(progress) => fail(active, stamp, &format!("video HTTP {}", progress.status)),
            Err(err) => fail(active, stamp, &err),
         }
      },
      quest::Kind::Activity => {
         let stream_key = match cached_stream_key().await {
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
         match quest::heartbeat(
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await
         {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               next.last_post = stamp;
               next.next_due = stamp + 19_000 + jitter(3_000);
               match progress.value {
                  Some(value) => {
                     next.progress = next.progress.max(value);
                     next.failures = 0;
                  },
                  None => next.failures += 1,
               }
               if terminal {
                  next.done = true;
                  next.completed = true;
                  next.note = "completed".to_owned();
                  if options.notify {
                     toast(&format!("Phoenix Quests completed {}", next.name));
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
         let stream_key = match cached_stream_key().await {
            Ok(key) => key,
            Err(err) => {
               achievement_fallback(&active, options.achievement_bypass, &err).await;
               return;
            },
         };
         let terminal = active.progress >= active.target;
         match quest::heartbeat(
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await
         {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               next.last_post = stamp;
               next.next_due = stamp + 19_000 + jitter(3_000);
               match progress.value {
                  Some(value) => {
                     next.progress = next.progress.max(value);
                     next.failures = 0;
                  },
                  None => next.failures += 1,
               }
               if terminal {
                  next.done = true;
                  next.completed = true;
                  next.note = "completed".to_owned();
                  if options.notify {
                     toast(&format!("Phoenix Quests completed {}", next.name));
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
                     toast(&format!("Phoenix Quests completed {}", next.name));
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
                     toast(&format!("Phoenix Quests completed {}", next.name));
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

async fn tick() {
   let stamp = now();
   if stamp.saturating_sub(LAST_SCAN.get()) >= SCAN_MS {
      if let Err(err) = refresh().await {
         log(Level::Warn, &format!("scan: {err}"));
         LAST_SCAN.set(stamp);
      }
   }
   claim_done().await;
   let options = Options::load();
   let video_limit = lane_limit(options.video_concurrency, MAX_VIDEO_CONCURRENCY);
   let game_limit = lane_limit(options.game_concurrency, MAX_GAME_CONCURRENCY);
   let mut jobs: Vec<Job> = Vec::new();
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
            if *free == 0 {
               continue;
            }
            *free -= 1;
            active.started = true;
         }
         jobs.push(Box::pin(process(index, stamp)));
      }
   });
   join_all(jobs).await;
}

struct PhoenixQuests;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, http, gateway],
   description: "Desktop play, video and activity quest progress (OrionQuests fork)",
   version: "0.1.4",
   min_sunbird: "2026.12.17.1900",
   author: "2geeky (Rust fork)",
   source: "https://github.com/2geeky/phoenix-quest-completer",
   platform: "desktop",
)]
impl Plugin for PhoenixQuests {
   async fn init() -> Result<(), String> {
      let parameters = [
         Parameter {
            name:        "action".to_owned(),
            description: "start, stop, status, preview, types, debug, pause, or resume".to_owned(),
            kind:        ParameterKind::Text,
            required:    true,
         },
         Parameter {
            name:        "quest".to_owned(),
            description: "Quest id or part of its name, for pause and resume".to_owned(),
            kind:        ParameterKind::Text,
            required:    false,
         },
      ];
      let mut commands = Vec::new();
      for name in ["orion", "phoenix"] {
         commands.push(
            declare(
               Hook::Command.into(),
               name,
               "Completes Discord quests",
               None,
               &parameters,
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
      // The loop is deferred once per session, so start and stop only flip
      // RUNNING and a reload is the way to replace a loop that trapped.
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
         if RUNNING.get() {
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
            ("quest", CommandValue::Text(text)) => target = text,
            _ => {},
         }
      }
      match action.trim().to_lowercase().as_str() {
         "start" => {
            start();
            Outcome::Reply("Phoenix Quests started".to_owned())
         },
         "stop" => {
            stop();
            Outcome::Reply("Phoenix Quests stopped".to_owned())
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
               return Outcome::Reply("usage: /orion or /phoenix pause <quest>".to_owned());
            }
            let needle = target.trim().to_owned();
            PAUSED.with_borrow_mut(|paused| paused.push(needle.clone()));
            ACTIVE.with_borrow_mut(|active_list| {
               for active in active_list {
                  if !active.done
                     && (active.id == needle
                        || active
                           .name
                           .to_lowercase()
                           .contains(&needle.to_lowercase()))
                  {
                     active.started = false;
                  }
               }
            });
            sessions::sync().await;
            draw_panel();
            Outcome::Reply(format!("Paused {}", target.trim()))
         },
         "resume" => {
            if target.trim().is_empty() {
               return Outcome::Reply("usage: /orion or /phoenix resume <quest>".to_owned());
            }
            PAUSED.with_borrow_mut(|paused| {
               paused.retain(|item| !target.to_lowercase().contains(&item.to_lowercase()));
            });
            draw_panel();
            Outcome::Reply(format!("Resumed {}", target.trim()))
         },
         _ => Outcome::Reply(
            "usage: /orion or /phoenix start | stop | status | preview | types | debug | pause <quest> | resume <quest>"
               .to_owned(),
         ),
      }
   }

   async fn account_switched(_user: u64) {
      stop();
      ACTIVE.set(Vec::new());
      PAUSED.set(Vec::new());
      SKIPPED.set(Vec::new());
      STREAM_KEY.set(None);
      LAST_SCAN.set(0);
      toast("Phoenix Quests stopped after an account switch. Restart Sunbird before starting again.");
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      if key == OptionsKey::HideActivity { sessions::sync().await; }
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      if tag != Hook::Panel || !matches!(event, ui_handler::Event::Press) {
         return;
      }
      stop();
      toast("Phoenix Quests stopped");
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
   use super::*;

   fn item(id: &str, kind: quest::Kind, completed: bool) -> Active {
      Active {
         id: id.to_owned(), name: id.to_owned(), key: "WATCH_VIDEO".to_owned(),
         target: 120, app_id: None, kind, started: false, progress: 0,
         next_due: 0, last_post: 0, failures: 0, done: true, completed,
         claimed: false, sealed: None, bypass_tried: false, note: "video HTTP 403".to_owned(),
      }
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

   #[test]
   fn account_switch_stops_and_clears_the_previous_queue() {
      RUNNING.set(true);
      ACTIVE.set(vec![item("previous account", quest::Kind::Video, false)]);
      PAUSED.set(vec!["old pause".to_owned()]);
      SKIPPED.set(vec!["old skip".to_owned()]);
      STREAM_KEY.set(Some("old channel".to_owned()));
      LAST_SCAN.set(123);
      let mut callback = std::pin::pin!(PhoenixQuests::account_switched(123));
      let mut context = std::task::Context::from_waker(std::task::Waker::noop());
      assert!(std::future::Future::poll(callback.as_mut(), &mut context).is_ready());
      assert!(!RUNNING.get());
      assert!(ACTIVE.with_borrow(Vec::is_empty));
      assert!(PAUSED.with_borrow(Vec::is_empty));
      assert!(SKIPPED.with_borrow(Vec::is_empty));
      assert!(STREAM_KEY.with_borrow(Option::is_none));
      assert_eq!(LAST_SCAN.get(), 0);
   }

   #[test]
   fn enrollment_cooldown_is_visible_even_without_a_queue() {
      ACTIVE.set(Vec::new());
      PAUSED.set(Vec::new());
      TEST_USER.set(Some(44));
      cooldown::record(44, 61_000).unwrap();
      assert!(panel_view().subtitle.contains("Enrollment cooldown"));
      TEST_USER.set(None);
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
      let panel = panel_view();
      let progress = panel.progress.unwrap();
      assert_eq!(progress.value, 0.0, "a failed quest must not fill the completion bar");
      assert!(panel.subtitle.contains("failed"), "the panel must explain failure: {}", panel.subtitle);
      assert!(!panel.subtitle.contains("All quests finished"));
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
      let panel = panel_view();
      assert!(!panel.subtitle.contains("All quests finished"));
      assert_eq!(
         panel.subtitle,
         "Supported quests completed.\n3 unsupported quests\nPLAY_ON_CONSOLE: 1\nSTREAM_ON_DESKTOP: 1\nUNKNOWN_TASK: 1"
      );
      assert_eq!(panel.progress.unwrap().value, 1.0);
   }
}

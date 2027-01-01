use crate::*;

/// Upstream's per-task failure cap.
pub(crate) const MAX_FAILURES: u32 = 5;

pub(crate) fn progress_of(quest: &quest::Quest, key: &str) -> i64 {
   quest
      .progress
      .iter()
      .find(|(name, _)| name == key)
      .map_or(0, |(_, value)| *value)
}

/// Channel membership rarely changes, and building a key may walk 20 guilds,
/// so one success is reused for the session.
pub(crate) async fn cached_stream_key(
   lease: traffic::Lease,
   id: &str,
) -> Result<String, quest::ReadError> {
   if let Some(key) = run_state().stream_key() {
      return key;
   }
   // One walk at a time: the others find its result on a later tick.
   let run = Some(run_state().run());
   if run_state().walking.get() == run {
      return Err(traffic::Error::Cancelled.into());
   }
   run_state().walking.set(run);
   let key = quest::stream_key(lease, || game_active(id, lease.account())).await;
   // A run that started since has its own flag.
   if run_state().walking.get() == run {
      run_state().walking.set(None);
   }
   if !tick_active() || !lease.valid() { return Err(traffic::Error::Cancelled.into()); }
   let final_answer = match &key {
      Ok(_) | Err(quest::ReadError::NoChannel) => true,
      Err(quest::ReadError::Status(_, status)) => denied(*status),
      Err(_) => false,
   };
   if final_answer {
      run_state().set_stream_key(Some(key.clone()));
   }
   key
}

/// A status that answers the same way however often the task is sent.
pub(crate) fn denied(status: u16) -> bool {
   matches!(status, 400 | 403 | 404 | 410)
}

fn refused(id: &str, status: u16) {
   done(id, &format!("Discord refused this task (HTTP {status})"), false);
}

/// A rate limit or a cancelled request says nothing about the task.
fn not_answered(err: traffic::Error) -> bool {
   matches!(err, traffic::Error::Limited(_) | traffic::Error::Cancelled)
}

/// Keeps a rate-limited task as it was. Its next request is spaced as after a
/// failure, so a short limit cannot make it send faster.
fn wait_out(active: &Active, stamp: u64, err: traffic::Error) {
   if matches!(err, traffic::Error::Limited(_)) {
      let mut next = active.clone();
      next.next_due = stamp + 5_000 + jitter(5_000);
      store(next);
   }
}

/// What a failed achievement says while the setting is off.
const BYPASS_OFF: &str =
   "turn on \"Achievement bypass\" in the plugin settings, read its warning, then start again";

/// A rejected achievement heartbeat, or no channel to build a stream key from,
/// cannot credit the task. With the setting on, the other route runs once per
/// quest and run. Otherwise the failure is terminal and names the setting.
pub(crate) async fn achievement_fallback(active: &Active, lease: traffic::Lease, reason: &str) {
   if paused(&active.id, &active.name) { return; }
   // No other route leads around a suspension.
   if traffic::suspended() || watch::view_only() {
      done(&active.id, reason, false);
      return;
   }
   if !Options::load().achievement_bypass {
      done(&active.id, &format!("{reason} · {BYPASS_OFF}"), false);
      return;
   }
   if active.bypass_tried {
      done(&active.id, &format!("{reason} · the achievement bypass already ran"), false);
      return;
   }
   let live = || {
      game_active(&active.id, lease.account())
         && Options::load().achievement_bypass
         && !watch::view_only()
         && !traffic::suspended()
   };
   // The access outlives the quest, so this shows whatever Notify says.
   let authorized = || toast(&format!(
      "Authorized the app of {} · remove it in Discord under Authorized Apps",
      short_name(&active.name, 24)
   ));
   let app_id = active.app_id.as_deref().unwrap_or_default();
   let result = achievement::bypass(lease, &active.id, app_id, active.target, live, authorized).await;
   if result == Err(achievement::Failure::Unsent) || !lease.holds() { return; }
   run_state().queue_mut(|items| {
      if let Some(item) = items.iter_mut().find(|item| item.id == active.id) {
         item.bypass_tried = true;
      }
   });
   match result {
      // Only Discord's list tells whether the quest is complete.
      Ok(()) | Err(achievement::Failure::Unanswered) => await_confirmation(active, lease),
      Err(achievement::Failure::Refused(err)) if !paused(&active.id, &active.name) => {
         done(&active.id, &format!("achievement bypass: {err}"), false);
      },
      Err(_) => {},
   }
}

/// Keep retry accounting tied to credited progress, not to a numeric response.
/// Discord can return `value: 0` repeatedly while refusing to credit a beat.
pub(crate) fn apply_heartbeat_progress(next: &mut Active, active: &Active, value: Option<i64>) {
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

/// Records Discord's own confirmation, even when the quest or the queue was
/// paused while the request was on its way, so it is not posted again. A stop
/// has already emptied the queue.
fn confirm_completed(active: &Active, lease: traffic::Lease, notify: bool) {
   if !lease.holds() { return; }
   let newly = run_state().queue_mut(|items| {
      let Some(item) = items.iter_mut().find(|item| item.id == active.id && !item.completed) else {
         return false;
      };
      item.confirm();
      item.progress = item.progress.max(item.target);
      true
   });
   if !newly { return; }
   if notify {
      toast(&format!("Completed · {}", short_name(&active.name, 24)));
   }
}

/// The final write is not proof and is not sent again. The next scan reports
/// what Discord recorded.
fn await_confirmation(active: &Active, lease: traffic::Lease) {
   if !lease.holds() { return; }
   run_state().queue_mut(|items| {
      if let Some(item) = items.iter_mut().find(|item| item.id == active.id && !item.completed) {
         item.done = true;
         item.unconfirmed = true;
         item.note = "waiting for confirmation".to_owned();
      }
   });
   run_state().last_scan.set(0);
}

/// Records what the answer to a task write proves, also when the quest was
/// paused while it was out. Returns whether that settled the task.
fn settle(
   active: &Active,
   lease: traffic::Lease,
   notify: bool,
   last: bool,
   result: &Result<quest::Progress, traffic::Error>,
) -> bool {
   match result {
      Ok(progress) if progress.completed => confirm_completed(active, lease, notify),
      Ok(progress) if last && !denied(progress.status) => await_confirmation(active, lease),
      Err(traffic::Error::Lost) if last => await_confirmation(active, lease),
      _ => return false,
   }
   true
}

/// Whether Discord no longer accepts progress for this quest.
pub(crate) fn expired(active: &Active, stamp: u64) -> bool {
   !active.completed && active.expires.is_some_and(|expires| expires <= stamp)
}

/// Whether desktop play may send for this quest now.
pub(crate) fn game_active(id: &str, account: u64) -> bool {
   current_user() == Some(account) && playing(id)
}

/// Whether an answer that settled nothing still changes its task. While the
/// account is missing only a refusal does; any other such answer is dropped, so
/// it costs the task no failure.
fn follows(lease: traffic::Lease, result: &Result<quest::Progress, traffic::Error>) -> bool {
   lease.holds()
      && run_state().tick_current()
      && (current_user().is_some() || matches!(result, Ok(progress) if denied(progress.status)))
}

fn playing(id: &str) -> bool {
   run_state().tick_current()
      && run_state().queue(|items| {
         items.iter().any(|item| item.id == id && item.started && item.workable(now()))
      })
}

/// How long one quest's credit covers the others of its game: two beats.
const SESSION_CREDIT_MS: u64 = 120_000;

/// Whether another quest in the same game session fits `check`.
fn session_peer(active: &Active, check: impl Fn(&Active) -> bool) -> bool {
   run_state().queue(|items| {
      items.iter().any(|item| {
         item.id != active.id && item.kind == active.kind && item.session() == active.session() && check(item)
      })
   })
}

pub(crate) async fn play_game(active: Active, stamp: u64) {
   let Some(lease) = traffic::Lease::current() else {
      return;
   };
   let account = lease.account();
   if !game_active(&active.id, account) {
      return;
   }
   let Some(app_id) = active.app_id.as_deref().filter(|id| {
      id.parse::<u64>().is_ok_and(|id| id != 0)
   }) else {
      done(&active.id, "desktop play needs a valid application id", false);
      return;
   };
   let options = Options::load();
   if options.verbose {
      log(Level::Info, "desktop play post (terminal: false)");
   }
   let response = quest::play(lease, &active.id, &active.key, app_id, false).await;
   let notify = options.notify;
   if !follows(lease, &response) || !playing(&active.id) {
      settle(&active, lease, notify, false, &response);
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
         if next.progress > active.progress {
            next.failures = 0;
            next.credited_at = Some(stamp);
         } else if !session_peer(&active, |peer| {
            peer.credited_at.is_some_and(|at| stamp.saturating_sub(at) <= SESSION_CREDIT_MS)
         }) {
            // Discord can credit the quests of one game in turns. Only a game
            // that earns nothing at all counts against its quests.
            next.failures = active.failures + u32::from(active.opened);
         }
         next.opened = true;
         if progress.completed {
            // End the reporting session, unless another quest of the game still
            // uses it. Completion comes from Discord's completed_at, even if
            // this final best-effort request fails.
            if !session_peer(&active, |peer| peer.started && peer.workable(now())) {
               if options.verbose {
                  log(Level::Info, "desktop play post (terminal: true)");
               }
               let _ = quest::play(lease, &active.id, &active.key, app_id, true).await;
            }
            confirm_completed(&active, lease, notify);
            return;
         } else if next.failures >= MAX_FAILURES {
            next.done = true;
            next.note = "Discord did not confirm desktop play progress".to_owned();
         }
         store(next);
      },
      Ok(progress) if denied(progress.status) => refused(&active.id, progress.status),
      Ok(progress) => fail(active, stamp, &format!("desktop play HTTP {}", progress.status)),
      Err(err) if not_answered(err) => wait_out(&active, stamp, err),
      Err(err) => fail(active, stamp, &err.to_string()),
   }
}

pub(crate) async fn process(index: usize, stamp: u64) {
   let Some(active) = run_state().queue(|active_list| active_list.get(index).cloned()) else {
      return;
   };
   if active.next_due > stamp || !active.workable(stamp) {
      return;
   }
   let options = Options::load();
   let Some(lease) = traffic::Lease::current() else { return; };
   match active.kind {
      quest::Kind::Game => play_game(active, stamp).await,
      quest::Kind::Video => {
         let timestamp = active.video_timestamp(stamp);
         if options.verbose {
            log(Level::Info, &format!("video post at {timestamp:.1}s"));
         }
         let result = quest::video(lease, &active.id, &active.key, timestamp).await;
         #[expect(clippy::cast_precision_loss, reason = "a video target is a few thousand seconds")]
         let last = timestamp >= active.target as f64;
         if settle(&active, lease, options.notify, last, &result) { return; }
         if !follows(lease, &result) || paused(&active.id, &active.name)
            || !run_state().queue(|items| items.iter().any(|item| item.id == active.id && item.started))
         {
            return;
         }
         match result {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               // Only the server's number is credit. Until it passes the
               // position, the next timestamp keeps counting from there.
               apply_heartbeat_progress(&mut next, &active, progress.value);
               let credit = std::mem::replace(&mut next.progress, active.progress);
               next.credit(credit, stamp);
               next.next_due = stamp + 7_000 + jitter(2_500);
               if next.failures >= MAX_FAILURES {
                  next.done = true;
                  next.note = "Discord did not confirm video progress".to_owned();
               }
               store(next);
            },
            Ok(progress) if denied(progress.status) => refused(&active.id, progress.status),
            Ok(progress) => fail(active, stamp, &format!("video HTTP {}", progress.status)),
            Err(err) if not_answered(err) => wait_out(&active, stamp, err),
            Err(err) => fail(active, stamp, &err.to_string()),
         }
      },
      quest::Kind::Activity => {
         let result = cached_stream_key(lease, &active.id).await;
         if !tick_active() || paused(&active.id, &active.name) { return; }
         let stream_key = match result {
            Ok(key) => key,
            Err(quest::ReadError::Traffic(err)) if not_answered(err) => {
               wait_out(&active, stamp, err);
               return;
            },
            Err(quest::ReadError::Status(_, status)) if denied(status) => {
               refused(&active.id, status);
               return;
            },
            Err(err) => {
               fail(active, stamp, &err.to_string());
               return;
            },
         };
         let terminal = active.progress >= active.target;
         if options.verbose {
            log(Level::Info, &format!("heartbeat (terminal: {terminal})"));
         }
         let result = quest::heartbeat(
            lease,
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await;
         if settle(&active, lease, options.notify, terminal, &result) { return; }
         if !follows(lease, &result) || paused(&active.id, &active.name) { return; }
         match result {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               next.last_post = stamp;
               next.next_due = stamp + 19_000 + jitter(3_000);
               apply_heartbeat_progress(&mut next, &active, progress.value);
               if next.progress >= next.target {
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
            Ok(progress) if denied(progress.status) => refused(&active.id, progress.status),
            Ok(progress) => fail(active, stamp, &format!("heartbeat HTTP {}", progress.status)),
            Err(err) if not_answered(err) => wait_out(&active, stamp, err),
            Err(err) => fail(active, stamp, &err.to_string()),
         }
      },
      quest::Kind::Achievement => {
         let result = cached_stream_key(lease, &active.id).await;
         if !tick_active() { return; }
         let stream_key = match result {
            Ok(key) => key,
            Err(quest::ReadError::Traffic(err)) if not_answered(err) => {
               wait_out(&active, stamp, err);
               return;
            },
            Err(err) => {
               achievement_fallback(&active, lease, &format!("channel lookup failed: {err}")).await;
               return;
            },
         };
         let terminal = active.progress >= active.target;
         if options.verbose {
            log(Level::Info, &format!("heartbeat (terminal: {terminal})"));
         }
         let result = quest::heartbeat(
            lease,
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await;
         if settle(&active, lease, options.notify, terminal, &result) { return; }
         if !follows(lease, &result) || paused(&active.id, &active.name) { return; }
         match result {
            Ok(progress) if (200..300).contains(&progress.status) => {
               let mut next = active.clone();
               next.last_post = stamp;
               next.next_due = stamp + 19_000 + jitter(3_000);
               apply_heartbeat_progress(&mut next, &active, progress.value);
               if next.progress >= next.target {
                  // Discord expects one last beat marked terminal after the
                  // target is reached.
                  next.next_due = stamp + 500;
                  next.note = "sending the terminal beat".to_owned();
               } else if next.failures >= MAX_FAILURES {
                  // Upstream tries the Discord Says path here.
                  achievement_fallback(&active, lease, "heartbeat credited nothing").await;
                  return;
               }
               store(next);
            },
            Ok(progress) => {
               if denied(progress.status) || active.failures + 1 >= MAX_FAILURES {
                  achievement_fallback(&active, lease, &format!("heartbeat HTTP {}", progress.status)).await;
               } else {
                  fail(active, stamp, &format!("heartbeat HTTP {}", progress.status));
               }
            },
            Err(err) if not_answered(err) => wait_out(&active, stamp, err),
            Err(err) => {
               if active.failures + 1 >= MAX_FAILURES {
                  achievement_fallback(&active, lease, &err.to_string()).await;
               } else {
                  fail(active, stamp, &err.to_string());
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

pub(crate) fn fail(active: Active, stamp: u64, reason: &str) {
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

#[cfg(test)]
mod play_tests {
   use super::{fixtures::item, *};
   use crate::host::discord_write::WriteMethod;
   use std::pin::pin;

   fn setup() -> Active {
      host::with(|h| h.user = Some(11));
      run_state().account.set(Some(11));
      run_state().engine.set(Engine::Running);
      run_state().begin_tick();
      let mut active = item("quest", quest::Kind::Game);
      active.key = "PLAY_ON_DESKTOP".into();
      active.target = 120;
      active.started = true;
      active.last_post = 0;
      run_state().set_queue(vec![active.clone()]);
      active
   }
   fn reply(value: i64, completed: bool, status: u16) {
      let completed_at = if completed { r#""2026-01-01T00:00:00+00:00""# } else { "null" };
      let body = format!(
         r#"{{"completed_at":{completed_at},"progress":{{"PLAY_ON_DESKTOP":{{"value":{value}}}}}}}"#);
      host::with(|h| h.replies.push_back((status, body)));
   }
   fn queued() -> Active { run_state().queue(|items| items[0].clone()) }
   fn writes() -> Vec<String> {
      host::with(|h| h.events.iter().filter_map(|e| e.strip_prefix("WriteMethod::")).map(str::to_owned).collect())
   }

   #[test]
   fn desktop_play_sends_only_the_selected_application_without_a_channel() {
         let active = setup();
         reply(30, false, 200);
         host::run(play_game(active, 1_000));
         assert_eq!(writes(), [r#"Post /quests/quest/heartbeat {"application_id":"123","terminal":false}"#]);
         let next = queued();
         assert_eq!(next.progress, 30);
         assert_eq!(next.next_due, 61_000);
         assert!(!next.completed);
   }
   #[test]
   fn opening_heartbeat_without_credit_is_not_a_failure() {
         let active = setup();
         reply(0, false, 200);
         host::run(play_game(active, 1_000));
         assert_eq!(queued().failures, 0);
         reply(0, false, 200);
         host::run(play_game(queued(), 61_000));
         assert_eq!(queued().failures, 1);
         // A released slot opens a new session, so its first beat is free again.
         let mut released = queued();
         released.failures = 0;
         released.pause_slot(61_000);
         released.start_slot(121_000);
         run_state().set_queue(vec![released.clone()]);
         reply(0, false, 200);
         host::run(play_game(released, 121_000));
         assert_eq!(queued().failures, 0);
   }
   #[test]
   fn target_without_server_completion_does_not_complete_or_run_forever() {
         let active = setup();
         reply(120, false, 200);
         host::run(play_game(active, 1_000));
         for i in 1..=MAX_FAILURES {
            reply(120, false, 200);
            host::run(play_game(queued(), 1_000 + u64::from(i) * 60_000));
            assert!(!queued().completed);
         }
         assert!(queued().done);
         assert!(queued().note.contains("did not confirm"));
   }
   #[test]
   fn server_completion_sends_a_terminal_beat_and_finishes() {
         let active = setup();
         reply(120, true, 200);
         host::run(play_game(active, 1_000));
         assert!(queued().completed);
         assert!(queued().done);
         let writes = writes();
         assert_eq!(writes.len(), 2);
         assert!(writes[1].ends_with(r#"{"application_id":"123","terminal":true}"#));
   }
   #[test]
   fn queued_heartbeat_is_cancelled_after_stop_pause_or_account_switch() {
         let cancel: [fn(); 3] = [
            || run_state().engine.set(Engine::Stopped),
            || run_state().set_paused(vec!["quest".to_owned()]),
            || host::with(|h| h.user = Some(22)),
         ];
         for cancel in cancel {
            run_state().set_paused(Vec::new());
            let active = setup();
            // An earlier write takes the current slot, so this one has to wait.
            reply(0, false, 200);
            host::run(traffic::send_once(traffic::Lease::current().unwrap(), WriteMethod::Post, "/science", None, || true)).unwrap();
            host::with(|h| { h.events.clear(); h.sleep_held = true; });
            let mut beat = pin!(play_game(active, 1_000));
            assert!(host::poll(beat.as_mut()).is_pending());
            cancel();
            host::with(|h| h.sleep_held = false);
            assert!(host::poll(beat.as_mut()).is_ready());
            assert!(writes().is_empty());
            assert!(!queued().completed);
         }
   }
   #[test]
   fn response_from_an_old_account_does_not_update_the_queue() {
         let active = setup();
         reply(120, true, 200);
         host::with(|h| h.held = true);
         let mut beat = pin!(play_game(active, 1_000));
         assert!(host::poll(beat.as_mut()).is_pending());
         host::with(|h| { h.user = Some(22); h.held = false; });
         assert!(host::poll(beat.as_mut()).is_ready());
         assert_eq!(queued().progress, 0);
         assert!(!queued().completed);
         assert_eq!(writes().len(), 1);
   }
   #[test]
   fn rejected_heartbeat_does_not_count_progress() {
         let active = setup();
         reply(120, true, 401);
         host::run(play_game(active, 1_000));
         // The run halts, so nothing is left to count progress on.
         assert!(run_state().queue(Vec::is_empty));
   }
   #[test]
   fn a_denied_heartbeat_counts_no_progress() {
         let active = setup();
         reply(120, true, 403);
         host::run(play_game(active, 1_000));
         assert_eq!(queued().progress, 0);
         assert!(!queued().completed);
         assert!(queued().note.contains("403"), "{}", queued().note);
   }
   #[test]
   fn missing_application_never_sends_a_heartbeat() {
         let mut active = setup();
         active.app_id = None;
         host::run(play_game(active, 1_000));
         assert!(writes().is_empty());
         assert!(queued().done);
         assert!(!queued().completed);
   }
   #[test]
   fn task_selection_keeps_its_own_application_and_blocks_console_tasks() {
         let mut quest = quest::Quest {
            id: "quest".into(), name: "game".into(),
            enrolled: true, completed: false, claimed: false, orbs: quest::Orbs::default(), reward: None,
            tasks: vec![quest::Task { key: "PLAY_ON_DESKTOP".into(), target: 120,
                  app_id: Some("123".into()), kind: quest::Kind::Unsupported }],
            progress: Vec::new(), sealed: None, expires: None,
         };
         let task = quest::pick(&quest).unwrap();
         assert_eq!(task.app_id.as_deref(), Some("123"));
         assert_eq!(task.kind, quest::Kind::Game);
         for key in ["PLAY_ON_XBOX", "PLAY_ON_PLAYSTATION", "PLAY_UNKNOWN"] {
            quest.tasks[0].key = key.into();
            assert_eq!(quest::pick(&quest).unwrap().kind, quest::Kind::Unsupported);
         }
   }
}

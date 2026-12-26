use crate::*;

/// Upstream's per-task failure cap.
pub(crate) const MAX_FAILURES: u32 = 5;

/// Keep the bypass guidance visible long enough to read, then let the panel
/// return to the compact failure count on its next refresh.
pub(crate) const BYPASS_HINT_MS: u64 = 120_000;

pub(crate) fn progress_of(quest: &quest::Quest, key: &str) -> i64 {
   quest
      .progress
      .iter()
      .find(|(name, _)| name == key)
      .map_or(0, |(_, value)| *value)
}

/// Channel membership rarely changes, and building a key may walk 20 guilds,
/// so one success is reused for the session.
pub(crate) async fn cached_stream_key(id: &str) -> Result<String, String> {
   if let Some(key) = run_state().stream_key() {
      return key;
   }
   let key = quest::stream_key(|account| game_active(id, account)).await;
   if !tick_active() { return Err(traffic::STOPPED.to_owned()); }
   if key.as_ref().map_or_else(|err| err == quest::NO_CHANNEL, |_| true) {
      run_state().set_stream_key(Some(key.clone()));
   }
   key
}

/// A rejected achievement heartbeat, or no channel to build a stream key
/// from, cannot credit the task. Use the OAuth fallback when enabled, or mark
/// a terminal failure when it is disabled.
pub(crate) async fn achievement_fallback(active: &Active, bypass: bool, reason: &str) {
   // A paused quest starts no new chain.
   if paused(&active.id, &active.name) { return; }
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
   let account = current_user();
   let result = achievement::bypass(&active.id, &app_id, active.target).await;
   if !tick_active() {
      if result.is_ok() { confirm_completed(active, account, Options::load().notify); }
      return;
   }
   // A chain cut short is not a failed quest.
   if let Err(err) = &result && (err == traffic::STOPPED || paused(&active.id, &active.name)) {
      return;
   }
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
fn confirm_completed(active: &Active, account: Option<u64>, notify: bool) {
   if current_user() != account { return; }
   let newly = run_state().queue_mut(|items| {
      let Some(item) = items.iter_mut().find(|item| item.id == active.id && !item.completed) else {
         return false;
      };
      item.done = true;
      item.completed = true;
      item.note = "completed".to_owned();
      true
   });
   if !newly { return; }
   sessions::completed(&active.id);
   if notify {
      toast(&format!("Completed · {}", short_name(&active.name, 24)));
   }
}

/// Whether Discord no longer accepts progress for this quest.
pub(crate) fn expired(active: &Active, stamp: u64) -> bool {
   !active.completed && active.expires.is_some_and(|expires| expires <= stamp)
}

pub(crate) fn game_active(id: &str, account: u64) -> bool {
   tick_active()
      && current_user() == Some(account)
      && run_state().queue(|items| {
         items.iter().any(|item| {
            item.id == id && item.started && !item.done && !paused(&item.id, &item.name)
               && !expired(item, now())
         })
      })
}

pub(crate) async fn play_game(active: Active, stamp: u64) {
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
   let notify = Options::load().notify;
   if !game_active(&active.id, account) {
      if response.is_ok_and(|p| (200..300).contains(&p.status) && p.completed) {
         confirm_completed(&active, Some(account), notify);
      }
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
            active.failures + u32::from(active.opened)
         };
         next.opened = true;
         if progress.completed {
            // End the reporting session. Completion comes from Discord's
            // completed_at, even if this final best-effort request fails.
            let _ = quest::play(&active.id, &active.key, app_id, account, true).await;
            if !game_active(&active.id, account) {
               confirm_completed(&active, Some(account), notify);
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

pub(crate) async fn process(index: usize, stamp: u64) {
   let Some(active) = run_state().queue(|active_list| active_list.get(index).cloned()) else {
      return;
   };
   if active.done || active.next_due > stamp || paused(&active.id, &active.name) || expired(&active, stamp) {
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
         let account = current_user();
         let result = quest::video(&active.id, &active.key, timestamp).await;
         if !tick_active() || paused(&active.id, &active.name)
            || !run_state().queue(|items| items.iter().any(|item| item.id == active.id && item.started))
         {
            if result.is_ok_and(|p| (200..300).contains(&p.status) && p.completed) {
               confirm_completed(&active, account, options.notify);
            }
            return;
         }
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
         let result = cached_stream_key(&active.id).await;
         if !tick_active() || paused(&active.id, &active.name) { return; }
         let stream_key = match result {
            Ok(key) => key,
            Err(err) if err == traffic::STOPPED => return,
            Err(err) => {
               fail(active, stamp, &err);
               return;
            },
         };
         let terminal = active.progress >= active.target;
         if options.verbose {
            log(Level::Info, &format!("heartbeat {} ({terminal})", active.name));
         }
         let account = current_user();
         let result = quest::heartbeat(
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await;
         if !tick_active() || paused(&active.id, &active.name) {
            if terminal && result.is_ok_and(|p| (200..300).contains(&p.status)) {
               confirm_completed(&active, account, options.notify);
            }
            return;
         }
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
         let result = cached_stream_key(&active.id).await;
         if !tick_active() { return; }
         let stream_key = match result {
            Ok(key) => key,
            Err(err) if err == traffic::STOPPED => return,
            Err(err) => {
               achievement_fallback(&active, options.achievement_bypass, &err).await;
               return;
            },
         };
         let terminal = active.progress >= active.target;
         let account = current_user();
         let result = quest::heartbeat(
            &active.id,
            &active.key,
            &stream_key,
            active.app_id.as_deref(),
            terminal,
         )
         .await;
         if !tick_active() || paused(&active.id, &active.name) {
            if terminal && result.is_ok_and(|p| (200..300).contains(&p.status)) {
               confirm_completed(&active, account, options.notify);
            }
            return;
         }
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
               // A rate limit says nothing about the heartbeat path, so it
               // never starts the OAuth fallback.
               let exhausted = active.failures + 1 >= MAX_FAILURES;
               if progress.status != 429 && (routing || exhausted) {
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
      host::with(|h| h.settings.insert("playSound".into(), sunbird::plugin::settings::Value::Switch(true)));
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
   fn cues() -> usize { host::with(|h| h.events.iter().filter(|e| e.starts_with("sound")).count()) }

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
         assert_eq!(cues(), usize::from(cfg!(feature = "presence")));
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
            host::run(traffic::send_once(11, WriteMethod::Post, "/science", None, || true)).unwrap();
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
         assert_eq!(queued().progress, 0);
         assert!(!queued().completed);
         assert!(queued().note.contains("401"));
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
            enrolled: true, completed: false, claimed: false, orbs: quest::Orbs::default(),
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

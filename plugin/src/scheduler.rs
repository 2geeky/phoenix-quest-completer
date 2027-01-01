use crate::*;

/// How often the quest list is refetched.
pub(crate) const SCAN_MS: u64 = 30_000;

/// The failed list reads in a row that end the run.
const MAX_SCAN_FAILURES: u32 = 5;

/// Upstream's slider ranges: game 1 to 3, video 1 to 4.
pub(crate) const MAX_GAME_CONCURRENCY: usize = 3;

pub(crate) const MAX_VIDEO_CONCURRENCY: usize = 4;

pub(crate) fn jitter(span: u64) -> u64 {
   // Deterministic, so a tick loop never needs a random source.
   (now() / 997) % span.max(1)
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss,
   reason = "finite seconds are clamped to 0..=3600")]
pub(crate) fn random_delay_ms(seconds: f64) -> u64 {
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

/// One quest's work for this tick.
pub(crate) type Job = Pin<Box<dyn Future<Output = ()>>>;

/// Awaits every queued job on the guest's executor, waking the whole batch
/// when any of them makes progress.
pub(crate) async fn join_all(mut jobs: Vec<Job>) {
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
pub(crate) fn lane_limit(value: f64, cap: usize) -> usize {
   if value.is_finite() {
      (value.floor() as usize).clamp(1, cap)
   } else {
      1
   }
}

pub(crate) fn initial_start_allowed(lane: (usize, u64), limit: usize, stamp: u64) -> bool {
   lane.0 == 0 || lane.0 >= limit || stamp >= lane.1
}

pub(crate) fn record_initial_start(lane: &mut (usize, u64), limit: usize, stamp: u64, extra: u64) {
   if lane.0 < limit { *lane = (lane.0 + 1, stamp.saturating_add(45_000).saturating_add(extra)); }
}

pub(crate) async fn tick() {
   // A missing or foreign account starts nothing and takes no lane slot.
   if !tick_active() { return; }
   // While a rate limit holds, nothing could be sent.
   if traffic::blocked_ms() > 0 { return; }
   if Options::load().view_only { watch::enter(); }
   let watching = run_state().watching.get();
   let stamp = now();
   let mut settled_scan = false;
   if stamp.saturating_sub(run_state().last_scan.get()) >= if watching { watch::SCAN_MS } else { SCAN_MS } {
      let Some(lease) = traffic::Lease::current() else { return; };
      run_state().scan.set(Scan::Busy);
      draw_panel();
      let result = if watching {
         watch::refresh(lease).await.map(|()| false)
      } else {
         refresh(lease).await
      };
      // A stop or another account makes this answer nobody's business. A pause
      // does not: a failure it brought still blocks work after the resume.
      if !lease.valid() { return; }
      match result {
         Ok(settled) => {
            if !tick_active() { return; }
            run_state().scan_failures.set(0);
            run_state().list_rejected.set(false);
            run_state().scan.set(Scan::Idle);
            settled_scan = settled;
         },
         Err(Missed::Skipped) => return,
         Err(missed) => {
            run_state().scan.set(Scan::Failed);
            run_state().list_rejected.set(true);
            run_state().last_scan.set(stamp);
            if let Missed::Failed(err) = missed {
               log(Level::Warn, &format!("scan: {err}"));
               let failures = run_state().scan_failures.get() + 1;
               run_state().scan_failures.set(failures);
               if failures >= MAX_SCAN_FAILURES {
                  halt("Phoenix Quests could not read the quest list 5 times in a row.");
               }
            }
            return;
         },
      }
      if !tick_active() { return; }
   }
   // No claim and no task write until a read is accepted, and none in view only.
   if watching || run_state().list_rejected.get() {
      return;
   }
   claim_done().await;
   if !tick_active() { return; }
   let stamp = now();
   let options = Options::load();
   if settled_scan && run_state().queue(|items| queue_finished(items)) {
      run_state().engine.set(Engine::Finished);
      draw_panel();
      return;
   }
   let video_limit = lane_limit(options.video_concurrency, MAX_VIDEO_CONCURRENCY);
   let game_limit = lane_limit(options.game_concurrency, MAX_GAME_CONCURRENCY);
   let mut jobs: Vec<Job> = Vec::new();
   let mut initial = run_state().initial_starts.get();
   run_state().queue_mut(|active_list| {
      // A quest holds its lane slot until it settles, as upstream's lanes do,
      // so the limit is the number of quests in flight, not the number of
      // writes one tick starts. Quests of one game hold one slot together.
      let mut held_video = 0usize;
      let mut games: Vec<String> = Vec::new();
      for active in active_list.iter() {
         if !active.started || !active.workable(stamp) {
            continue;
         }
         if active.kind == quest::Kind::Video {
            held_video += 1;
         } else if !games.iter().any(|game| game == active.session()) {
            games.push(active.session().to_owned());
         }
      }
      let mut free_video = video_limit.saturating_sub(held_video);
      let mut free_game = game_limit.saturating_sub(games.len());
      for (index, active) in active_list.iter_mut().enumerate() {
         if active.next_due > stamp || !active.workable(stamp) {
            continue;
         }
         let joins = active.kind != quest::Kind::Video && games.iter().any(|game| game == active.session());
         if !active.started && joins {
            active.start_slot(stamp);
         } else if !active.started {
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
            if active.kind != quest::Kind::Video { games.push(active.session().to_owned()); }
            active.start_slot(stamp);
         }
         jobs.push(Box::pin(process(index, stamp)));
      }
   });
   run_state().initial_starts.set(initial);
   if jobs.is_empty() { return; }
   draw_panel();
   join_all(jobs).await;
   // The last quest just settled: confirm on the next tick, not the next scan.
   if tick_active() && run_state().queue(|items| tasks_settled(items)) { run_state().last_scan.set(0); }
}

#[cfg(test)]
mod engine_tests {
   use super::{fixtures::item, *};
   use std::{
      future::Future,
      pin::pin,
      task::{Context, Waker},
   };

   fn first() -> Active {
      run_state().queue(|items| items[0].clone())
   }

   fn run_engine() {
      host::with(|host| host.user = Some(11));
      run_state().account.set(Some(11));
      run_state().engine.set(Engine::Running);
      run_state().begin_tick();
   }

   fn failing_achievement() -> Active {
      run_engine();
      let mut active = item("werewolf", quest::Kind::Achievement);
      active.started = true;
      active.failures = 5;
      run_state().set_queue(vec![active.clone()]);
      active
   }

   #[test]
   fn a_failed_achievement_names_the_bypass_setting_while_it_is_off() {
      let active = failing_achievement();
      host::run(achievement_fallback(&active, traffic::Lease::current().unwrap(), "heartbeat credited nothing"));
      let next = first();
      assert!(next.done, "the quest must leave the active lane");
      assert!(!next.completed);
      assert!(next.note.contains("turn on \"Achievement bypass\" in the plugin settings"), "note: {}", next.note);
      let banners = host::with(|host| host.banners.clone());
      assert_eq!(banners, [format!("werewolf failed: {}", next.note)]);
   }

   #[test]
   fn an_unchanged_numeric_heartbeat_value_consumes_retries() {
      let active = failing_achievement();
      let mut next = active.clone();
      apply_heartbeat_progress(&mut next, &active, Some(0));
      assert_eq!(next.progress, 0);
      assert_eq!(next.failures, active.failures + 1);

      let mut progressed = active.clone();
      apply_heartbeat_progress(&mut progressed, &active, Some(1));
      assert_eq!(progressed.progress, 1);
      assert_eq!(progressed.failures, 0);
   }

   #[test]
   fn a_late_video_response_cannot_overwrite_a_quick_pause_and_resume() {
      run_engine();
      let mut active = item("q", quest::Kind::Video);
      active.started = true;
      run_state().set_queue(vec![active]);
      host::with(|host| {
         host.held = true;
         host.replies = [(200, r#"{"progress":{"WATCH_VIDEO":{"value":5}}}"#.to_owned())].into();
      });
      let mut response = pin!(process(0, 6_000));
      let mut context = Context::from_waker(Waker::noop());
      assert!(response.as_mut().poll(&mut context).is_pending());
      run_state().queue_mut(|items| items[0].pause_slot(6_000));
      host::with(|host| host.held = false);
      assert!(response.as_mut().poll(&mut context).is_ready());
      assert_eq!(first().progress, 0, "the late response was stored");
      run_state().queue_mut(|items| {
         assert!(!items[0].started);
         items[0].start_slot(126_000);
         assert_eq!(items[0].video_timestamp(126_000), 5.0);
      });
   }

   /// Clock times at which the video quest `id` posted its first progress.
   fn first_posts(seen: &mut Vec<(String, u64)>) {
      let (events, clock) = host::with(|host| (host.events.clone(), host.clock));
      for id in ["0", "1"] {
         let path = format!("/quests/{id}/video-progress");
         if events.iter().any(|event| event.contains(&path)) && !seen.iter().any(|post| post.0 == id) {
            seen.push((id.to_owned(), clock));
         }
      }
   }

   #[test]
   fn slow_scan_does_not_shorten_initial_spacing() {
      run_engine();
      let mut seen = Vec::new();
      host::with(|host| {
         host.clock = 100_000;
         host.read_ms = 40_000;
         host.settings.insert("randomDelay".into(), sunbird::plugin::settings::Value::Number(0.0));
      });
      run_state().set_queue((0..2).map(|id| item(&id.to_string(), quest::Kind::Video)).collect());
      let listed = [0, 1].map(|id| format!(
         r#"{{"id":"{id}","config":{{"application":{{"id":"123"}},"task_config_v2":{{"tasks":{{"WATCH_VIDEO":{{"target":300}}}}}}}},"user_status":{{"enrolled_at":"x"}}}}"#
      )).join(",");
      let listed = (200, format!(r#"{{"quests":[{listed}]}}"#));
      host::with(|host| host.replies = [listed.clone()].into());
      host::run(tick());
      first_posts(&mut seen);
      assert_eq!(seen.iter().map(|post| post.0.as_str()).collect::<Vec<_>>(), ["0"]);
      assert!(seen[0].1 >= 140_000);
      let started = seen[0].1;
      host::with(|host| host.clock = started + 5_000);
      host::run(tick());
      first_posts(&mut seen);
      assert_eq!(seen.len(), 1);
      // The list is due again, and only an accepted read lets work go on.
      host::with(|host| {
         host.replies = [listed].into();
         host.clock = started + 45_000;
      });
      host::run(tick());
      first_posts(&mut seen);
      assert_eq!(seen.len(), 2);
   }
}

//! The exact requests each guarded behavior sends, and the second each one
//! leaves. A change in this file is a change in what Discord receives.

use super::*;

const SCAN: &str = "GET /quests/@me";

fn quest(id: &str, task: &str, target: i64, enrolled: bool) -> String {
   let status = if enrolled { r#"{"enrolled_at":"x"}"# } else { "null" };
   format!(
      r#"{{"id":"{id}","config":{{"application":{{"id":"123"}},"task_config_v2":{{"tasks":{{"{task}":{{"target":{target}}}}}}}}},"user_status":{status}}}"#
   )
}

fn listed(quests: &[String]) -> (u16, String) {
   (200, format!(r#"{{"quests":[{}]}}"#, quests.join(",")))
}

fn progress(task: &str, value: i64, completed: bool) -> (u16, String) {
   let at = if completed { r#""2026-01-01T00:00:00Z""# } else { "null" };
   (200, format!(r#"{{"completed_at":{at},"progress":{{"{task}":{{"value":{value}}}}}}}"#))
}

/// A video quest, listed as enrolled, that completes on its third progress post.
fn video(call: &str) -> (u16, String) {
   if call == SCAN {
      return listed(&[quest("v", "WATCH_VIDEO", 20, true)]);
   }
   if call.contains("/video-progress") {
      let at: f64 = call.split(':').next_back().unwrap().trim_end_matches('}').parse().unwrap();
      return progress("WATCH_VIDEO", at as i64, at >= 20.0);
   }
   if call.contains("/claim-reward") {
      return (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned());
   }
   (200, "{}".to_owned())
}

fn set(key: &str, value: bool) {
   host::with(|h| h.settings.insert(key.into(), sunbird::plugin::settings::Value::Switch(value)));
}

fn begin(server: fn(&str) -> (u16, String)) {
   host::with(|h| {
      h.user = Some(11);
      h.clock = 1_000_000;
      h.server = Some(server);
      h.settings.insert("randomDelay".into(), sunbird::plugin::settings::Value::Number(0.0));
   });
   // Only the first scan of an enrolling run lists the quest as new.
   if host::with(|h| h.settings.contains_key("autoEnroll")) {
      host::with(|h| h.replies.extend([
         listed(&[quest("v", "WATCH_VIDEO", 20, false)]),
         (200, "{}".to_owned()),
      ]));
   }
   start();
}

/// Runs the loop as the deferred task does, one pass per second.
fn elapse(seconds: u64) {
   for _ in 0..seconds {
      host::with(|h| h.clock += 1_000);
      host::run(turn());
   }
}

/// What was sent since the last call, as `seconds since start: request`.
fn sent() -> Vec<String> {
   host::with(|h| std::mem::take(&mut h.requests))
      .into_iter()
      .map(|(at, call)| format!("{}: {call}", (at - 1_000_000) / 1_000))
      .collect()
}

#[test]
fn video_quest_enrolls_posts_and_claims() {
   set("autoEnroll", true);
   set("tryToClaimReward", true);
   begin(video);
   elapse(120);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"1: WriteMethod::Post /quests/v/enroll {"location":11,"is_targeted":false,"metadata_sealed":null,"traffic_metadata_sealed":null}"#,
      r#"3: WriteMethod::Post /quests/v/video-progress {"timestamp":0.000000}"#,
      r#"12: WriteMethod::Post /quests/v/video-progress {"timestamp":9.000000}"#,
      r#"21: WriteMethod::Post /quests/v/video-progress {"timestamp":18.000000}"#,
      r#"30: WriteMethod::Post /quests/v/video-progress {"timestamp":20.000000}"#,
      r#"31: GET /quests/@me"#,
      r#"31: WriteMethod::Post /quests/v/claim-reward {"platform":0,"location":11,"is_targeted":false,"metadata_sealed":null,"traffic_metadata_sealed":null}"#,
   ]);
}

#[test]
fn pause_stop_and_restart_send_nothing_while_idle() {
   set("autoEnroll", true);
   begin(video);
   elapse(10);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"1: WriteMethod::Post /quests/v/enroll {"location":11,"is_targeted":false,"metadata_sealed":null,"traffic_metadata_sealed":null}"#,
      r#"3: WriteMethod::Post /quests/v/video-progress {"timestamp":0.000000}"#,
   ]);
   pause_queue();
   elapse(120);
   assert_eq!(sent(), Vec::<String>::new());
   start();
   elapse(4);
   assert_eq!(sent(), [
      r#"131: GET /quests/@me"#,
      r#"132: WriteMethod::Post /quests/v/video-progress {"timestamp":9.000000}"#,
   ]);
   stop();
   elapse(120);
   assert_eq!(sent(), Vec::<String>::new());
   start();
   elapse(10);
   assert_eq!(sent(), [
      r#"255: GET /quests/@me"#,
      r#"257: WriteMethod::Post /quests/v/video-progress {"timestamp":0.000000}"#,
   ]);
}

#[test]
fn account_switch_ends_all_requests() {
   set("autoEnroll", true);
   begin(video);
   on_account_switched(11);
   elapse(10);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"1: WriteMethod::Post /quests/v/enroll {"location":11,"is_targeted":false,"metadata_sealed":null,"traffic_metadata_sealed":null}"#,
      r#"3: WriteMethod::Post /quests/v/video-progress {"timestamp":0.000000}"#,
   ]);
   host::with(|h| h.user = Some(22));
   on_account_switched(22);
   elapse(120);
   assert_eq!(sent(), Vec::<String>::new());
}

#[test]
fn restricted_account_stops_after_one_scan() {
   begin(|_| (200, r#"{"quests":[],"quest_enrollment_blocked_until":"2099-01-01T00:00:00Z"}"#.to_owned()));
   elapse(60);
   start();
   elapse(60);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
   ]);
}

#[test]
fn rate_limit_holds_the_next_write() {
   set("autoEnroll", true);
   begin(|call| {
      if call.contains("/video-progress") {
         return (429, r#"{"retry_after":30}"#.to_owned());
      }
      video(call)
   });
   elapse(100);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"1: WriteMethod::Post /quests/v/enroll {"location":11,"is_targeted":false,"metadata_sealed":null,"traffic_metadata_sealed":null}"#,
      r#"3: WriteMethod::Post /quests/v/video-progress {"timestamp":0.000000}"#,
      // Nothing is sent while the limit holds, and no request waits inside a
      // call: each one is built when the limit has ended.
      r#"33: GET /quests/@me"#,
      r#"33: WriteMethod::Post /quests/v/video-progress {"timestamp":20.000000}"#,
      r#"63: GET /quests/@me"#,
      r#"63: WriteMethod::Post /quests/v/video-progress {"timestamp":20.000000}"#,
      r#"93: GET /quests/@me"#,
      r#"93: WriteMethod::Post /quests/v/video-progress {"timestamp":20.000000}"#,
   ]);
}

#[test]
fn desktop_play_and_activity_heartbeats() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("g", "PLAY_ON_DESKTOP", 60, true), quest("a", "PLAY_ACTIVITY", 30, true)]);
      }
      if call == "GET /users/@me/channels" {
         return (200, r#"[{"id":"7","type":1}]"#.to_owned());
      }
      if call.contains("/quests/g/") {
         return progress("PLAY_ON_DESKTOP", 60, true);
      }
      progress("PLAY_ACTIVITY", 30, false)
   });
   elapse(70);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"3: WriteMethod::Post /quests/g/heartbeat {"application_id":"123","terminal":false}"#,
      r#"4: WriteMethod::Post /quests/g/heartbeat {"application_id":"123","terminal":true}"#,
      r#"5: GET /users/@me/channels"#,
      r#"5: WriteMethod::Post /quests/a/heartbeat {"stream_key":"call:7:11","application_id":"123","terminal":false}"#,
      r#"7: WriteMethod::Post /quests/a/heartbeat {"stream_key":"call:7:11","application_id":"123","terminal":true}"#,
      r#"8: GET /quests/@me"#,
   ]);
}

#[test]
fn a_refused_achievement_heartbeat_ends_the_quest_without_authorizing() {
   set("achievementBypass", true);
   begin(refused_achievement);
   elapse(60);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"3: GET /users/@me/channels"#,
      r#"3: WriteMethod::Post /quests/w/heartbeat {"stream_key":"call:7:11","application_id":"123","terminal":false}"#,
      r#"4: GET /quests/@me"#,
   ]);
   let note = run_state().queue(|items| items[0].note.clone());
   assert!(note.contains("the plugin declines the achievement bypass"), "{note}");
}

#[test]
fn badge_run_fetches_once_and_posts_batches() {
   begin(|call| {
      if call.contains("games.json") {
         let games: Vec<_> = (1..=30)
            .map(|id| format!(r#"{{"id":"{id}","name":"g{id}","executables":[{{"os":"win32","name":"g{id}.exe"}}]}}"#))
            .collect();
         return (200, format!("[{}]", games.join(",")));
      }
      if call.starts_with("GET /users/@me?") {
         return (200, r#"{"analytics_token":"t"}"#.to_owned());
      }
      (204, String::new())
   });
   stop();
   sent();
   host::run(start_badge(20));
   elapse(60);
   // Batch bodies carry random ids; the route and the time are the contract.
   let got: Vec<_> = sent()
      .into_iter()
      .map(|line| line.split(" {").next().unwrap_or_default().to_owned())
      .collect();
   assert_eq!(got, [
      r#"0: GET /users/@me?with_analytics_token=true"#,
      r#"0: Method::Get https://cdn.discordapp.com/detectables/games.json"#,
      r#"1: WriteMethod::Post /science"#,
   ]);
}

/// A write that waits for its pacing slot when the user stops the run never
/// leaves.
#[test]
fn write_queued_behind_pacing_when_the_run_stops() {
   set("autoEnroll", true);
   begin(video);
   elapse(1);
   sent();
   host::with(|h| h.replies.push_back((200, "{}".to_owned())));
   host::run(traffic::send_once(traffic::Lease::current().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
   sent();
   host::with(|h| h.sleep_held = true);
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 1_000);
      turn().await;
   });
   let pending = host::poll(pass.as_mut()).is_pending();
   stop();
   host::with(|h| h.sleep_held = false);
   let _ = host::poll(pass.as_mut());
   assert!(pending, "the write was not queued");
   assert_eq!(sent(), Vec::<String>::new());
}

/// A desktop heartbeat that waits for its pacing slot across a stop and a new
/// start belongs to the old run and never leaves.
#[test]
fn restart_does_not_revive_a_queued_heartbeat() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("g", "PLAY_ON_DESKTOP", 60, true)]);
      }
      progress("PLAY_ON_DESKTOP", 30, false)
   });
   elapse(2);
   host::run(traffic::send_once(traffic::Lease::current().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
   sent();
   host::with(|h| h.sleep_held = true);
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 1_000);
      turn().await;
   });
   assert!(host::poll(pass.as_mut()).is_pending(), "the heartbeat was not queued");
   stop();
   start();
   host::with(|h| h.sleep_held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
   assert_eq!(sent(), Vec::<String>::new());
}

/// A claim that was still queued when the user paused leaves after the resume,
/// not during the pause.
#[test]
fn claim_queued_across_a_pause_is_sent_after_the_resume() {
   set("tryToClaimReward", true);
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("v", "WATCH_VIDEO", 20, true).replace(
            r#"{"enrolled_at":"x"}"#,
            r#"{"enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z"}"#,
         )]);
      }
      (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned())
   });
   host::run(traffic::send_once(traffic::Lease::current().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
   sent();
   host::with(|h| h.sleep_held = true);
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 1_000);
      turn().await;
   });
   assert!(host::poll(pass.as_mut()).is_pending(), "the claim was not queued");
   pause_queue();
   host::with(|h| h.sleep_held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
   assert_eq!(sent(), ["1: GET /quests/@me"]);
   elapse(60);
   assert_eq!(sent(), Vec::<String>::new());
   start();
   elapse(5);
   let claims: Vec<_> = sent().into_iter().filter(|line| line.contains("/claim-reward")).collect();
   assert_eq!(claims.len(), 1, "{claims:?}");
}

/// A heartbeat that a quest pause catches in the pacing queue is not a failed
/// heartbeat, so it starts no OAuth fallback.
#[test]
fn a_queued_achievement_heartbeat_dropped_by_a_pause_starts_no_fallback() {
   set("achievementBypass", true);
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("w", "ACHIEVEMENT_IN_ACTIVITY", 1, true)]);
      }
      if call == "GET /users/@me/channels" {
         return (200, r#"[{"id":"7","type":1}]"#.to_owned());
      }
      (404, "{}".to_owned())
   });
   // The scan, then another write that takes the slot the heartbeat needs.
   elapse(2);
   host::with(|h| h.clock += 1_000);
   host::run(traffic::send_once(traffic::Lease::current().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
   sent();
   host::with(|h| h.sleep_held = true);
   let mut pass = std::pin::pin!(turn());
   assert!(host::poll(pass.as_mut()).is_pending(), "the heartbeat was not queued");
   run_state().paused_mut(|paused| paused.push("w".to_owned()));
   host::with(|h| h.sleep_held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
   elapse(60);
   let writes: Vec<_> = sent().into_iter().filter(|line| line.contains("Post ")).collect();
   assert_eq!(writes, Vec::<String>::new());
   assert_eq!(run_state().queue(|items| items[0].failures), 0);
}

fn number(key: &str, value: f64) {
   host::with(|h| h.settings.insert(key.into(), sunbird::plugin::settings::Value::Number(value)));
}

fn pause_quest(id: &str) {
   run_state().paused_mut(|paused| paused.push(id.to_owned()));
}

/// The requests whose text contains `part`.
fn sent_to(part: &str) -> Vec<String> {
   host::with(|h| h.requests.iter().filter(|r| r.1.contains(part)).map(|r| r.1.clone()).collect())
}

/// An achievement quest whose heartbeat is refused. The other answers would
/// carry an authorization chain to its end, if one started.
fn refused_achievement(call: &str) -> (u16, String) {
   if call == SCAN {
      return listed(&[quest("w", "ACHIEVEMENT_IN_ACTIVITY", 1, true)]);
   }
   if call == "GET /users/@me/channels" {
      return (200, r#"[{"id":"7","type":1}]"#.to_owned());
   }
   if call.contains("/heartbeat") {
      return (404, "{}".to_owned());
   }
   if call == "GET /oauth2/tokens" {
      return (200, "[]".to_owned());
   }
   if call.contains("/oauth2/authorize") {
      return (200, r#"{"location":"https://x/?code=c"}"#.to_owned());
   }
   (200, r#"{"ticket":"t","token":"k"}"#.to_owned())
}

/// An activity quest with no DM, so the stream key walks the guild list.
/// At least two requests matching `part`, none closer than `seconds`.
fn assert_spaced(part: &str, seconds: u64) {
   let times: Vec<u64> = sent().iter()
      .filter(|line| line.contains(part))
      .filter_map(|line| line.split(':').next()?.parse().ok())
      .collect();
   assert!(times.len() > 1 && times.windows(2).all(|pair| pair[1] - pair[0] >= seconds), "{times:?}");
}

fn guild_walk(call: &str) -> (u16, String) {
   if call == SCAN {
      return listed(&[quest("a", "PLAY_ACTIVITY", 600, true)]);
   }
   if call == "GET /users/@me/guilds" {
      return (200, r#"[{"id":"1"},{"id":"2"},{"id":"3"}]"#.to_owned());
   }
   (200, "[]".to_owned())
}

#[test]
fn pausing_a_quest_ends_the_guild_walk() {
   begin(|call| {
      if call == "GET /guilds/1/channels" {
         pause_quest("a");
      }
      guild_walk(call)
   });
   elapse(20);
   assert_eq!(sent_to("/guilds/"), ["GET /guilds/1/channels"]);
   assert_eq!(run_state().queue(|items| items[0].failures), 0);
}

#[test]
fn a_rate_limited_guild_read_ends_the_walk_and_holds_the_next() {
   begin(|call| {
      if call == "GET /guilds/1/channels" {
         return (429, r#"{"retry_after":600}"#.to_owned());
      }
      guild_walk(call)
   });
   elapse(1_200);
   assert!(sent_to("/guilds/").iter().all(|request| request == "GET /guilds/1/channels"));
   assert_spaced("/guilds/1/channels", 600);
}

#[test]
fn a_walk_that_found_no_channel_is_not_repeated() {
   begin(guild_walk);
   elapse(120);
   assert_eq!(sent_to("/users/@me/guilds").len(), 1);
}

#[test]
fn a_rate_limited_scan_waits_out_retry_after() {
   begin(|_| (429, r#"{"retry_after":120}"#.to_owned()));
   elapse(600);
   assert_spaced("/quests/@me", 120);
}

#[test]
fn a_rate_limited_heartbeat_is_never_treated_as_refused() {
   set("achievementBypass", true);
   begin(|call| {
      if call.contains("/heartbeat") {
         return (429, r#"{"retry_after":1}"#.to_owned());
      }
      refused_achievement(call)
   });
   elapse(8);
   let quest = || run_state().queue(|items| (items[0].done, items[0].note.clone()));
   let (done, note) = quest();
   assert!(!done && !note.contains("declines"), "{done} {note}");
   elapse(82);
   // The failure cap ends the quest in the end, but not as a refused path.
   assert!(!quest().1.contains("declines"), "{}", quest().1);
   assert_eq!(sent_to("/oauth2/"), Vec::<String>::new());
}

/// Two quests that are complete and unclaimed.
fn two_rewards() -> (u16, String) {
   listed(&["a", "b"].map(|id| quest(id, "WATCH_VIDEO", 20, true).replace(
      r#"{"enrolled_at":"x"}"#,
      r#"{"enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z"}"#,
   )))
}

#[test]
fn pausing_a_quest_drops_its_pending_claim() {
   set("tryToClaimReward", true);
   begin(|call| {
      if call == SCAN {
         return two_rewards();
      }
      pause_quest("b");
      (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned())
   });
   elapse(20);
   assert_eq!(sent_to("/claim-reward").len(), 1);
}

#[test]
fn turning_claiming_off_drops_the_pending_claims() {
   set("tryToClaimReward", true);
   begin(|call| {
      if call == SCAN {
         return two_rewards();
      }
      set("tryToClaimReward", false);
      (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned())
   });
   elapse(20);
   assert_eq!(sent_to("/claim-reward").len(), 1);
}

#[test]
fn turning_enrollment_off_drops_the_pending_enrolls() {
   set("autoEnroll", true);
   number("randomDelay", 0.0);
   host::with(|h| {
      h.user = Some(11);
      h.clock = 1_000_000;
      h.server = Some(|call| {
         if call == SCAN {
            return listed(&["a", "b"].map(|id| quest(id, "WATCH_VIDEO", 20, false)));
         }
         set("autoEnroll", false);
         (200, "{}".to_owned())
      });
   });
   start();
   elapse(5);
   assert_eq!(sent_to("/enroll").len(), 1);
}

#[test]
fn a_quest_claimed_elsewhere_gets_no_more_progress() {
   begin(|call| {
      if call == SCAN {
         let listed_quest = quest("v", "WATCH_VIDEO", 600, true);
         return listed(&[if host::with(|h| h.clock) < 1_020_000 {
            listed_quest
         } else {
            listed_quest.replace(
               r#"{"enrolled_at":"x"}"#,
               r#"{"enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z","claimed_at":"2026-01-01T00:00:00Z"}"#,
            )
         }]);
      }
      (200, "{}".to_owned())
   });
   elapse(32);
   sent();
   elapse(60);
   assert_eq!(sent_to("/video-progress"), Vec::<String>::new());
}

#[test]
fn a_completion_that_arrives_during_a_pause_is_not_posted_again() {
   begin(video);
   elapse(2);
   host::with(|h| h.held = true);
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 1_000);
      turn().await;
   });
   assert!(host::poll(pass.as_mut()).is_pending(), "the post was not in flight");
   pause_queue();
   host::with(|h| {
      h.held = false;
      h.replies.push_back(progress("WATCH_VIDEO", 20, true));
   });
   assert!(host::poll(pass.as_mut()).is_ready());
   sent();
   start();
   elapse(20);
   assert_eq!(sent_to("/video-progress"), Vec::<String>::new());
}

#[test]
fn an_expired_quest_gets_no_more_progress() {
   begin(|call| {
      if call == SCAN {
         // 1_010 seconds after the epoch, ten seconds into the run.
         return listed(&[quest("v", "WATCH_VIDEO", 600, true).replace(
            r#""config":{"#,
            r#""config":{"expires_at":"1970-01-01T00:16:50Z","#,
         )]);
      }
      (200, "{}".to_owned())
   });
   elapse(10);
   sent();
   elapse(19);
   assert_eq!(sent_to("/video-progress"), Vec::<String>::new());
}

#[test]
fn stopping_a_loading_badge_run_fetches_no_catalog() {
   begin(|call| {
      if call.starts_with("GET /users/@me?") {
         stop();
         return (200, r#"{"analytics_token":"t"}"#.to_owned());
      }
      (200, "[]".to_owned())
   });
   stop();
   sent();
   host::run(start_badge(20));
   assert_eq!(sent_to("games.json"), Vec::<String>::new());
}

/// A finished quest that awaits its claim, and a video quest still running.
fn claim_and_video(call: &str) -> (u16, String) {
   if call == SCAN {
      return listed(&[
         quest("c", "WATCH_VIDEO", 20, true)
            .replace(r#"{"enrolled_at":"x"}"#, r#"{"enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z"}"#),
         quest("v", "WATCH_VIDEO", 600, true),
      ]);
   }
   if call.contains("/claim-reward") {
      return (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned());
   }
   (200, "{}".to_owned())
}

fn serve(server: fn(&str) -> (u16, String)) {
   host::with(|h| h.server = Some(server));
}

/// Runs until the next list read is due, with a claim and a video post pending
/// on that same tick.
fn reach_the_due_read() {
   begin(claim_and_video);
   elapse(30);
   sent();
   set("tryToClaimReward", true);
   run_state().queue_mut(|items| items.iter_mut().for_each(|item| item.next_due = 0));
}

fn banners() -> usize {
   host::with(|h| h.banners.len())
}

#[test]
fn a_signed_out_list_read_is_the_last_request() {
   reach_the_due_read();
   serve(|call| if call == SCAN { (401, "{}".to_owned()) } else { claim_and_video(call) });
   elapse(1);
   assert_eq!(sent(), ["31: GET /quests/@me"]);
   elapse(120);
   assert_eq!(sent(), Vec::<String>::new());
   assert_eq!(banners(), 1);
   assert!(!running());
   assert!(status_text().contains("401"), "{}", status_text());
   // Status reads nothing, and only an explicit Start goes on, with a scan.
   assert_eq!(sent(), Vec::<String>::new());
   serve(claim_and_video);
   start();
   assert!(!status_text().contains("401"), "{}", status_text());
   elapse(1);
   assert_eq!(sent().first().map(String::as_str), Some("152: GET /quests/@me"));
}

/// No claim and no task write follows a rejected list until one is accepted.
fn a_rejected_list_blocks_work(server: fn(&str) -> (u16, String)) {
   reach_the_due_read();
   serve(server);
   elapse(1);
   assert_eq!(sent(), ["31: GET /quests/@me"]);
   elapse(20);
   assert_eq!(sent(), Vec::<String>::new());
   pause_queue();
   elapse(5);
   start();
   elapse(4);
   assert_eq!(sent(), Vec::<String>::new());
   elapse(30);
   assert_eq!(sent(), ["61: GET /quests/@me"]);
   serve(claim_and_video);
   elapse(40);
   let work = sent();
   assert!(work.first().is_some_and(|line| line.ends_with(SCAN)), "{work:?}");
   assert!(work.iter().any(|line| line.contains("/claim-reward")), "{work:?}");
   assert!(work.iter().any(|line| line.contains("/video-progress")), "{work:?}");
}

#[test]
fn a_malformed_list_blocks_work() {
   a_rejected_list_blocks_work(|call| {
      if call == SCAN { (200, "<html>".to_owned()) } else { claim_and_video(call) }
   });
}

#[test]
fn a_denied_list_blocks_work() {
   a_rejected_list_blocks_work(|call| {
      if call == SCAN { (403, "{}".to_owned()) } else { claim_and_video(call) }
   });
}

#[test]
fn a_failed_list_blocks_work() {
   a_rejected_list_blocks_work(|call| {
      if call == SCAN { (500, "{}".to_owned()) } else { claim_and_video(call) }
   });
}

#[test]
fn a_lost_list_blocks_work() {
   a_rejected_list_blocks_work(|call| {
      if call == SCAN { (0, String::new()) } else { claim_and_video(call) }
   });
}

#[test]
fn a_list_that_fails_during_a_pause_blocks_work_after_the_resume() {
   reach_the_due_read();
   serve(|call| if call == SCAN { (500, "{}".to_owned()) } else { claim_and_video(call) });
   host::with(|h| h.held = true);
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 1_000);
      turn().await;
   });
   assert!(host::poll(pass.as_mut()).is_pending(), "the read was not in flight");
   pause_queue();
   host::with(|h| h.held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
   sent();
   start();
   elapse(10);
   assert_eq!(sent(), Vec::<String>::new());
}

#[test]
fn five_failed_list_reads_in_a_row_stop_the_run() {
   begin(|_| (500, "{}".to_owned()));
   elapse(600);
   assert_eq!(sent().len(), 5);
   assert!(!running());
   assert_eq!(banners(), 1);
   assert!(status_text().contains("5 times"), "{}", status_text());
}

#[test]
fn rate_limited_list_reads_do_not_stop_the_run() {
   begin(|_| (429, r#"{"retry_after":1}"#.to_owned()));
   elapse(600);
   assert!(sent().len() > 5);
   assert!(running());
   assert_eq!(banners(), 0);
}

#[test]
fn a_signed_out_task_write_silences_its_sibling() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("v", "WATCH_VIDEO", 600, true), quest("g", "PLAY_ON_DESKTOP", 600, true)]);
      }
      (401, "{}".to_owned())
   });
   elapse(1);
   sent();
   run_state().queue_mut(|items| items.iter_mut().for_each(|item| item.next_due = 0));
   host::with(|h| {
      h.held = true;
      h.sleep_held = true;
   });
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 2_000);
      turn().await;
   });
   assert!(host::poll(pass.as_mut()).is_pending(), "the writes were not queued");
   assert_eq!(sent().len(), 1);
   host::with(|h| h.held = false);
   assert!(host::poll(pass.as_mut()).is_pending(), "the sibling was not waiting");
   host::with(|h| h.sleep_held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
   elapse(120);
   assert_eq!(sent(), Vec::<String>::new());
   assert_eq!(banners(), 1);
   assert!(!running());
}

#[test]
fn a_signed_out_claim_is_the_last_request() {
   set("tryToClaimReward", true);
   begin(|call| if call == SCAN { two_rewards() } else { (401, "{}".to_owned()) });
   elapse(120);
   assert_eq!(sent_to("/claim-reward").len(), 1);
   assert_eq!(sent().len(), 2);
   assert_eq!(banners(), 1);
   assert!(!running());
}

#[test]
fn a_signed_out_enrollment_is_the_last_request() {
   set("autoEnroll", true);
   begin(|_| (200, "{}".to_owned()));
   host::with(|h| h.replies = [
      listed(&["a", "b"].map(|id| quest(id, "WATCH_VIDEO", 20, false))),
      (401, "{}".to_owned()),
   ].into());
   elapse(120);
   assert_eq!(sent().len(), 2);
   assert_eq!(banners(), 1);
   assert!(!running());
}

/// An achievement quest, with the bypass on, whose channel lookup answers
/// `lookup`. The plugin touches no authorization and no activity proxy.
fn a_failed_lookup_authorizes_nothing(lookup: fn(&str) -> (u16, String)) {
   set("achievementBypass", true);
   begin(lookup);
   elapse(120);
   assert_eq!(sent_to("/users/@me/channels").first().map(|line| line.ends_with("/users/@me/channels")), Some(true));
   assert_eq!(sent_to("/oauth2/"), Vec::<String>::new());
   assert_eq!(sent_to("discordsays"), Vec::<String>::new());
}

/// A lookup that fails for good leaves the quest refused, with no beat sent.
fn declined_without_a_heartbeat() {
   let (done, completed, note) = run_state()
      .queue(|items| (items[0].done, items[0].completed, items[0].note.clone()));
   assert!(done && !completed && note.contains("declines"), "{done} {completed} {note}");
   assert_eq!(sent_to("/heartbeat"), Vec::<String>::new());
}

fn lookup_answers(call: &str, status: u16, body: &str) -> (u16, String) {
   if call == "GET /users/@me/channels" {
      return (status, body.to_owned());
   }
   refused_achievement(call)
}

#[test]
fn a_signed_out_lookup_authorizes_nothing_and_stops() {
   a_failed_lookup_authorizes_nothing(|call| lookup_answers(call, 401, "{}"));
   assert!(!running());
   assert_eq!(banners(), 1);
}

#[test]
fn a_denied_lookup_authorizes_nothing() {
   a_failed_lookup_authorizes_nothing(|call| lookup_answers(call, 403, "{}"));
   declined_without_a_heartbeat();
}

#[test]
fn a_rate_limited_lookup_authorizes_nothing() {
   set("achievementBypass", true);
   begin(|call| lookup_answers(call, 429, r#"{"retry_after":5}"#));
   let quest = || run_state().queue(|items| (items[0].done, items[0].note.clone()));
   elapse(8);
   let (done, note) = quest();
   assert!(!done && !note.contains("declines"), "{done} {note}");
   elapse(112);
   assert!(!quest().1.contains("declines"), "{}", quest().1);
   assert_eq!(sent_to("/oauth2/"), Vec::<String>::new());
   assert_eq!(sent_to("discordsays"), Vec::<String>::new());
   assert_eq!(sent_to("/heartbeat"), Vec::<String>::new());
}

#[test]
fn a_failing_lookup_authorizes_nothing() {
   a_failed_lookup_authorizes_nothing(|call| lookup_answers(call, 500, "{}"));
   declined_without_a_heartbeat();
}

#[test]
fn a_lost_lookup_authorizes_nothing() {
   a_failed_lookup_authorizes_nothing(|call| lookup_answers(call, 0, ""));
   declined_without_a_heartbeat();
}

#[test]
fn a_lookup_with_no_channel_authorizes_nothing() {
   a_failed_lookup_authorizes_nothing(|call| {
      if call == "GET /users/@me/guilds" {
         return (200, "[]".to_owned());
      }
      lookup_answers(call, 200, "[]")
   });
}

#[test]
fn a_late_signed_out_answer_from_an_old_run_does_not_halt_the_new_one() {
   begin(video);
   elapse(1);
   host::with(|h| h.held = true);
   let mut check = std::pin::pin!(quest::snapshot());
   assert!(host::poll(check.as_mut()).is_pending());
   stop();
   start();
   host::with(|h| {
      h.held = false;
      h.replies.push_back((401, "{}".to_owned()));
   });
   assert!(host::poll(check.as_mut()).is_ready());
   assert!(running());
   assert_eq!(banners(), 0);
}

#[test]
fn a_late_completion_from_an_old_run_changes_no_quest() {
   begin(video);
   elapse(2);
   host::with(|h| h.held = true);
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 1_000);
      turn().await;
   });
   assert!(host::poll(pass.as_mut()).is_pending(), "the post was not in flight");
   stop();
   start();
   run_state().set_queue(vec![fixtures::item("v", quest::Kind::Video)]);
   host::with(|h| {
      h.held = false;
      h.replies.push_back(progress("WATCH_VIDEO", 20, true));
   });
   assert!(host::poll(pass.as_mut()).is_ready());
   assert!(!run_state().queue(|items| items[0].completed));
   assert_eq!(host::with(|h| h.toasts.len()), 0);
}

#[test]
fn a_rate_limited_list_read_blocks_work() {
   reach_the_due_read();
   serve(|call| if call == SCAN { (429, r#"{"retry_after":1}"#.to_owned()) } else { claim_and_video(call) });
   elapse(20);
   assert_eq!(sent(), ["31: GET /quests/@me"]);
   // A pause that lands during the next read does not open the gate either.
   host::with(|h| h.clock += 15_000);
   host::with(|h| h.held = true);
   let mut pass = std::pin::pin!(turn());
   assert!(host::poll(pass.as_mut()).is_pending(), "the read was not in flight");
   pause_queue();
   host::with(|h| h.held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
   sent();
   start();
   elapse(20);
   assert!(sent().iter().all(|line| line.ends_with(SCAN)));
}

#[test]
fn a_list_of_the_wrong_shape_is_a_failed_read() {
   reach_the_due_read();
   for (read, shape) in [
      "{}",
      r#"{"message":"x"}"#,
      r#"{"quests":null}"#,
      r#"{"quests":{}}"#,
   ].into_iter().enumerate() {
      host::with(|h| h.replies.push_back((200, shape.to_owned())));
      elapse(if read == 0 { 1 } else { 30 });
      let work = sent();
      assert!(work.len() == 1 && work[0].ends_with(SCAN), "{shape}: {work:?}");
      assert_eq!(run_state().scan_failures.get(), read as u32 + 1, "{shape}");
   }
}

#[test]
fn an_empty_list_is_accepted_in_both_shapes() {
   for shape in [r#"{"quests":[]}"#, "[]"] {
      stop();
      host::with(|h| {
         h.user = Some(11);
         h.clock += 60_000;
         h.replies.push_back((200, shape.to_owned()));
      });
      start();
      elapse(1);
      assert_eq!(run_state().scan_failures.get(), 0, "{shape}");
      assert!(matches!(run_state().scan.get(), Scan::Idle), "{shape}");
   }
}

/// Runs one pass of the loop with its request held, changes the world, then
/// lets the pass end.
fn held_pass(change: impl FnOnce()) {
   host::with(|h| h.held = true);
   let mut pass = std::pin::pin!(async {
      host::with(|h| h.clock += 1_000);
      turn().await;
   });
   assert!(host::poll(pass.as_mut()).is_pending(), "nothing was in flight");
   change();
   host::with(|h| h.held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
}

fn sign_in(user: Option<u64>) {
   host::with(|h| h.user = user);
}

#[test]
fn a_late_completion_for_another_account_changes_nothing() {
   set("tryToClaimReward", true);
   begin(video);
   elapse(2);
   sent();
   let seen = || run_state().queue(|items| (items[0].progress, items[0].completed));
   let before = seen();
   held_pass(|| {
      sign_in(Some(22));
      host::with(|h| h.replies.push_back(progress("WATCH_VIDEO", 20, true)));
   });
   assert_eq!(seen(), before);
   sent();
   elapse(60);
   assert_eq!(sent(), Vec::<String>::new());
}

#[test]
fn an_account_change_without_a_callback_ends_the_run() {
   for before in [Some(11), None] {
      stop();
      sign_in(Some(11));
      begin(video);
      elapse(1);
      sent();
      let shown = banners();
      // A missing account for a moment sends nothing and keeps the queue.
      sign_in(before);
      if before.is_none() {
         elapse(20);
         assert_eq!(sent(), Vec::<String>::new());
         assert!(running() && run_state().queue(|items| items.len() == 1));
      }
      sign_in(Some(22));
      elapse(60);
      assert_eq!(sent(), Vec::<String>::new(), "{before:?}");
      assert!(!running(), "{before:?}");
      assert_eq!(banners(), shown + 1, "{before:?}");
   }
}

#[test]
fn a_request_dropped_while_the_account_is_missing_is_not_a_failure() {
   begin(video);
   elapse(2);
   held_pass(|| sign_in(None));
   sign_in(Some(11));
   assert_eq!(run_state().queue(|items| items[0].failures), 0);
   assert!(running());
}

#[test]
fn start_without_an_account_sends_nothing_until_the_next_start() {
   host::with(|h| {
      h.clock = 1_000_000;
      h.server = Some(video);
   });
   start();
   elapse(10);
   assert!(!running());
   assert_eq!(host::with(|h| h.toasts.len()), 1);
   sign_in(Some(11));
   elapse(60);
   assert_eq!(sent(), Vec::<String>::new());
   start();
   elapse(1);
   assert_eq!(sent().len(), 1);
}

#[test]
fn a_late_list_failure_from_an_old_run_counts_for_nothing() {
   begin(video);
   held_pass(|| {
      stop();
      start();
      host::with(|h| h.replies.push_back((500, "{}".to_owned())));
   });
   assert_eq!(run_state().scan_failures.get(), 0);
   sent();
   elapse(1);
   assert_eq!(sent().first().map(|line| line.ends_with(SCAN)), Some(true));
}

/// Writes that wait for their pacing slot when the account changes never leave.
#[test]
fn writes_queued_across_an_account_change_never_leave() {
   use crate::host::discord_write::WriteMethod;
   fn claim(_: &str) -> (u16, String) { two_rewards() }
   fn enrollment(_: &str) -> (u16, String) { listed(&[quest("v", "WATCH_VIDEO", 20, false)]) }
   fn badge_batch(call: &str) -> (u16, String) {
      if call.contains("games.json") {
         return (200, r#"[{"id":"1","executables":[{"os":"win32","name":"g.exe"}]}]"#.to_owned());
      }
      (200, r#"{"analytics_token":"t"}"#.to_owned())
   }
   let cases: [(&str, fn(&str) -> (u16, String)); 3] =
      [("tryToClaimReward", claim), ("autoEnroll", enrollment), ("badge", badge_batch)];
   for (case, server) in cases {
      stop();
      host::with(|h| {
         h.settings.clear();
         h.user = Some(11);
         h.clock += 1_000_000;
         h.server = Some(server);
      });
      if case == "badge" {
         host::run(start_badge(1));
      } else {
         set(case, true);
         start();
      }
      host::run(traffic::send_once(traffic::Lease::current().unwrap(), WriteMethod::Post, "/first", None, || true)).unwrap();
      sent();
      host::with(|h| h.sleep_held = true);
      let mut pass = std::pin::pin!(turn());
      assert!(host::poll(pass.as_mut()).is_pending(), "{case}: the write was not queued");
      sent();
      sign_in(Some(22));
      host::with(|h| h.sleep_held = false);
      assert!(host::poll(pass.as_mut()).is_ready());
      assert_eq!(sent(), Vec::<String>::new(), "{case}");
   }
}

#[test]
fn a_signed_out_answer_during_a_pause_still_ends_the_run() {
   fn on_list(call: &str) -> (u16, String) {
      if call == SCAN { (401, "{}".to_owned()) } else { claim_and_video(call) }
   }
   fn on_write(call: &str) -> (u16, String) {
      if call == SCAN { claim_and_video(call) } else { (401, "{}".to_owned()) }
   }
   for (case, server) in [("list read", on_list as fn(&str) -> (u16, String)), ("task write", on_write)] {
      stop();
      sent();
      host::with(|h| h.clock += 1_000_000);
      begin(claim_and_video);
      elapse(if case == "task write" { 1 } else { 0 });
      serve(server);
      run_state().queue_mut(|items| items.iter_mut().for_each(|item| item.next_due = 0));
      host::with(|h| h.clock += 2_000);
      let shown = banners();
      held_pass(pause_queue);
      assert_eq!(banners(), shown + 1, "{case}");
      assert!(!running(), "{case}");
      sent();
      // The Resume button and command only act on a paused run.
      assert!(!matches!(run_state().engine.get(), Engine::Paused(_)), "{case}");
      elapse(60);
      assert_eq!(sent(), Vec::<String>::new(), "{case}");
   }
}

#[test]
fn a_signed_out_badge_request_ends_the_run() {
   fn on_read(_: &str) -> (u16, String) { (401, "{}".to_owned()) }
   fn on_write(call: &str) -> (u16, String) {
      if call.contains("games.json") {
         return (200, r#"[{"id":"1","executables":[{"os":"win32","name":"g.exe"}]}]"#.to_owned());
      }
      if call.starts_with("GET /users/@me?") {
         return (200, r#"{"analytics_token":"t"}"#.to_owned());
      }
      (401, "{}".to_owned())
   }
   for (case, server) in [("analytics read", on_read as fn(&str) -> (u16, String)), ("science write", on_write)] {
      host::with(|h| {
         h.user = Some(11);
         h.clock += 1_000_000;
         h.server = Some(server);
      });
      let shown = banners();
      host::run(start_badge(1));
      elapse(5);
      assert_eq!(banners(), shown + 1, "{case}");
      assert!(!badge::present(), "{case}");
      sent();
      elapse(60);
      assert_eq!(sent(), Vec::<String>::new(), "{case}");
   }
}

#[test]
fn a_channel_lookup_from_an_old_run_is_not_reused() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("a", "PLAY_ACTIVITY", 600, true)]);
      }
      if call == "GET /users/@me/channels" {
         // Stop and Start land while the first lookup is in flight.
         if sent_to("/users/@me/channels").len() == 1 {
            stop();
            start();
         }
         return (200, r#"[{"id":"7","type":1}]"#.to_owned());
      }
      progress("PLAY_ACTIVITY", 30, false)
   });
   elapse(10);
   assert_eq!(sent_to("/users/@me/channels").len(), 2);
}

#[test]
fn a_late_restriction_from_an_old_run_leaves_the_new_run_alone() {
   fn restart() {
      stop();
      start();
   }
   fn switch() {
      sign_in(Some(22));
      on_account_switched(22);
      start();
   }
   // A restriction stays in memory, so each case has its own first account.
   for (case, change, first, last) in [("restart", restart as fn(), 11, 11), ("switch", switch, 33, 22)] {
      stop();
      host::with(|h| h.clock += 1_000_000);
      sign_in(Some(first));
      serve(video);
      start();
      let mut shown = 0;
      held_pass(|| {
         change();
         shown = banners();
         host::with(|h| h.replies.push_back(
            (200, r#"{"quests":[],"quest_access_suspended_until":"2099-01-01T00:00:00Z"}"#.to_owned())));
      });
      assert_eq!(banners(), shown, "{case}");
      assert!(running(), "{case}");
      // The restriction belongs to the account that asked, also after a restart.
      assert_eq!(traffic::suspended(), first == last, "{case}");
      sent();
      if first != last {
         elapse(1);
         assert_eq!(sent().first().map(|line| line.ends_with(SCAN)), Some(true), "{case}");
      }
   }
}

fn queued_ids() -> Vec<String> {
   run_state().queue(|items| items.iter().map(|item| item.id.clone()).collect())
}

fn toasts() -> Vec<String> {
   host::with(|h| std::mem::take(&mut h.toasts))
}

fn title_now() -> String {
   run_state().queue(|items| panel::card(items, false).title)
}

fn held_scans() -> usize {
   sent_to("GET /quests/@me").len()
}

#[test]
fn auto_start_waits_for_the_first_user() {
   serve(video);
   host::with(|h| h.clock = 1_000_000);
   auto_start();
   elapse(30);
   assert_eq!((sent(), toasts()), (Vec::<String>::new(), Vec::<String>::new()));
   sign_in(Some(11));
   elapse(10);
   assert_eq!(held_scans(), 1);
   assert!(running());
}

#[test]
fn a_stop_or_a_manual_start_ends_the_auto_start_wait() {
   serve(video);
   host::with(|h| h.clock = 1_000_000);
   auto_start();
   stop();
   sign_in(Some(11));
   elapse(10);
   assert_eq!((sent(), running()), (Vec::<String>::new(), false));

   sign_in(None);
   auto_start();
   sign_in(Some(11));
   start();
   elapse(10);
   sign_in(Some(22));
   sent();
   elapse(120);
   assert_eq!((sent(), running()), (Vec::<String>::new(), false));
}

#[test]
fn a_stored_cooldown_with_no_waiting_signup_is_not_blocked() {
   begin(video);
   cooldown::record(11, 100_000_000).unwrap();
   elapse(1);
   run_state().queue_mut(|items| items.iter_mut().for_each(|item| item.done = true));
   assert!(!title_now().starts_with("blocked"), "{}", title_now());
   assert!(!status_text().contains("Queue complete"), "{}", status_text());
}

#[test]
fn a_quest_held_by_a_pause_filter_reads_as_waiting() {
   pause_quest("v");
   begin(video);
   pause_quest("v");
   elapse(5);
   assert!(title_now().starts_with("waiting"), "{}", title_now());
   assert!(!status_text().contains("Queue complete"), "{}", status_text());
   assert!(!status_text().contains("Queue empty"), "{}", status_text());
}

#[test]
fn notify_off_silences_a_completion_found_by_a_scan() {
   set("notify", false);
   begin(video);
   elapse(1);
   serve(|call| {
      if call == SCAN {
         return (200, format!(r#"{{"quests":[{}]}}"#, quest("v", "WATCH_VIDEO", 20, true)
            .replace(r#""enrolled_at":"x""#, r#""enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z""#)));
      }
      (500, "{}".to_owned())
   });
   run_state().last_scan.set(0);
   elapse(5);
   assert!(run_state().queue(|items| items[0].completed));
   assert_eq!(toasts(), Vec::<String>::new());
}

#[test]
fn a_captcha_answer_is_never_a_completion() {
   begin(|call| {
      if call.contains("/video-progress") {
         return (200, r#"{"completed_at":"2026-01-01T00:00:00Z","captcha_sitekey":"s"}"#.to_owned());
      }
      video(call)
   });
   elapse(10);
   assert!(!run_state().queue(|items| items[0].completed));
   assert_eq!(toasts(), Vec::<String>::new());
}

fn denied_video<const STATUS: u16>(call: &str) -> (u16, String) {
   if call.contains("/video-progress") { return (STATUS, "{}".to_owned()); }
   video(call)
}

fn denied_activity<const STATUS: u16>(call: &str) -> (u16, String) {
   if call.contains("/heartbeat") { return (STATUS, "{}".to_owned()); }
   activity(call)
}

fn denied_desktop<const STATUS: u16>(call: &str) -> (u16, String) {
   if call == SCAN { return listed(&[quest("g", "PLAY_ON_DESKTOP", 60, true)]); }
   (STATUS, "{}".to_owned())
}

#[test]
fn a_permanent_denial_ends_the_task_after_one_write() {
   type Server = fn(&str) -> (u16, String);
   let table: [(u16, [Server; 3]); 4] = [
      (400, [denied_video::<400>, denied_activity::<400>, denied_desktop::<400>]),
      (403, [denied_video::<403>, denied_activity::<403>, denied_desktop::<403>]),
      (404, [denied_video::<404>, denied_activity::<404>, denied_desktop::<404>]),
      (410, [denied_video::<410>, denied_activity::<410>, denied_desktop::<410>]),
   ];
   for (status, servers) in table {
      for (kind, server) in ["video", "activity", "desktop"].into_iter().zip(servers) {
         stop();
         begin(server);
         sent();
         elapse(60);
         assert_eq!(sent_to("WriteMethod").len(), 1, "{status} {kind}");
         run_state().queue(|items| assert!(items[0].done && !items[0].completed, "{status} {kind}"));
      }
   }
}

#[test]
fn an_uncertain_achievement_answer_is_not_a_completion() {
   begin(|call| {
      if call.contains("/heartbeat") { (409, "{}".to_owned()) } else { refused_achievement(call) }
   });
   elapse(200);
   assert_eq!(sent_to("/heartbeat").len(), MAX_FAILURES as usize);
   assert_eq!(sent_to("/oauth2/"), Vec::<String>::new());
   assert!(!run_state().queue(|items| items[0].completed));
   assert_eq!(toasts(), Vec::<String>::new());
}

#[test]
fn a_refused_enrollment_is_not_sent_again() {
   begin(|call| {
      if call == SCAN { return listed(&[quest("v", "WATCH_VIDEO", 20, false)]); }
      (500, "{}".to_owned())
   });
   set("autoEnroll", true);
   elapse(10);
   run_state().last_scan.set(0);
   elapse(10);
   assert_eq!(sent_to("/enroll").len(), 1);
   // A quest the server lists as enrolled still runs.
   serve(video);
   run_state().last_scan.set(0);
   elapse(10);
   assert_eq!(queued_ids(), ["v"]);
}

/// The answer to one read of the quest list, with no queue loop around it.
fn read_once() -> Result<u16, traffic::Error> {
   let lease = traffic::Lease::current().unwrap();
   host::run(traffic::get(lease, "/quests/@me".to_owned(), || true)).map(|response| response.status)
}

#[test]
fn a_rate_limit_returns_at_once_with_the_longest_deadline() {
   fn limited(seconds: &str) {
      host::with(|h| h.replies.push_back((429, format!(r#"{{"retry_after":{seconds},"global":true}}"#))));
   }
   sign_in(Some(11));
   host::with(|h| h.clock = 1_000_000);
   let now = || host::with(|h| h.clock);
   limited("0");
   assert_eq!(read_once(), Err(traffic::Error::Limited(1_060_000)));
   assert_eq!(read_once(), Err(traffic::Error::Limited(1_060_000)));
   assert_eq!((now(), sent_to("/quests").len()), (1_000_000, 1));
   host::with(|h| h.clock = 2_000_000);
   limited("172800");
   assert_eq!(read_once(), Err(traffic::Error::Limited(174_800_000)));
}

#[test]
fn a_limit_with_no_reachable_end_halts_the_run() {
   begin(|_| (429, r#"{"retry_after":1e30,"global":true}"#.to_owned()));
   elapse(2);
   assert!(!running());
   assert_eq!(banners(), 1);
}

#[test]
fn an_enrollment_limit_survives_a_failed_save() {
   begin(|call| {
      if call == SCAN { return listed(&[quest("v", "WATCH_VIDEO", 20, false)]); }
      (429, r#"{"retry_after":600}"#.to_owned())
   });
   set("autoEnroll", true);
   host::with(|h| h.storage_fails = true);
   elapse(10);
   run_state().last_scan.set(0);
   elapse(10);
   assert_eq!(sent_to("/enroll").len(), 1);
   assert!(cooldown::until(Some(11)) > 1_500_000);
}

#[test]
fn pause_filters_never_pass_to_another_account() {
   serve(video);
   sign_in(Some(11));
   pause_command("v");
   start();
   assert!(!run_state().paused(Vec::is_empty), "the owner keeps the filter");
   stop();
   pause_command("w");
   sign_in(Some(22));
   start();
   assert!(run_state().paused(Vec::is_empty));
}

fn terminal(call: &str) -> bool {
   call.contains("/heartbeat") && call.contains(r#""terminal":true"#)
}

/// An activity quest with a DM whose target the first beat reaches.
fn activity(call: &str) -> (u16, String) {
   if call == SCAN {
      return listed(&[quest("a", "PLAY_ACTIVITY", 30, true)]);
   }
   if call == "GET /users/@me/channels" {
      return (200, r#"[{"id":"7","type":1}]"#.to_owned());
   }
   progress("PLAY_ACTIVITY", 30, false)
}

/// No success without a readable `completed_at`, and the final write is not
/// sent again.
fn unconfirmed_until_a_scan(server: fn(&str) -> (u16, String), last: fn(&str) -> bool) {
   begin(server);
   elapse(100);
   let finals = host::with(|h| h.requests.iter().filter(|r| last(&r.1)).count());
   assert_eq!(finals, 1);
   run_state().queue(|items| assert!(items[0].done && !items[0].completed, "{}", items[0].note));
   run_state().queue(|items| assert_eq!(items[0].note, "waiting for confirmation"));
   assert_eq!((toasts(), banners()), (Vec::<String>::new(), 0));
}

#[test]
fn a_terminal_beat_without_completed_at_is_not_a_completion() {
   unconfirmed_until_a_scan(activity, terminal);
}

#[test]
fn a_lost_terminal_beat_completes_nothing() {
   unconfirmed_until_a_scan(
      |call| {
         if terminal(call) { return (0, String::new()); }
         if call.contains("/heartbeat") { return progress("ACHIEVEMENT_IN_ACTIVITY", 1, false); }
         refused_achievement(call)
      },
      terminal,
   );
}

#[test]
fn a_failed_terminal_beat_completes_nothing() {
   unconfirmed_until_a_scan(
      |call| {
         if terminal(call) { return (500, "{}".to_owned()); }
         if call.contains("/heartbeat") { return progress("ACHIEVEMENT_IN_ACTIVITY", 1, false); }
         refused_achievement(call)
      },
      terminal,
   );
}

#[test]
fn a_failed_final_video_post_waits_for_a_scan_that_announces_once() {
   begin(|call| {
      if call.contains(r#""timestamp":20.000000"#) { return (500, "{}".to_owned()); }
      video(call)
   });
   while run_state().queue(|items| items.first().is_none_or(|item| !item.done)) {
      elapse(1);
   }
   run_state().queue(|items| {
      assert_eq!((items[0].completed, items[0].note.as_str()), (false, "waiting for confirmation"));
   });
   assert_eq!((toasts(), banners()), (Vec::<String>::new(), 0));
   serve(|call| {
      if call == SCAN {
         return listed(&[quest("v", "WATCH_VIDEO", 20, true).replace(
            r#""enrolled_at":"x""#,
            r#""enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z""#,
         )]);
      }
      (200, "{}".to_owned())
   });
   elapse(70);
   assert!(run_state().queue(|items| items[0].completed));
   assert_eq!(toasts().len(), 1);
}

#[test]
fn a_failed_guild_read_ends_the_walk() {
   begin(|call| {
      if call == "GET /guilds/1/channels" { return (500, "{}".to_owned()); }
      guild_walk(call)
   });
   elapse(3);
   assert_eq!(sent_to("/guilds/"), ["GET /guilds/1/channels"]);
}

#[test]
fn a_denied_channel_read_ends_the_activity_and_the_walk() {
   begin(|call| {
      if call == "GET /guilds/1/channels" { return (403, "{}".to_owned()); }
      guild_walk(call)
   });
   elapse(200);
   assert_eq!(sent_to("/guilds/"), ["GET /guilds/1/channels"]);
   run_state().queue(|items| assert!(items[0].done && !items[0].completed));
}

#[test]
fn only_one_guild_walk_runs_at_a_time() {
   number("gameConcurrency", 2.0);
   begin(|call| {
      if call == SCAN {
         return listed(&["a", "b"].map(|id| quest(id, "PLAY_ACTIVITY", 600, true)));
      }
      guild_walk(call)
   });
   run_state().begin_tick();
   host::run(tick());
   // Both activities are due in the same pass, and no lookup has run yet.
   run_state().queue_mut(|items| {
      for item in items {
         item.started = true;
         item.next_due = 0;
      }
   });
   assert_eq!(sent(), ["0: GET /quests/@me"]);
   held_pass(|| assert_eq!(sent_to("/users/@me/channels").len(), 1));
}

#[test]
fn a_held_diagnostic_read_from_an_old_run_is_rejected() {
   for change in [(|| stop()) as fn(), || sign_in(Some(22))] {
      begin(video);
      let quest_scan = || host::run(quest::snapshot()).map(|seen| seen.scanned);
      assert_eq!(quest_scan().unwrap(), 1);
      host::with(|h| h.held = true);
      let mut read = std::pin::pin!(quest::snapshot());
      assert!(host::poll(read.as_mut()).is_pending());
      change();
      host::with(|h| h.held = false);
      let std::task::Poll::Ready(result) = host::poll(read.as_mut()) else { panic!("still pending") };
      assert!(result.is_err(), "an answer for an ended run was returned");
   }
}

#[test]
fn suspensions_of_two_accounts_both_hold() {
   host::with(|h| h.clock = 1_000_000);
   traffic::suspend(11, 5_000_000);
   traffic::suspend(22, 2_000_000);
   traffic::suspend(11, 1_500_000);
   sign_in(Some(11));
   host::with(|h| h.clock = 3_000_000);
   assert!(traffic::suspended());
}

#[test]
fn logs_alerts_and_toasts_hold_no_server_or_user_text() {
   fn marked(call: &str) -> (u16, String) {
      let quest = |enrolled| quest("MARKID", "WATCH_VIDEO", 20, enrolled)
         .replace(r#""application":{"id":"123"}"#, r#""application":{"id":"123"},"messages":{"quest_name":"MARKNAME"}"#);
      if call == SCAN { return listed(&[quest(false)]); }
      if call.contains("/enroll") { return (200, r#"{"message":"MARKTEXT"}"#.to_owned()); }
      if call.contains("/video-progress") { return progress("WATCH_VIDEO", 20, true); }
      (403, r#"{"message":"MARKTEXT"}"#.to_owned())
   }
   fn marked_play(call: &str) -> (u16, String) {
      if call == SCAN {
         return listed(&[quest("MARKG", "PLAY_ON_DESKTOP", 60, true), quest("MARKA", "PLAY_ACTIVITY", 30, true)]);
      }
      if call == "GET /users/@me/channels" {
         return (200, r#"[{"id":"7","type":1,"name":"MARKTEXT"}]"#.to_owned());
      }
      (500, r#"{"message":"MARKTEXT"}"#.to_owned())
   }
   fn marked_lookup(call: &str) -> (u16, String) {
      if call == SCAN { return listed(&[quest("MARKA", "PLAY_ACTIVITY", 30, true)]); }
      (403, r#"{"message":"MARKTEXT"}"#.to_owned())
   }
   for server in [
      marked as fn(&str) -> (u16, String),
      marked_play,
      marked_lookup,
      |call| if call.contains("/video-progress") { (403, r#"{"message":"MARKTEXT"}"#.to_owned()) } else { marked(call) },
      |call| if call == SCAN {
         listed(&[quest("MARKID", "MARKTASK", 1, true).replace(r#""target":1"#, r#""MARKTEXT":1"#)
            .replace(r#""tasks""#, r#""MARKKEY""#)])
      } else { marked(call) },
   ] {
      stop();
      for key in ["verbose", "autoEnroll", "tryToClaimReward"] { set(key, true); }
      host::with(|h| {
         h.user = Some(11);
         h.clock += 1_000_000;
         h.server = Some(server);
      });
      start();
      pause_command("MARKFILTER");
      elapse(200);
   }
   stop();
   host::with(|h| {
      h.server = Some(|_| (403, r#"{"message":"MARKTEXT"}"#.to_owned()));
      h.replies.extend([
         (200, r#"{"analytics_token":"MARKTOKEN"}"#.to_owned()),
         (200, r#"[{"id":"1","name":"MARKGAME","executables":[{"os":"win32","name":"MARKEXE.exe"}]}]"#.to_owned()),
      ]);
   });
   host::run(start_badge(1));
   elapse(5);
   assert!(badge::snapshot().is_some_and(|run| run.state == badge::State::Failed));
   let (logs, shown) = host::with(|h| {
      let logs: Vec<_> = h.events.iter().filter(|event| event.starts_with("log ")).cloned().collect();
      (logs, [h.banners.join("\n"), h.toasts.join("\n")].join("\n"))
   });
   assert!(!logs.is_empty());
   assert!(logs.iter().all(|line| !line.contains("MARK")), "{logs:#?}");
   for mark in ["MARKTEXT", "MARKID", "MARKFILTER", "MARKTOKEN"] {
      assert!(!shown.contains(mark), "{mark}: {shown}");
   }
}

/// A badge run of account 11 that has loaded and sent nothing.
fn badge_of_eleven() {
   sign_in(Some(11));
   host::with(|h| {
      h.clock = 1_000_000;
      h.replies.extend([
         (200, r#"{"analytics_token":"t"}"#.to_owned()),
         (200, r#"[{"id":"1","name":"g","executables":[{"os":"win32","name":"g.exe"}]}]"#.to_owned()),
      ]);
   });
   host::run(start_badge(1));
   assert!(badge::present());
   sent();
}

#[test]
fn another_user_ends_a_paused_badge_run_before_anything_acts_on_it() {
   for act in [
      (|| {}) as fn(),
      || { pause_command("x"); },
      || { resume_command("x"); },
      || { status_text(); },
      || start(),
      || { on_account_switched(22); },
   ] {
      badge_of_eleven();
      pause_queue();
      let shown = banners();
      sign_in(Some(22));
      act();
      elapse(1);
      assert!(!badge::present());
      assert_eq!(sent_to("analytics_token"), Vec::<String>::new());
      assert_eq!(sent_to("/science"), Vec::<String>::new());
      assert_eq!(banners(), shown + 1);
      stop();
   }
}

#[test]
fn a_halt_reason_and_a_filter_never_reach_another_user() {
   begin(|_| (401, "{}".to_owned()));
   elapse(2);
   pause_command("v");
   let shown = banners();
   sign_in(Some(22));
   elapse(1);
   assert!(!status_text().contains("401"), "{}", status_text());
   assert!(run_state().paused(Vec::is_empty));
   assert_eq!(banners(), shown, "no run ended");
}

#[test]
fn a_finished_run_hands_nothing_to_another_user() {
   sign_in(Some(11));
   serve(video);
   start();
   run_state().engine.set(Engine::Finished);
   run_state().skip("s".to_owned());
   run_state().set_stream_key(Some(Ok("call:7:11".to_owned())));
   sign_in(Some(22));
   start();
   assert!(!skipped("s"));
   assert!(run_state().stream_key().is_none());
   assert!(running());
   assert_eq!(banners(), 0);
}

#[test]
fn a_missing_user_for_a_moment_keeps_a_badge_run() {
   badge_of_eleven();
   sign_in(None);
   elapse(3);
   sign_in(Some(11));
   assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Running));
   assert_eq!(sent(), Vec::<String>::new());
}

#[test]
fn a_diagnostic_read_from_an_old_run_is_cancelled_whatever_answers() {
   let answers = [
      (200, r#"{"quests":[]}"#),
      (500, "{}"),
      (200, r#"{"quests":[],"quest_access_suspended_until":"2099-01-01T00:00:00Z"}"#),
      (0, ""),
      (401, "{}"),
      (429, r#"{"retry_after":1,"global":true}"#),
   ];
   for (account, (status, body)) in (100..).zip(answers) {
      stop();
      host::with(|h| h.clock += 1_000_000);
      sign_in(Some(account));
      host::with(|h| h.held = true);
      let mut read = std::pin::pin!(quest::snapshot());
      assert!(host::poll(read.as_mut()).is_pending());
      stop();
      host::with(|h| {
         h.replies.push_back((status, body.to_owned()));
         h.held = false;
      });
      let std::task::Poll::Ready(result) = host::poll(read.as_mut()) else { panic!("still pending") };
      assert_eq!(result.err(), Some(traffic::Error::Cancelled.to_string()), "{status} {body}");
      assert_eq!(traffic::suspended(), body.contains("suspended"), "{status} {body}");
   }
}

#[test]
fn a_filter_on_a_completed_quest_does_not_hold_the_run_open() {
   fn done_and_short(call: &str) -> (u16, String) {
      if call == SCAN {
         return listed(&[
            quest("c", "WATCH_VIDEO", 20, true)
               .replace(r#"{"enrolled_at":"x"}"#, r#"{"enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z"}"#),
            quest("v", "WATCH_VIDEO", 20, true),
         ]);
      }
      (200, r#"{"completed_at":"2026-01-01T00:00:00Z"}"#.to_owned())
   }
   sign_in(Some(11));
   pause_command("c");
   begin(done_and_short);
   elapse(100);
   assert!(run_state().engine.get() == Engine::Finished, "{}", status_text());
}

#[test]
fn a_held_signup_is_not_an_empty_queue() {
   begin(|_| listed(&[quest("v", "WATCH_VIDEO", 20, false)]));
   set("autoEnroll", true);
   cooldown::record(11, 100_000_000).unwrap();
   elapse(2);
   assert!(status_text().contains("Signups blocked"), "{}", status_text());
}

#[test]
fn a_rate_limited_claim_keeps_the_run_open_until_it_is_sent() {
   set("tryToClaimReward", true);
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("c", "WATCH_VIDEO", 20, true).replace(
            r#""enrolled_at":"x""#, r#""enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z""#)]);
      }
      let claims = host::with(|h| h.requests.iter().filter(|r| r.1.contains("/claim-reward")).count());
      if claims == 1 { return (429, r#"{"retry_after":600}"#.to_owned()); }
      (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned())
   });
   elapse(700);
   assert_eq!(sent_to("/claim-reward").len(), 2);
   assert!(run_state().engine.get() == Engine::Finished);
}

#[test]
fn an_enrollment_limit_with_no_end_stops_signups_only() {
   set("autoEnroll", true);
   host::with(|h| {
      h.user = Some(11);
      h.clock = 1_000_000;
      h.server = Some(|call| {
         if call == SCAN {
            return listed(&[quest("u", "WATCH_VIDEO", 20, false), quest("v", "WATCH_VIDEO", 20, true)]);
         }
         if call.contains("/enroll") { return (429, r#"{"retry_after":1e30}"#.to_owned()); }
         video(call)
      });
   });
   start();
   elapse(120);
   assert!(running(), "{}", status_text());
   assert!(run_state().queue(|items| items.iter().any(|item| item.id == "v" && item.completed)));
   assert_eq!(sent_to("/enroll").len(), 1);
   assert!(status_text().contains("no reachable end"), "{}", status_text());
   assert!(cooldown::until(Some(11)) < u64::MAX, "the next run may sign up");
}

#[test]
fn a_quest_paused_while_its_signup_waits_keeps_the_run_open() {
   set("autoEnroll", true);
   sign_in(Some(11));
   serve(|call| {
      if call == SCAN {
         return listed(&[
            quest("u", "WATCH_VIDEO", 20, false),
            quest("d", "WATCH_VIDEO", 20, true).replace(
               r#""enrolled_at":"x""#, r#""enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z""#),
         ]);
      }
      (200, "{}".to_owned())
   });
   host::with(|h| h.clock = 1_000_000);
   start();
   // An earlier write takes the slot, so the signup has to wait.
   host::run(traffic::send_once(
      traffic::Lease::current().unwrap(), crate::host::discord_write::WriteMethod::Post, "/science", None, || true,
   )).unwrap();
   host::with(|h| h.sleep_held = true);
   let mut pass = std::pin::pin!(turn());
   assert!(host::poll(pass.as_mut()).is_pending());
   pause_command("u");
   host::with(|h| h.sleep_held = false);
   assert!(host::poll(pass.as_mut()).is_ready());
   assert_eq!(sent_to("/enroll"), Vec::<String>::new());
   assert!(running());
   assert!(title_now().starts_with("waiting"), "{}", title_now());
}

/// Runs until the first task settles, which is before the confirming scan.
fn elapse_until_settled() {
   for _ in 0..200 {
      elapse(1);
      if run_state().queue(|items| items.first().is_some_and(|item| item.done)) { return; }
   }
   panic!("the task never settled");
}

fn failed_final_post(call: &str) -> (u16, String) {
   if call.contains(r#""timestamp":20.000000"#) { return (500, "{}".to_owned()); }
   video(call)
}

#[test]
fn a_task_waiting_for_confirmation_is_neither_failed_nor_completed() {
   begin(failed_final_post);
   elapse_until_settled();
   for finished in [false, true] {
      if finished { elapse(5); }
      assert!((run_state().engine.get() == Engine::Finished) == finished);
      let status = status_text();
      assert!(status.contains("0/1 done     0 failed"), "{status}");
      assert!(status.contains("waiting for confirmation"), "{status}");
      assert!(!status.contains("FAILED") && !status.contains("COMPLETED"), "{status}");
      assert!(!status.contains("Queue complete"), "{status}");
      let card = run_state().queue(|items| panel::card(items, true));
      assert!(!card.title.contains("completed") && !card.title.contains("failed"), "{}", card.title);
      assert!(!card.subtitle.contains("failed"), "{}", card.subtitle);
      assert!(!card.progress.is_some_and(|progress| progress.start.contains("failed")));
      // The accepted progress stays on the bar, unlike a failed row's.
      assert!(run_state().queue(|items| panel::panel_progress_value(items)) > 0.0);
   }
}

#[test]
fn a_claimed_answer_clears_the_wait_for_confirmation_quietly() {
   begin(failed_final_post);
   elapse_until_settled();
   serve(|_| listed(&[quest("v", "WATCH_VIDEO", 20, true).replace(
      r#""enrolled_at":"x""#, r#""enrolled_at":"x","claimed_at":"2026-01-01T00:00:00Z""#)]));
   elapse(5);
   run_state().queue(|items| {
      assert!(items[0].claimed);
      assert_ne!(items[0].note, "waiting for confirmation");
   });
   assert_eq!(toasts(), Vec::<String>::new());
}

#[test]
fn a_guild_walk_of_an_ended_run_leaves_the_new_flag_set() {
   begin(guild_walk);
   let mut held = crate::fixtures::item("a", quest::Kind::Activity);
   held.started = true;
   run_state().set_queue(vec![held]);
   run_state().begin_tick();
   host::with(|h| h.held = true);
   let mut walk = std::pin::pin!(cached_stream_key(traffic::Lease::current().unwrap(), "a"));
   assert!(host::poll(walk.as_mut()).is_pending());
   stop();
   start();
   // The new run starts its own walk.
   run_state().walking.set(Some(run_state().run()));
   host::with(|h| h.held = false);
   assert!(host::poll(walk.as_mut()).is_ready());
   assert_eq!(run_state().walking.get(), Some(run_state().run()));
}

#[test]
fn start_itself_ends_the_auto_start_wait() {
   serve(video);
   host::with(|h| h.clock = 1_000_000);
   auto_start();
   sign_in(Some(11));
   start();
   pause_command("");
   elapse(10);
   assert_eq!(sent(), Vec::<String>::new());
   assert!(matches!(run_state().engine.get(), Engine::Paused(_)));
}

#[test]
fn a_pause_before_the_first_user_ends_the_auto_start_wait() {
   serve(video);
   host::with(|h| h.clock = 1_000_000);
   auto_start();
   pause_command("");
   sign_in(Some(11));
   elapse(10);
   assert_eq!((sent(), running()), (Vec::<String>::new(), false));
}

#[test]
fn status_preview_and_a_pressed_setting_send_nothing() {
   sign_in(Some(11));
   serve(|_| (200, "{}".to_owned()));
   status_text();
   preview();
   assert_eq!(sent(), Vec::<String>::new());
}

#[test]
fn preview_and_debug_end_another_users_run_at_once() {
   for act in [
      (|| preview()) as fn(),
      || { let _ = host::run(quest::snapshot()); },
   ] {
      badge_of_eleven();
      pause_queue();
      serve(|_| listed(&[]));
      sign_in(Some(22));
      act();
      assert!(!badge::present());
      stop();
   }
}

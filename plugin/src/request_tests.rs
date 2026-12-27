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
   let at = if completed { r#""x""# } else { "null" };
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
      return (200, r#"{"claimed_at":"x"}"#.to_owned());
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
      r#"33: WriteMethod::Post /quests/v/video-progress {"timestamp":7.000000}"#,
      // The scan is a read, so it waits out the cooldown too.
      r#"63: GET /quests/@me"#,
      r#"63: WriteMethod::Post /quests/v/video-progress {"timestamp":20.000000}"#,
      r#"93: WriteMethod::Post /quests/v/video-progress {"timestamp":20.000000}"#,
      r#"123: GET /quests/@me"#,
      r#"123: WriteMethod::Post /quests/v/video-progress {"timestamp":20.000000}"#,
      r#"153: GET /quests/@me"#,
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
fn achievement_falls_back_to_the_grant_chain() {
   set("achievementBypass", true);
   begin(|call| {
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
   });
   elapse(60);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"3: GET /users/@me/channels"#,
      r#"3: WriteMethod::Post /quests/w/heartbeat {"stream_key":"call:7:11","application_id":"123","terminal":false}"#,
      r#"3: GET /oauth2/tokens"#,
      r#"4: WriteMethod::Post /oauth2/authorize?response_type=code&client_id=123&scope=identify%20applications.commands%20applications.entitlements {"permissions":"0","authorize":true,"integration_type":1,"location_context":{"guild_id":"10000","channel_id":"10000","channel_type":10000}}"#,
      r#"5: WriteMethod::Post /applications/123/proxy-tickets {}"#,
      r#"5: Method::Post https://123.discordsays.com/.proxy/acf/authorize"#,
      r#"5: Method::Post https://123.discordsays.com/.proxy/acf/quest/progress"#,
      r#"5: GET /oauth2/tokens"#,
      r#"6: GET /quests/@me"#,
   ]);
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
   host::run(start_badge(20, badge::HOUR_MS));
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
   host::run(traffic::send_once(current_user().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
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
   host::run(traffic::send_once(current_user().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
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
            r#"{"enrolled_at":"x","completed_at":"x"}"#,
         )]);
      }
      (200, r#"{"claimed_at":"x"}"#.to_owned())
   });
   host::run(traffic::send_once(current_user().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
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
   host::run(traffic::send_once(current_user().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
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

/// An achievement quest whose heartbeat is refused, so the grant chain runs.
/// The answers cover every step of that chain.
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

#[test]
fn pausing_a_quest_during_authorize_ends_the_grant_chain() {
   set("achievementBypass", true);
   begin(|call| {
      if call.contains("/oauth2/authorize") {
         pause_quest("w");
      }
      refused_achievement(call)
   });
   elapse(20);
   assert_eq!(sent_to("/proxy-tickets"), Vec::<String>::new());
   assert_eq!(sent_to("discordsays"), Vec::<String>::new());
   // The grant may exist, so its cleanup still lists the grants.
   assert_eq!(sent_to("/oauth2/tokens").len(), 2);
   assert!(!run_state().queue(|items| items[0].done));
}

#[test]
fn pausing_a_quest_before_authorize_leaves_oauth_alone() {
   set("achievementBypass", true);
   begin(|call| {
      if call == "GET /oauth2/tokens" {
         pause_quest("w");
      }
      refused_achievement(call)
   });
   elapse(20);
   assert_eq!(sent_to("/oauth2/authorize"), Vec::<String>::new());
   assert_eq!(sent_to("/oauth2/tokens").len(), 1);
}

#[test]
fn an_account_switch_during_authorize_asks_for_no_ticket() {
   set("achievementBypass", true);
   begin(|call| {
      if call.contains("/oauth2/authorize") {
         host::with(|h| h.user = Some(22));
      }
      refused_achievement(call)
   });
   elapse(20);
   assert_eq!(sent_to("/proxy-tickets"), Vec::<String>::new());
}

#[test]
fn a_grant_delete_queued_across_an_account_switch_is_dropped() {
   set("achievementBypass", true);
   begin(|call| {
      // The second listing holds the pacing sleep that precedes the delete.
      if call == "GET /oauth2/tokens" && !sent_to("/oauth2/authorize").is_empty() {
         host::with(|h| h.sleep_held = true);
         return (200, r#"[{"id":"g","application":{"id":"123"}}]"#.to_owned());
      }
      refused_achievement(call)
   });
   elapse(2);
   host::with(|h| h.clock += 1_000);
   let mut pass = std::pin::pin!(turn());
   assert!(host::poll(pass.as_mut()).is_pending(), "the delete was not queued");
   host::with(|h| {
      h.user = Some(22);
      h.sleep_held = false;
   });
   assert!(host::poll(pass.as_mut()).is_ready());
   assert_eq!(sent_to("Delete"), Vec::<String>::new());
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
fn a_rate_limited_heartbeat_starts_no_grant_chain() {
   set("achievementBypass", true);
   begin(|call| {
      if call.contains("/heartbeat") {
         return (429, r#"{"retry_after":1}"#.to_owned());
      }
      refused_achievement(call)
   });
   elapse(90);
   assert_eq!(sent_to("/oauth2/"), Vec::<String>::new());
}

/// Two quests that are complete and unclaimed.
fn two_rewards() -> (u16, String) {
   listed(&["a", "b"].map(|id| quest(id, "WATCH_VIDEO", 20, true).replace(
      r#"{"enrolled_at":"x"}"#,
      r#"{"enrolled_at":"x","completed_at":"x"}"#,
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
      (200, r#"{"claimed_at":"x"}"#.to_owned())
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
      (200, r#"{"claimed_at":"x"}"#.to_owned())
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
               r#"{"enrolled_at":"x","completed_at":"x","claimed_at":"x"}"#,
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
   host::run(start_badge(20, badge::HOUR_MS));
   assert_eq!(sent_to("games.json"), Vec::<String>::new());
}

#[test]
fn badge_shortcut_and_both_action_aliases_use_the_same_sessions() {
   for (tag, hours, duration) in [
      (Hook::Badge, None, 3_600_000),
      (Hook::Command, Some(0.5), 1_800_000),
      (Hook::Badge, Some(24.0), 86_400_000),
   ] {
      host::with(|h| {
         h.user = Some(7);
         h.storage.clear();
         h.clock = 100_000_000;
         h.replies.extend([
            (200, r#"{"analytics_token":"test"}"#.into()),
            (200, r#"[{"id":"7","name":"Example","executables":[{"os":"win32","name":"game.exe"}]}]"#.into()),
            (204, String::new()),
         ]);
      });
      let mut args = vec![Argument { name: "games".into(), value: CommandValue::Integer(1) }];
      if tag == Hook::Command {
         args.push(Argument { name: "action".into(), value: CommandValue::Text("badge".into()) });
      }
      if let Some(hours) = hours {
         args.push(Argument { name: "hours".into(), value: CommandValue::Number(hours) });
      }
      assert!(matches!(host::run(dispatch_command(tag, args)), Outcome::Reply(text) if text.contains("started")));
      host::run(turn());
      let calls = sent();
      assert_eq!(calls.len(), 3);
      let body = calls[2].split_once(" /science ").unwrap().1;
      let body: serde_json::Value = serde_json::from_str(body).unwrap();
      assert_eq!(body["events"][2]["properties"]["duration_tracked_ms"], duration);
      assert_eq!(badge::snapshot().unwrap().state, badge::State::Completed);
      stop();
   }
}

#[test]
fn invalid_hours_start_no_requests() {
   for value in [0.0, -0.5, 24.01, f64::NAN] {
      let args = vec![
         Argument { name: "games".into(), value: CommandValue::Integer(10) },
         Argument { name: "hours".into(), value: CommandValue::Number(value) },
      ];
      assert!(matches!(host::run(dispatch_command(Hook::Badge, args)), Outcome::Reply(text) if text.contains("hours")));
   }
   assert!(sent().is_empty());
}

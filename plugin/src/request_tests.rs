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

/// A plugin load with Start on load turned on.
fn load() {
   set("autoStart", true);
   auto_start();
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
fn a_refused_achievement_heartbeat_names_the_setting_and_authorizes_nothing() {
   begin(refused_achievement);
   elapse(60);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"3: GET /users/@me/channels"#,
      r#"3: WriteMethod::Post /quests/w/heartbeat {"stream_key":"call:7:11","application_id":"123","terminal":false}"#,
      r#"4: GET /quests/@me"#,
   ]);
   let note = run_state().queue(|items| items[0].note.clone());
   assert!(note.starts_with("heartbeat HTTP 404 · turn on \"Achievement bypass\""), "{note}");
   assert_eq!(banners(), 1);
}

/// The chain as the server sees it, with only the secrets' placeholders in it.
#[test]
fn the_achievement_bypass_reports_once_and_waits_for_discord() {
   set("achievementBypass", true);
   begin(refused_achievement);
   elapse(60);
   assert_eq!(sent(), [
      r#"1: GET /quests/@me"#,
      r#"3: GET /users/@me/channels"#,
      r#"3: WriteMethod::Post /quests/w/heartbeat {"stream_key":"call:7:11","application_id":"123","terminal":false}"#,
      r#"4: WriteMethod::Post /oauth2/authorize?response_type=code&client_id=123&scope=identify%20applications.commands%20applications.entitlements {"permissions":"0","authorize":true,"integration_type":1,"location_context":{"guild_id":"10000","channel_id":"10000","channel_type":10000}}"#,
      r#"5: WriteMethod::Post /applications/123/proxy-tickets {}"#,
      r#"5: Method::Post https://123.discordsays.com/.proxy/acf/authorize"#,
      r#"5: Method::Post https://123.discordsays.com/.proxy/acf/quest/progress"#,
      r#"6: GET /quests/@me"#,
   ]);
   // The list still shows the quest as open, so it is neither done nor failed.
   run_state().queue(|items| assert!(items[0].unconfirmed && !items[0].completed, "{}", items[0].note));
   assert_eq!(banners(), 0);
   assert_eq!(toasts(), ["Authorized the app of w · remove it in Discord under Authorized Apps"]);
   let sent = host::with(|h| h.headers.clone());
   let value = |call: usize, name: &str| {
      sent[call].iter().find(|header| header.0 == name).map(|header| header.1.clone()).unwrap()
   };
   assert_eq!((value(0, "X-Auth-Token"), value(1, "X-Auth-Token")), (String::new(), "k".to_owned()));
   for name in ["X-Discord-Quest-ID", "Referer"] {
      assert_eq!(value(0, name), value(1, name), "{name}");
   }
}

/// How often each step of the chain was sent: authorize, ticket, activity.
fn chain() -> [usize; 3] {
   ["/oauth2/authorize", "/proxy-tickets", "discordsays"].map(|part| sent_to(part).len())
}

#[test]
fn a_refused_bypass_step_fails_the_quest_and_is_not_repeated() {
   type Case = (&'static str, u16, &'static str, [usize; 3], &'static str);
   const CASES: [Case; 4] = [
      ("/oauth2/authorize", 403, "{}", [1, 0, 0], "the authorization answered HTTP 403"),
      ("/proxy-tickets", 403, r#"{"code":50165}"#, [1, 1, 0], "age-gated or delisted"),
      ("/acf/authorize", 200, "{}", [1, 1, 1], "the activity returned no token"),
      ("/quest/progress", 500, "{}", [1, 1, 2], "the activity answered HTTP 500"),
   ];
   thread_local! { static CASE: std::cell::Cell<Case> = const { std::cell::Cell::new(CASES[0]) }; }
   for case in CASES {
      CASE.set(case);
      host::with(|h| h.requests.clear());
      set("achievementBypass", true);
      begin(|call| {
         let (at, status, body, ..) = CASE.get();
         if call.contains(at) { (status, body.to_owned()) } else { refused_achievement(call) }
      });
      elapse(60);
      let (.., steps, reason) = case;
      assert_eq!(chain(), steps, "{reason}");
      run_state().queue(|items| {
         assert!(items[0].done && !items[0].completed && !items[0].unconfirmed);
         assert!(items[0].note.contains(reason), "{}", items[0].note);
      });
      stop();
   }
}

#[test]
fn a_lost_report_waits_for_discord_and_is_not_repeated() {
   set("achievementBypass", true);
   begin(|call| if call.contains("/quest/progress") { (0, String::new()) } else { refused_achievement(call) });
   elapse(60);
   assert_eq!(chain(), [1, 1, 2]);
   run_state().queue(|items| assert!(items[0].unconfirmed, "{}", items[0].note));
}

/// Runs the chain and changes something while the authorization is out.
fn after_authorizing(change: fn(&str)) {
   thread_local! { static CHANGE: std::cell::Cell<fn(&str)> = const { std::cell::Cell::new(|_| {}) }; }
   CHANGE.set(change);
   set("achievementBypass", true);
   begin(|call| {
      if call.contains("/oauth2/authorize") { CHANGE.get()(call); }
      refused_achievement(call)
   });
   elapse(20);
   assert_eq!(chain(), [1, 0, 0]);
}

#[test]
fn a_change_during_the_authorization_ends_the_bypass() {
   let changes: [fn(&str); 5] = [
      |_| pause_quest("w"),
      |_| stop(),
      |_| set("achievementBypass", false),
      |_| set("viewOnly", true),
      |_| traffic::suspend(11, u64::MAX - 1),
   ];
   for change in changes {
      host::with(|h| h.requests.clear());
      run_state().set_paused(Vec::new());
      set("viewOnly", false);
      after_authorizing(change);
      stop();
   }
}

#[test]
fn an_account_switch_during_the_authorization_ends_the_bypass() {
   after_authorizing(|_| host::with(|h| h.user = Some(22)));
}

#[test]
fn a_rate_limited_or_signed_out_bypass_ends_there() {
   for status in [429, 401] {
      thread_local! { static STATUS: std::cell::Cell<u16> = const { std::cell::Cell::new(0) }; }
      STATUS.set(status);
      host::with(|h| h.requests.clear());
      set("achievementBypass", true);
      begin(|call| {
         if call.contains("/oauth2/authorize") { return (STATUS.get(), r#"{"retry_after":1}"#.to_owned()); }
         refused_achievement(call)
      });
      elapse(60);
      assert_eq!(chain(), [1, 0, 0], "{status}");
      stop();
   }
}

#[test]
fn a_bypass_cancelled_before_it_was_sent_can_run_after_a_resume() {
   set("achievementBypass", true);
   begin(|call| {
      if call.contains("/heartbeat") && sent_to("/heartbeat").len() == 1 { pause_quest("w"); }
      refused_achievement(call)
   });
   elapse(20);
   assert_eq!(chain(), [0, 0, 0]);
   run_state().set_paused(Vec::new());
   elapse(60);
   assert_eq!(chain(), [1, 1, 2]);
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
      if call == SCAN {
         return listed(&[]);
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
      r#"0: GET /quests/@me"#,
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
   begin(|call| {
      if call.contains("/heartbeat") {
         return (429, r#"{"retry_after":1}"#.to_owned());
      }
      refused_achievement(call)
   });
   elapse(8);
   let quest = || run_state().queue(|items| (items[0].done, items[0].note.clone()));
   let (done, note) = quest();
   assert!(!done && !note.contains("turn on"), "{done} {note}");
   assert!(!sent_to("/heartbeat").is_empty(), "no request met the limit");
   elapse(82);
   // A rate limit is not counted as a failure, so the quest stays open.
   assert!(!quest().0 && !quest().1.contains("turn on"), "{}", quest().1);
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
      if call == SCAN {
         return listed(&[]);
      }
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

/// An achievement quest whose channel lookup answers
/// `lookup`. The plugin touches no authorization and no activity proxy.
fn a_failed_lookup_authorizes_nothing(lookup: fn(&str) -> (u16, String)) {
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
   assert!(done && !completed && note.contains("turn on"), "{done} {completed} {note}");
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
   begin(|call| lookup_answers(call, 429, r#"{"retry_after":5}"#));
   let quest = || run_state().queue(|items| (items[0].done, items[0].note.clone()));
   elapse(8);
   let (done, note) = quest();
   assert!(!done && !note.contains("turn on"), "{done} {note}");
   assert!(!sent_to("/users/@me/channels").is_empty(), "no request met the limit");
   elapse(112);
   assert!(!quest().1.contains("turn on"), "{}", quest().1);
   assert_eq!(sent_to("/oauth2/"), Vec::<String>::new());
   assert_eq!(sent_to("discordsays"), Vec::<String>::new());
   assert_eq!(sent_to("/heartbeat"), Vec::<String>::new());
}

#[test]
fn a_failing_lookup_authorizes_nothing() {
   a_failed_lookup_authorizes_nothing(|call| lookup_answers(call, 500, "{}"));
   declined_without_a_heartbeat();
   let note = run_state().queue(|items| items[0].note.clone());
   assert!(note.contains("channel lookup failed"), "{note}");
}

#[test]
fn a_lost_lookup_authorizes_nothing() {
   a_failed_lookup_authorizes_nothing(|call| lookup_answers(call, 0, ""));
   declined_without_a_heartbeat();
   let note = run_state().queue(|items| items[0].note.clone());
   assert!(note.contains("channel lookup failed"), "{note}");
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
   assert_eq!(toasts(), Vec::<String>::new());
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
   elapse(40);
   let reads = sent();
   assert!(!reads.is_empty() && reads.iter().all(|line| line.ends_with(SCAN)), "{reads:?}");
   serve(claim_and_video);
   elapse(90);
   assert!(sent().iter().any(|line| !line.ends_with(SCAN)));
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
      if call == SCAN { return listed(&[]); }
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
         h.settings.retain(|key, _| key == "viewOnly");
         h.user = Some(11);
         h.clock += 1_000_000;
         h.server = Some(server);
      });
      if case == "badge" {
         host::run(start_badge(1, badge::HOUR_MS));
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
      if call == SCAN {
         return listed(&[]);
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
      host::run(start_badge(1, badge::HOUR_MS));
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

/// The toasts since the last call, without the warning that every start shows.
fn toasts() -> Vec<String> {
   let mut shown = host::with(|h| std::mem::take(&mut h.toasts));
   shown.retain(|text| text != commands::WARNING);
   shown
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
   load();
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
   load();
   stop();
   sign_in(Some(11));
   elapse(10);
   assert_eq!((sent(), running()), (Vec::<String>::new(), false));

   sign_in(None);
   load();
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
         (200, r#"{"quests":[]}"#.to_owned()),
         (200, r#"{"analytics_token":"MARKTOKEN"}"#.to_owned()),
         (200, r#"[{"id":"1","name":"MARKGAME","executables":[{"os":"win32","name":"MARKEXE.exe"}]}]"#.to_owned()),
      ]);
   });
   host::run(start_badge(1, badge::HOUR_MS));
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
         (200, r#"{"quests":[]}"#.to_owned()),
         (200, r#"{"analytics_token":"t"}"#.to_owned()),
         (200, r#"[{"id":"1","name":"g","executables":[{"os":"win32","name":"g.exe"}]}]"#.to_owned()),
      ]);
   });
   host::run(start_badge(1, badge::HOUR_MS));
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
   load();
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
   load();
   pause_command("");
   sign_in(Some(11));
   elapse(10);
   assert_eq!((sent(), running()), (Vec::<String>::new(), false));
}

#[test]
fn status_preview_and_a_pressed_setting_send_nothing() {
   sign_in(Some(11));
   serve(|_| (200, "{}".to_owned()));
   run_state().set_queue(vec![crate::fixtures::item("v", quest::Kind::Video)]);
   status_text();
   preview();
   on_setting_pressed("preview");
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

/// One enrolled video quest that has a readable completion.
fn completed(id: &str) -> String {
   quest(id, "WATCH_VIDEO", 20, true)
      .replace(r#""enrolled_at":"x""#, r#""enrolled_at":"x","completed_at":"2026-01-01T00:00:00Z""#)
}

/// Accepts the next list and no other request.
fn rescan(list: (u16, String)) {
   host::with(|h| {
      h.replies.push_back(list);
      h.clock += 60_000;
   });
   run_state().last_scan.set(0);
}

fn row<R>(id: &str, read: impl FnOnce(Option<&Active>) -> R) -> R {
   run_state().queue(|items| read(items.iter().find(|item| item.id == id)))
}

fn writes(id: &str) -> usize {
   sent_to(&format!("/quests/{id}/")).len()
}

/// Every video post is answered without any credit.
fn uncredited(call: &str) -> (u16, String) {
   if call == SCAN {
      return listed(&[quest("v", "WATCH_VIDEO", 600, true)]);
   }
   (200, "{}".to_owned())
}

/// A broken entry neither hides the valid ones nor counts as a removed quest.
#[test]
fn an_unreadable_entry_removes_no_row() {
   for broken in [
      quest("b", "WATCH_VIDEO", 600, true).replace(r#""enrolled_at":"x""#, r#""enrolled_at":"x","completed_at":"soon""#),
      r#"{"id":null}"#.to_owned(),
   ] {
      stop();
      begin(|call| {
         if call == SCAN {
            return listed(&[quest("b", "WATCH_VIDEO", 600, true), quest("w", "WATCH_VIDEO", 600, true)]);
         }
         (200, "{}".to_owned())
      });
      elapse(5);
      sent();
      rescan(listed(&[broken.clone(), quest("w", "WATCH_VIDEO", 600, true)]));
      elapse(20);
      assert!(row("b", |item| item.is_some()), "{broken}");
      assert_eq!(writes("b"), 0, "{broken}");
      assert!(writes("w") > 0, "{broken}");
   }
}

/// A queued claim leaves only for a quest the latest list still holds.
#[test]
fn a_completed_quest_missing_from_the_list_is_not_claimed() {
   // `k` keeps the run open between the two scans.
   let open = || quest("k", "WATCH_VIDEO", 600, true);
   for (second, claims) in [(vec![completed("b"), open()], 1), (vec![completed("a"), completed("b"), open()], 2)] {
      stop();
      sent();
      begin(|_| (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned()));
      host::with(|h| h.replies.push_back(listed(&[completed("a"), completed("b"), open()])));
      elapse(1);
      sent();
      rescan(listed(&second));
      set("tryToClaimReward", true);
      elapse(10);
      assert_eq!(sent_to("/claim-reward").len(), claims);
      assert!(row("a", |item| item.is_some()), "the finished row stays on screen");
      set("tryToClaimReward", false);
   }
}

/// A filter, an enrollment or a task that changed ends the row's eligibility.
#[test]
fn a_changed_listing_ends_the_writes() {
   let paying = |id: &str| quest(id, "WATCH_VIDEO", 600, true)
      .replace(r#""config":{"#, r#""config":{"rewards_config":{"rewards":[{"orb_quantity":5}]},"#);
   for (second, change) in [
      (quest("v", "WATCH_VIDEO", 600, true), "orb filter"),
      (paying("v").replace(r#"{"enrolled_at":"x"}"#, "null"), "enrollment"),
      (quest("v", "WATCH_VIDEO", 0, true), "task"),
      (paying("v"), "none"),
   ] {
      stop();
      set("orbQuestsOnly", false);
      host::with(|h| h.replies.push_back(listed(&[paying("v")])));
      begin(|_| (200, "{}".to_owned()));
      elapse(5);
      sent();
      if change == "orb filter" { set("orbQuestsOnly", true); }
      rescan(listed(&[second]));
      elapse(12);
      assert_eq!(writes("v") > 0, change == "none", "{change}");
   }
}

#[test]
fn a_paused_row_follows_the_scan_and_resumes_on_the_new_state() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("v", "WATCH_VIDEO", 600, true)]);
      }
      (200, "{}".to_owned())
   });
   elapse(5);
   pause_command("v");
   rescan(listed(&[quest("v", "WATCH_VIDEO", 600, true)
      .replace(r#""enrolled_at":"x""#, r#""enrolled_at":"x","progress":{"WATCH_VIDEO":{"value":300}}"#)]));
   elapse(2);
   assert_eq!(row("v", |item| item.map(|item| item.progress)), Some(300));
   let before = video_posts().len();
   resume_command("v");
   elapse(20);
   let next = video_posts().get(before).expect("a post after the resume").1;
   assert!((300.0..320.0).contains(&next), "{next}");
}

/// A different task under the same id starts the row anew.
#[test]
fn a_replaced_task_keeps_nothing_of_the_old_row() {
   for replacement in [
      quest("v", "WATCH_VIDEO", 900, true),
      quest("v", "WATCH_VIDEO", 600, true).replace(r#""id":"123""#, r#""id":"456""#),
      quest("v", "PLAY_ON_DESKTOP", 600, true),
      quest("v", "PLAY_ON_XBOX", 600, true),
   ] {
      stop();
      begin(uncredited);
      elapse(2);
      run_state().queue_mut(|items| {
         items[0].progress = 300;
         items[0].failures = 3;
         items[0].done = true;
         items[0].completed = true;
      });
      rescan(listed(&[replacement.clone()]));
      elapse(1);
      row("v", |item| {
         let item = item.expect("the row");
         assert_eq!((item.progress, item.failures, item.done, item.completed), (0, 0, false, false), "{replacement}");
      });
      // Back again, it is workable.
      rescan(listed(&[quest("v", "WATCH_VIDEO", 600, true)]));
      sent();
      elapse(12);
      assert!(writes("v") > 0, "{replacement}");
   }
}

#[test]
fn duplicate_ids_are_withheld_with_a_reason() {
   begin(|call| {
      if call == SCAN {
         return listed(&[
            quest("v", "WATCH_VIDEO", 600, true),
            quest("v", "WATCH_VIDEO", 20, true),
            quest("w", "WATCH_VIDEO", 600, true),
         ]);
      }
      (200, "{}".to_owned())
   });
   elapse(12);
   assert_eq!(writes("v"), 0);
   assert!(writes("w") > 0);
   assert!(status_text().contains("listed more than once"), "{}", status_text());
}

/// Answers the list, and every post with no credit in one of three ways.
fn no_credit<const KIND: u8>(call: &str) -> (u16, String) {
   if call == SCAN {
      return uncredited(SCAN);
   }
   (200, ["{}", "not json", r#"{"progress":{"WATCH_VIDEO":{"value":0}}}"#][usize::from(KIND)].to_owned())
}

#[test]
fn a_video_without_credit_ends_after_the_failure_limit() {
   for server in [no_credit::<0> as fn(&str) -> (u16, String), no_credit::<1>, no_credit::<2>] {
      stop();
      sent();
      begin(server);
      elapse(90);
      let posts = sent_to("/video-progress");
      assert_eq!(posts.len(), MAX_FAILURES as usize, "{posts:?}");
      row("v", |item| {
         let item = item.expect("the row");
         assert!(item.done && !item.completed, "{posts:?}");
         assert_eq!(item.progress, 0, "{posts:?}");
      });
      assert!(status_text().contains("FAILED"), "{}", status_text());
   }
}

/// Slow credit is still credit.
#[test]
fn a_video_credited_slowly_never_trips_the_limit() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("v", "WATCH_VIDEO", 600, true)]);
      }
      let posts = host::with(|h| h.requests.iter().filter(|r| r.1.contains("video-progress")).count());
      progress("WATCH_VIDEO", posts as i64, false)
   });
   elapse(100);
   assert!(row("v", |item| item.is_some_and(|item| !item.done && item.failures <= 1)));
   // Healthy work reads the list every 30 seconds and nothing more.
   assert_eq!(sent_to("GET ").len(), 4);
}

#[test]
fn a_failed_claim_stays_visible_until_a_claim_is_confirmed() {
   set("tryToClaimReward", true);
   for (status, body) in [
      (200, r#"{"captcha_key":["x"]}"#),
      (403, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#),
      (429, ""),
      (500, "{}"),
      (0, ""),
      (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#),
   ] {
      stop();
      sent();
      host::with(|h| h.replies.extend([listed(&[completed("c"), quest("k", "WATCH_VIDEO", 600, true)]), (status, body.to_owned())]));
      // A filter on `k` keeps the run open without writing for it.
      pause_quest("k");
      begin(|_| listed(&[completed("c"), quest("k", "WATCH_VIDEO", 600, true)]));
      let sends = if status == 429 { 2 } else { 1 };
      if status == 429 { serve(|call| if call == SCAN { listed(&[completed("c"), quest("k", "WATCH_VIDEO", 600, true)]) } else { (500, "{}".to_owned()) }); }
      elapse(70);
      rescan(listed(&[completed("c"), quest("k", "WATCH_VIDEO", 600, true)]));
      elapse(3);
      assert_eq!(sent_to("/claim-reward").len(), sends, "{status} {body}");
      let ok = status == 200 && body.contains("claimed_at");
      row("c", |item| assert!(item.is_some_and(|item| item.completed && item.claimed == ok), "{status} {body}"));
      let status_now = status_text();
      let told = |text: &str| text.contains("claim") || text.contains("no answer");
      assert_eq!(told(&status_now), !ok, "{status} {body}: {status_now}");
      rescan(listed(&[completed("c").replace(
         r#""enrolled_at":"x""#, r#""enrolled_at":"x","claimed_at":"2026-01-01T00:00:00Z""#), quest("k", "WATCH_VIDEO", 600, true)]));
      elapse(3);
      let cleared = status_text();
      assert!(!told(&cleared), "{status} {body}: {cleared}");
   }
}

/// The panel and status after a refused reward and then a list that cannot be
/// read: the completion still counts, the reason stays, nothing is sent again.
#[test]
fn a_captcha_claim_and_a_malformed_list_keep_the_completion_and_the_reason() {
   set("tryToClaimReward", true);
   pause_quest("k");
   host::with(|h| h.replies.extend([
      listed(&[completed("c"), quest("k", "WATCH_VIDEO", 600, true)]),
      (200, r#"{"captcha_key":["x"]}"#.to_owned()),
   ]));
   begin(|_| listed(&[completed("c"), quest("k", "WATCH_VIDEO", 600, true)]));
   elapse(70);
   rescan((200, "not json".to_owned()));
   elapse(3);
   assert_eq!(sent_to("/claim-reward").len(), 1);
   assert!(row("c", |item| item.is_some_and(|item| item.completed && !item.claimed)));
   assert!(status_text().contains("claim needs a captcha"), "{}", status_text());
}

#[test]
fn a_fresh_run_after_finished_inherits_only_the_pause_filters() {
   begin(|_| listed(&[]));
   pause_quest("p");
   run_state().skip("s".to_owned());
   run_state().set_stream_key(Some(Ok("call:1:7".to_owned())));
   run_state().set_queue(vec![crate::fixtures::item("old", quest::Kind::Video)]);
   run_state().engine.set(Engine::Finished);
   start();
   assert!(run_state().queue(Vec::is_empty));
   assert!(!skipped("s"));
   assert!(run_state().stream_key().is_none());
   assert!(paused("p", "p"));
}

#[test]
fn a_completion_answered_across_a_pause_and_resume_counts_once() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("v", "WATCH_VIDEO", 20, true)]);
      }
      progress("WATCH_VIDEO", 20, true)
   });
   elapse(2);
   sent();
   held_pass(|| {
      pause_command("v");
      resume_command("v");
   });
   elapse(40);
   assert_eq!(sent().iter().filter(|call| call.contains("/video-progress")).count(), 1);
   assert_eq!(toasts().iter().filter(|text| text.starts_with("Completed")).count(), 1);
}

/// Today's policy: a queue with nothing to do now keeps watching the list.
#[test]
fn a_queue_with_nothing_to_do_stays_open() {
   type Case = (fn(&str) -> (u16, String), fn(), &'static str);
   let cases: [Case; 5] = [
      (|_| listed(&[]), || {}, "Queue not confirmed yet"),
      (|_| listed(&[quest("x", "PLAY_ON_XBOX", 60, true)]), || {}, "Queue not confirmed yet"),
      (|_| listed(&[quest("v", "WATCH_VIDEO", 60, true)]), || { set("orbQuestsOnly", true); }, "Queue not confirmed yet"),
      (|_| listed(&[quest("v", "WATCH_VIDEO", 60, false)]), || {
         set("autoEnroll", true);
         crate::cooldown::record(11, 2_000_000).unwrap();
      }, "signup"),
      (|_| listed(&[quest("v", "WATCH_VIDEO", 60, true)]), || { pause_quest("v"); }, "Waiting for a paused quest"),
   ];
   for (server, prepare, told) in cases {
      stop();
      sent();
      host::with(|h| h.settings.retain(|key, _| key == "viewOnly"));
      prepare();
      // No first-scan replies: every read asks the server.
      host::with(|h| {
         h.user = Some(11);
         h.clock = 1_000_000;
         h.server = Some(server);
      });
      start();
      elapse(40);
      assert!(running(), "{told}: {}", status_text());
      assert!(sent().iter().all(|call| call.ends_with(SCAN)), "{told}");
   }
}

/// A limit on every route with no reachable end stays. A later Start is refused
/// and says why, and nothing claims to run.
#[test]
fn a_start_after_an_endless_limit_names_the_limit() {
   begin(|_| (429, r#"{"retry_after":1e30,"global":true}"#.to_owned()));
   elapse(2);
   sent();
   let shown = banners();
   for _ in 0..2 {
      start();
      elapse(40);
      assert!(!running());
      assert!(run_state().engine.get() == Engine::Stopped);
      assert!(status_text().contains("no reachable end"), "{}", status_text());
   }
   assert_eq!(banners(), shown + 2);
   assert_eq!(resume_command(""), "Nothing is paused");
   preview();
   let card = crate::panel_view(&[]);
   assert!(card.title.contains("blocked"), "{}", card.title);
   assert!(card.subtitle.contains("no reachable end"), "{}", card.subtitle);
   assert_eq!(sent(), Vec::<String>::new());
   assert!(traffic::ready().unwrap_err().to_string().contains("no reachable end"));
}

#[test]
fn a_badge_answer_after_stop_updates_only_the_senders_history() {
   sign_in(Some(11));
   host::with(|h| h.replies.extend([
      (200, r#"{"quests":[]}"#.to_owned()),
      (200, r#"{"analytics_token":"first"}"#.to_owned()),
      (200, r#"[{"id":"1","name":"G","executables":[{"os":"win32","name":"g.exe"}]},{"id":"2","name":"H","executables":[{"os":"win32","name":"h.exe"}]}]"#.to_owned()),
   ]));
   host::run(badge::start(1, badge::HOUR_MS)).unwrap();
   for status in [204, 500] {
      let before = crate::progress::load(11);
      host::with(|h| {
         h.held = true;
         h.replies.push_back((status, String::new()));
      });
      let mut post = std::pin::pin!(badge::tick());
      assert!(host::poll(post.as_mut()).is_pending());
      stop();
      host::with(|h| {
         h.held = false;
         h.replies.extend([
            (200, r#"{"quests":[]}"#.to_owned()),
            (200, r#"{"analytics_token":"next"}"#.to_owned()),
            (200, r#"[{"id":"3","name":"I","executables":[{"os":"win32","name":"i.exe"}]}]"#.to_owned()),
         ]);
      });
      // The old answer is still queued first, so take it before the new run reads.
      assert!(host::poll(post.as_mut()).is_ready());
      assert_eq!(crate::progress::load(11).len(), before.len() + usize::from(status == 204), "{status}");
      assert!(crate::progress::load(22).is_empty());
      host::run(badge::start(1, badge::HOUR_MS)).unwrap();
      let run = badge::snapshot().unwrap();
      assert_eq!((run.number, run.failed, run.state), (0, 0, badge::State::Running), "{status}");
      assert!(run.error.is_none() && run.advice.is_none(), "{status}");
   }
}

/// The limit holds for every run, so an old run's answer that carries it ends
/// the new one too.
#[test]
fn an_endless_limit_from_an_old_run_halts_the_new_one() {
   begin(video);
   let lease = traffic::Lease::current().unwrap();
   host::with(|h| {
      h.held = true;
      h.replies = [(429, r#"{"retry_after":1e30,"global":true}"#.to_owned())].into();
   });
   let mut read = std::pin::pin!(traffic::get(lease, "/quests/@me".to_owned(), || true));
   assert!(host::poll(read.as_mut()).is_pending());
   stop();
   start();
   host::with(|h| h.held = false);
   assert!(host::poll(read.as_mut()).is_ready());
   assert!(!running());
   assert!(status_text().contains("no reachable end"), "{}", status_text());
}

/// Seconds since the start of the test.
fn since_start() -> i64 {
   (host::with(|h| h.clock) as i64 - 1_000_000) / 1_000
}

/// `(second sent, timestamp)` of every video post.
fn video_posts() -> Vec<(i64, f64)> {
   host::with(|h| h.requests.iter()
      .filter(|r| r.1.contains("/video-progress"))
      .map(|r| {
         let at: f64 = r.1.split(':').next_back().unwrap().trim_end_matches('}').parse().unwrap();
         ((r.0 as i64 - 1_000_000) / 1_000, at)
      })
      .collect())
}

/// Timestamps never go back and never run ahead of real time.
fn assert_real_time(posts: &[(i64, f64)]) {
   assert!(posts.len() > 2, "{posts:?}");
   assert!(posts.windows(2).all(|pair| {
      let step = pair[1].1 - pair[0].1;
      step >= 0.0 && step <= (pair[1].0 - pair[0].0) as f64 + 0.001
   }), "{posts:?}");
}

/// Scans with `list` now, before any write can take the reply.
fn scanned(list: (u16, String)) {
   host::with(|h| h.replies.push_front(list));
   run_state().begin_tick();
   assert!(host::run(crate::scan::refresh(traffic::Lease::current().unwrap())).is_ok());
}

/// A video whose posts are answered `{}` and whose list shows `credit`.
fn listed_credit(credit: i64, completed: bool) -> (u16, String) {
   let at = if completed { r#","completed_at":"2026-01-01T00:00:00Z""# } else { "" };
   listed(&[quest("v", "WATCH_VIDEO", 600, true).replace(
      r#""enrolled_at":"x""#,
      &format!(r#""enrolled_at":"x"{at},"progress":{{"WATCH_VIDEO":{{"value":{credit}}}}}"#),
   )])
}

#[test]
fn credit_seen_only_by_scans_keeps_a_video_going_until_a_scan_completes_it() {
   begin(|call| {
      if call == SCAN {
         return listed_credit(since_start() / 10, since_start() >= 150);
      }
      (200, "{}".to_owned())
   });
   elapse(200);
   row("v", |item| {
      let item = item.expect("the row");
      assert!(item.completed, "done {} failures {} {}", item.done, item.failures, item.note);
   });
   assert!(video_posts().len() > MAX_FAILURES as usize);
}

#[test]
fn a_claim_answer_during_a_queue_pause_keeps_its_result() {
   for (answer, told) in [
      ((200, r#"{"captcha_key":["x"]}"#), "claim needs a captcha"),
      ((403, "{}"), "refused the claim"),
      ((500, "{}"), "claim not confirmed"),
      ((0, ""), "got no answer"),
      ((200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#), ""),
   ] {
      stop();
      sent();
      set("tryToClaimReward", false);
      pause_quest("k");
      begin(|_| listed(&[completed("c"), quest("k", "WATCH_VIDEO", 600, true)]));
      elapse(1);
      set("tryToClaimReward", true);
      held_pass(|| {
         pause_queue();
         host::with(|h| h.replies.push_back((answer.0, answer.1.to_owned())));
      });
      let status = status_text();
      let claimed = row("c", |item| item.is_some_and(|item| item.claimed));
      assert_eq!(claimed, told.is_empty(), "{answer:?}: {status}");
      if !told.is_empty() {
         assert!(status.contains(told), "{answer:?}: {status}");
      }
      start();
      elapse(40);
      assert_eq!(sent_to("/claim-reward").len(), 1, "{answer:?}");
   }
}

/// The list with `v` unreadable, next to `k`.
fn broken_v() -> (u16, String) {
   listed(&[
      quest("v", "WATCH_VIDEO", 600, true).replace(r#""enrolled_at":"x""#, r#""enrolled_at":"x","completed_at":"soon""#),
   ])
}

#[test]
fn a_row_withheld_by_five_scans_fails_and_lets_the_run_finish() {
   begin(|_| listed(&[quest("v", "WATCH_VIDEO", 600, true)]));
   elapse(2);
   serve(|_| broken_v());
   elapse(200);
   row("v", |item| {
      let item = item.expect("the row");
      assert!(item.done && !item.completed, "failures {}", item.failures);
      assert_eq!(item.note, "its entry in the quest list cannot be read");
   });
   assert!(run_state().engine.get() == Engine::Finished, "{}", status_text());
}

#[test]
fn a_clean_list_resets_the_withheld_count() {
   begin(|_| (200, "{}".to_owned()));
   host::with(|h| h.replies.push_front(listed(&[quest("v", "WATCH_VIDEO", 600, true)])));
   elapse(1);
   for _ in 0..2 {
      for _ in 0..MAX_FAILURES - 1 {
         scanned(broken_v());
      }
      assert!(row("v", |item| item.is_some_and(|item| !item.done)), "{}", status_text());
      scanned(listed(&[quest("v", "WATCH_VIDEO", 600, true)]));
      assert_eq!(row("v", |item| item.map(|item| item.failures)), Some(0));
   }
}

#[test]
fn a_duplicate_id_makes_a_row_only_for_work_the_run_would_do() {
   fn twice(enrolled: bool) -> (u16, String) {
      listed(&[quest("v", "WATCH_VIDEO", 600, enrolled), quest("v", "WATCH_VIDEO", 20, enrolled)])
   }
   for (case, enrolled, rows) in [("not enrolled", false, 0), ("paused", true, 0), ("orb filter", true, 0), ("enrolled", true, 1)] {
      stop();
      set("orbQuestsOnly", case == "orb filter");
      if case == "paused" { pause_quest("v"); }
      host::with(|h| h.replies.push_back(twice(enrolled)));
      begin(|_| (200, "{}".to_owned()));
      elapse(2);
      assert_eq!(run_state().queue(Vec::len), rows, "{case}");
   }
}

#[test]
fn a_withheld_completed_row_with_an_open_claim_shows_its_reason() {
   let open = || quest("k", "WATCH_VIDEO", 600, true);
   host::with(|h| h.replies.push_back(listed(&[completed("c"), open()])));
   begin(|_| (200, "{}".to_owned()));
   elapse(2);
   rescan(listed(&[open()]));
   elapse(1);
   let status = status_text();
   assert!(status.contains("WITHHELD") && status.contains("no longer in the quest list"), "{status}");
}

#[test]
fn an_expired_copy_still_makes_an_id_a_duplicate() {
   begin(|call| {
      if call == SCAN {
         return listed(&[
            quest("v", "WATCH_VIDEO", 600, true),
            quest("v", "WATCH_VIDEO", 600, true).replace(r#""config":{"#, r#""config":{"expires_at":"1970-01-01T00:00:01Z","#),
         ]);
      }
      (200, "{}".to_owned())
   });
   elapse(12);
   assert_eq!(writes("v"), 0);
   assert!(status_text().contains("listed more than once"), "{}", status_text());
}

#[test]
fn one_readable_and_one_unreadable_copy_of_an_id_are_a_duplicate() {
   begin(|call| {
      if call == SCAN {
         return listed(&[
            quest("v", "WATCH_VIDEO", 600, true),
            quest("v", "WATCH_VIDEO", 600, true).replace(r#""enrolled_at":"x""#, r#""enrolled_at":"x","completed_at":"soon""#),
         ]);
      }
      (200, "{}".to_owned())
   });
   elapse(12);
   assert_eq!(writes("v"), 0);
   assert!(status_text().contains("listed more than once"), "{}", status_text());
}

#[test]
fn an_unreadable_task_config_or_target_is_unreadable_and_an_unknown_task_unsupported() {
   let good = || quest("b", "WATCH_VIDEO", 600, true);
   for broken in [
      good().replace(r#""target":600"#, r#""target":"soon""#),
      good().replace(r#""target":600"#, r#""goal":600"#),
      good().replace(r#"{"tasks":{"WATCH_VIDEO":{"target":600}}}"#, r#""x""#),
      good().replace(r#""tasks":{"WATCH_VIDEO":{"target":600}}"#, r#""tasks":7"#),
   ] {
      stop();
      begin(|call| {
         if call == SCAN {
            return listed(&[quest("b", "WATCH_VIDEO", 600, true), quest("w", "WATCH_VIDEO", 600, true)]);
         }
         (200, "{}".to_owned())
      });
      elapse(2);
      sent();
      scanned(listed(&[broken.clone(), quest("w", "WATCH_VIDEO", 600, true)]));
      row("b", |item| assert_eq!(
         item.and_then(|item| item.withheld), Some("its entry in the quest list cannot be read"), "{broken}"));
      sent();
      elapse(5);
      assert_eq!(writes("b"), 0, "{broken}");
   }
   stop();
   sent();
   begin(|_| listed(&[quest("u", "PLAY_ON_SOMETHING_NEW", 5, true)]));
   elapse(2);
   assert!(status_text().contains("UNSUPPORTED"), "{}", status_text());
}

#[test]
fn an_unconfirmed_row_learns_its_completion_before_any_filter() {
   let done_unenrolled = || listed(&[completed("v").replace(r#""enrolled_at":"x","#, "")]);
   let done_taskless = || listed(&[completed("v").replace("WATCH_VIDEO\":{\"target\":20}", "BLOCKED\":{\"target\":0}")]);
   for (case, list) in [
      ("orb filter", listed(&[completed("v")])),
      ("enrollment", done_unenrolled()),
      ("no task", done_taskless()),
   ] {
      stop();
      set("orbQuestsOnly", false);
      host::with(|h| h.toasts.clear());
      begin(failed_final_post);
      elapse_until_settled();
      if case == "orb filter" { set("orbQuestsOnly", true); }
      rescan(list);
      elapse(1);
      row("v", |item| assert!(item.is_some_and(|item| item.completed && !item.unconfirmed && item.withheld.is_none()), "{case}"));
      assert_eq!(toasts().iter().filter(|text| text.starts_with("Completed")).count(), 1, "{case}");
   }
}

#[test]
fn a_changed_task_keeps_the_claim_result_and_never_claims_again() {
   for still_completed in [true, false] {
      stop();
      sent();
      set("tryToClaimReward", true);
      pause_quest("k");
      let k = || quest("k", "WATCH_VIDEO", 600, true);
      host::with(|h| h.replies.extend([listed(&[completed("c"), k()]), (200, r#"{"captcha_key":["x"]}"#.to_owned())]));
      begin(|_| (200, "{}".to_owned()));
      elapse(2);
      let changed = if still_completed { completed("c") } else { quest("c", "WATCH_VIDEO", 20, true) };
      rescan(listed(&[changed.replace(r#""target":20"#, r#""target":30"#), k()]));
      elapse(2);
      row("c", |item| assert!(item.is_some_and(|item| item.claim_attempted && item.note.contains("captcha")), "{still_completed}"));
      // Completed again, it still says why no claim is sent.
      rescan(listed(&[completed("c").replace(r#""target":20"#, r#""target":30"#), k()]));
      elapse(5);
      assert_eq!(sent_to("/claim-reward").len(), 1, "{still_completed}");
      let status = status_text();
      let told = if still_completed { "captcha" } else { "already sent" };
      assert!(status.contains(told), "{still_completed}: {status}");
   }
}

#[test]
fn a_changed_task_keeps_no_slot_state() {
   host::with(|h| h.replies.push_back(listed(&[quest("v", "WATCH_VIDEO", 600, true)])));
   begin(|_| listed(&[quest("v", "WATCH_VIDEO", 900, true)]));
   elapse(1);
   run_state().queue_mut(|items| {
      items[0].started = true;
      items[0].opened = true;
      items[0].video_suspended_at = Some(1_000_000);
   });
   run_state().begin_tick();
   assert!(host::run(crate::scan::refresh(traffic::Lease::current().unwrap())).is_ok());
   row("v", |item| {
      let item = item.expect("the row");
      assert_eq!((item.target, item.started, item.opened, item.video_suspended_at), (900, false, false, None));
   });
}

#[test]
fn a_setting_changed_between_scans_stops_the_queued_write() {
   for setting in ["orbQuestsOnly", "tryToClaimReward"] {
      stop();
      sent();
      set("orbQuestsOnly", false);
      set("tryToClaimReward", true);
      let claim = setting == "tryToClaimReward";
      let server: fn(&str) -> (u16, String) = if claim {
         |call| if call == SCAN { listed(&[completed("v")]) } else { (200, "{}".to_owned()) }
      } else {
         |call| if call == SCAN { listed(&[quest("v", "WATCH_VIDEO", 600, true)]) } else { (200, "{}".to_owned()) }
      };
      begin(server);
      // A claim leaves with the first scan. A video post is due after one.
      if !claim {
         elapse(2);
         host::with(|h| h.clock += 10_000);
      }
      let before = writes("v");
      // Takes the write slot, so the next write waits for it.
      host::run(traffic::send_once(traffic::Lease::current().unwrap(), crate::host::discord_write::WriteMethod::Post, "/first", None, || true)).unwrap();
      host::with(|h| h.sleep_held = true);
      let mut pass = std::pin::pin!(async {
         host::with(|h| h.clock += 1_000);
         turn().await;
      });
      assert!(host::poll(pass.as_mut()).is_pending(), "{setting}: the write was not queued");
      set(setting, setting == "orbQuestsOnly");
      host::with(|h| h.sleep_held = false);
      assert!(host::poll(pass.as_mut()).is_ready());
      assert_eq!(writes("v"), before, "{setting}");
   }
}

#[test]
fn video_timestamps_follow_real_time_while_answers_and_scans_lag() {
   begin(|call| {
      if call == SCAN {
         return listed_credit(since_start() / 10, false);
      }
      let posts = host::with(|h| h.requests.iter().filter(|r| r.1.contains("video-progress")).count()) as i64;
      progress("WATCH_VIDEO", posts - 1, false)
   });
   elapse(100);
   assert_real_time(&video_posts());
}

#[test]
fn video_timestamps_follow_real_time_when_only_scans_show_credit() {
   begin(|call| {
      if call == SCAN {
         return listed_credit(since_start() / 10, false);
      }
      (200, "{}".to_owned())
   });
   elapse(100);
   assert_real_time(&video_posts());
}

/// With nothing but `{}` answers the position is the time since the first post,
/// as it was before only server numbers counted.
#[test]
fn video_timestamps_without_credit_are_the_elapsed_time() {
   begin(uncredited);
   elapse(90);
   let posts = video_posts();
   assert_eq!(posts.len(), MAX_FAILURES as usize);
   assert!(posts.iter().all(|post| post.1 == (post.0 - posts[0].0) as f64), "{posts:?}");
}

#[test]
fn credit_above_the_position_moves_it() {
   begin(|call| {
      if call == SCAN {
         return listed_credit(if since_start() > 20 { 300 } else { 0 }, false);
      }
      (200, "{}".to_owned())
   });
   elapse(40);
   assert!(video_posts().last().is_some_and(|post| post.1 >= 300.0), "{:?}", video_posts());
}

/// A finished queue run with a filter and a halt reason.
fn finished_summary() {
   begin(|_| listed(&[]));
   pause_quest("p");
   run_state().set_queue(vec![crate::fixtures::item("old", quest::Kind::Video)]);
   run_state().engine.set(Engine::Finished);
   run_state().halted.set(Some("halt reason"));
   sent();
}

fn kept() -> (bool, usize, bool, bool) {
   (run_state().engine.get() == Engine::Finished, run_state().queue(Vec::len),
      run_state().paused(|paused| paused == &["p"]), run_state().halted.get().is_some())
}

#[test]
fn a_failed_badge_start_leaves_the_run_as_it_was() {
   finished_summary();
   serve(|_| (403, "{}".to_owned()));
   let reply = host::run(start_badge(1, badge::HOUR_MS));
   assert!(reply.starts_with("Badge:"), "{reply}");
   assert_eq!(kept(), (true, 1, true, true));
   assert!(!badge::present());
}

fn badge_server(call: &str) -> (u16, String) {
   if call.contains("games.json") {
      return (200, r#"[{"id":"1","name":"g","executables":[{"os":"win32","name":"g.exe"}]},{"id":"2","name":"h","executables":[{"os":"win32","name":"h.exe"}]}]"#.to_owned());
   }
   if call == SCAN {
      return listed(&[]);
   }
   if call.starts_with("GET /users/@me?") {
      return (200, r#"{"analytics_token":"t"}"#.to_owned());
   }
   (204, String::new())
}

#[test]
fn a_badge_that_starts_keeps_the_pause_filters() {
   finished_summary();
   serve(badge_server);
   let reply = host::run(start_badge(1, badge::HOUR_MS));
   assert!(reply.starts_with("Badge run started"), "{reply}");
   assert_eq!(kept(), (false, 0, true, false));
}

#[test]
fn a_failed_badge_start_keeps_a_finished_badge() {
   sign_in(Some(11));
   serve(badge_server);
   host::run(start_badge(1, badge::HOUR_MS));
   elapse(5);
   assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Completed));
   serve(|_| (403, "{}".to_owned()));
   host::run(start_badge(1, badge::HOUR_MS));
   assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Completed));
}

#[test]
fn a_filter_that_matches_no_current_quest_says_so_and_stays() {
   begin(video);
   elapse(1);
   assert_eq!(pause_command("zzz"), "Paused zzz. No current quest matches.");
   assert!(paused("zzz", "zzz"));
   assert_eq!(resume_command("zzz"), "Resumed zzz. No current quest matches.");
   assert_eq!(pause_command("v"), "Paused v");
   assert_eq!(resume_command("v"), "Resumed v");
}

#[test]
fn logging_each_task_write_covers_desktop_play_and_claims() {
   set("verbose", true);
   set("tryToClaimReward", true);
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("g", "PLAY_ON_DESKTOP", 60, true), completed("c")]);
      }
      if call.contains("/claim-reward") {
         return (200, r#"{"claimed_at":"2026-01-01T00:00:00Z"}"#.to_owned());
      }
      progress("PLAY_ON_DESKTOP", 60, true)
   });
   elapse(20);
   let logs: Vec<String> = host::with(|h| h.events.iter().filter(|event| event.starts_with("log ")).cloned().collect());
   for write in ["desktop play post (terminal: false)", "desktop play post (terminal: true)", "claim post"] {
      assert!(logs.iter().any(|line| line.contains(write)), "{write}: {logs:#?}");
   }
}

#[test]
fn an_account_missing_when_badge_loading_ends_does_not_fail_the_badge() {
   sign_in(Some(11));
   serve(|call| {
      if call.contains("games.json") { sign_in(None); }
      badge_server(call)
   });
   let reply = host::run(start_badge(1, badge::HOUR_MS));
   assert!(reply.starts_with("Badge run started"), "{reply}");
   sign_in(Some(11));
   assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Running));
}

#[test]
fn a_new_badge_does_not_repeat_a_batch_still_in_flight() {
   sign_in(Some(11));
   serve(badge_server);
   host::run(start_badge(1, badge::HOUR_MS));
   host::with(|h| h.held = true);
   let mut post = std::pin::pin!(badge::tick());
   assert!(host::poll(post.as_mut()).is_pending());
   stop();
   host::with(|h| h.held = false);
   host::run(start_badge(1, badge::HOUR_MS));
   assert!(host::poll(post.as_mut()).is_ready());
   elapse(5);
   let batches = sent_to("/science");
   assert_eq!(batches.len(), 2, "{batches:?}");
   let game = |batch: &String| batch.contains(r#""game_id":"1""#);
   assert_eq!(batches.iter().filter(|batch| game(batch)).count(), 1, "{batches:?}");
}

#[test]
fn start_ends_the_auto_start_wait_for_good() {
   serve(|_| listed(&[]));
   host::with(|h| h.clock = 1_000_000);
   load();
   sign_in(Some(11));
   start();
   run_state().engine.set(Engine::Finished);
   sent();
   elapse(60);
   assert_eq!(sent(), Vec::<String>::new());
}

#[test]
fn a_card_press_after_an_account_switch_resumes_nothing() {
   begin(video);
   elapse(2);
   pause_queue();
   sent();
   sign_in(Some(22));
   on_ui_event(Hook::Resume, crate::ui_handler::Event::Press);
   // The press itself ends the run, before the loop sees the switch.
   assert!(run_state().engine.get() == Engine::Stopped);
   elapse(60);
   assert_eq!(sent(), Vec::<String>::new());
}

#[test]
fn types_and_badge_first_after_a_switch_use_the_new_account() {
   for badge_first in [false, true] {
      stop();
      begin(video);
      elapse(2);
      serve(badge_server);
      sign_in(Some(22));
      if badge_first {
         host::run(start_badge(1, badge::HOUR_MS));
         assert!(badge::snapshot().is_some_and(|run| run.state == badge::State::Running));
         elapse(5);
         assert!(!crate::progress::load(22).is_empty());
         assert!(crate::progress::load(11).is_empty());
      } else {
         serve(|_| listed(&[quest("x", "PLAY_ON_XBOX", 60, true)]));
         assert!(host::run(quest_types()).is_ok_and(|summary| summary.contains("PLAY_ON_XBOX")));
      }
      assert_eq!(run_state().account.get(), Some(22));
      assert!(run_state().queue(Vec::is_empty));
      sign_in(Some(11));
      on_account_switched(11);
   }
}

/// The signed-in account goes missing until the current pass ends.
fn blink() {
   sign_in(None);
}

/// `elapse`, with account 11 back before every pass.
fn elapse_blinking(seconds: u64) {
   for _ in 0..seconds {
      sign_in(Some(11));
      elapse(1);
   }
   sign_in(Some(11));
}

const ONE_VIDEO: &str = "/video-progress";

fn one_video() -> (u16, String) {
   listed(&[quest("v", "WATCH_VIDEO", 20, true)])
}

#[test]
fn a_completion_answered_during_a_blink_is_kept() {
   begin(|call| {
      if call == SCAN { return one_video(); }
      blink();
      progress("WATCH_VIDEO", 20, true)
   });
   elapse_blinking(60);
   assert_eq!(sent_to(ONE_VIDEO).len(), 1);
   row("v", |item| assert!(item.is_some_and(|item| item.completed)));
}

#[test]
fn a_final_post_lost_during_a_blink_is_not_sent_again() {
   begin(|call| {
      // The server keeps listing the quest as not completed.
      if call == SCAN { return one_video(); }
      if call.contains("20.000000") {
         blink();
         return (0, String::new());
      }
      video(call)
   });
   elapse_blinking(120);
   assert_eq!(sent_to("20.000000").len(), 1, "{:?}", sent_to(ONE_VIDEO));
   row("v", |item| assert!(item.is_some_and(|item| item.unconfirmed)));
}

#[test]
fn a_denial_during_a_blink_ends_the_task() {
   fn video_denied(call: &str) -> (u16, String) {
      if call == SCAN { return one_video(); }
      blink();
      (403, "{}".to_owned())
   }
   fn play_denied(call: &str) -> (u16, String) {
      if call == SCAN { return listed(&[quest("v", "PLAY_ON_DESKTOP", 600, true)]); }
      blink();
      (403, "{}".to_owned())
   }
   for server in [video_denied as fn(&str) -> (u16, String), play_denied] {
      stop();
      host::with(|h| {
         h.clock += 1_000_000;
         h.requests.clear();
      });
      begin(server);
      elapse_blinking(150);
      assert_eq!(sent_to("/quests/v/").len(), 1);
      row("v", |item| assert!(item.is_some_and(|item| item.done && item.note.contains("403"))));
   }
}

#[test]
fn a_signed_out_post_during_a_blink_ends_the_run() {
   begin(|call| {
      if call == SCAN { return one_video(); }
      blink();
      (401, "{}".to_owned())
   });
   elapse_blinking(120);
   assert_eq!(sent_to(ONE_VIDEO).len(), 1);
   assert!(!running());
   assert_eq!(banners(), 1);
}

#[test]
fn a_signup_answered_during_a_blink_is_sent_once() {
   fn refused(call: &str) -> (u16, String) { answered(call, 403) }
   fn lost(call: &str) -> (u16, String) { answered(call, 0) }
   fn answered(call: &str, status: u16) -> (u16, String) {
      if call == SCAN { return listed(&[quest("u", "WATCH_VIDEO", 20, false)]); }
      blink();
      (status, "{}".to_owned())
   }
   for server in [refused as fn(&str) -> (u16, String), lost] {
      stop();
      host::with(|h| {
         h.clock += 1_000_000;
         h.requests.clear();
      });
      set("autoEnroll", true);
      sign_in(Some(11));
      serve(server);
      start();
      elapse_blinking(200);
      assert_eq!(sent_to("/enroll").len(), 1);
   }
}

#[test]
fn a_quest_that_returns_to_the_list_continues_its_video() {
   fn uncredited_value(call: &str) -> (u16, String) {
      if call == SCAN { return listed(&[quest("v", "WATCH_VIDEO", 600, true)]); }
      progress("WATCH_VIDEO", 0, false)
   }
   for filtered in [false, true] {
      stop();
      host::with(|h| {
         h.settings.retain(|key, _| key == "viewOnly");
         h.clock += 1_000_000;
         h.requests.clear();
      });
      begin(uncredited_value);
      elapse(20);
      let before = sent_to(ONE_VIDEO).len();
      assert!(before > 1, "{before}");
      if filtered {
         set("orbQuestsOnly", true);
         rescan(listed(&[quest("v", "WATCH_VIDEO", 600, true)]));
      } else {
         rescan(listed(&[]));
      }
      elapse(2);
      row("v", |item| assert!(item.is_none()));
      set("orbQuestsOnly", false);
      rescan(listed(&[quest("v", "WATCH_VIDEO", 600, true)]));
      elapse(200);
      let posts = video_posts();
      assert!(posts.windows(2).all(|pair| pair[1].1 >= pair[0].1), "{filtered} {posts:?}");
      // The failures counted before it left still count.
      assert_eq!(posts.len(), MAX_FAILURES as usize, "{filtered} {posts:?}");
   }
}

#[test]
fn a_claim_answered_during_a_blink_keeps_its_note() {
   fn refused(call: &str) -> (u16, String) { answered(call, 403) }
   fn lost(call: &str) -> (u16, String) { answered(call, 0) }
   fn answered(call: &str, status: u16) -> (u16, String) {
      if call == SCAN { return listed(&[completed("c")]); }
      blink();
      (status, "{}".to_owned())
   }
   for (server, told) in [(refused as fn(&str) -> (u16, String), "403"), (lost, "no answer")] {
      stop();
      host::with(|h| {
         h.clock += 1_000_000;
         h.requests.clear();
      });
      set("tryToClaimReward", true);
      begin(server);
      elapse_blinking(120);
      assert_eq!(sent_to("/claim-reward").len(), 1);
      row("c", |item| assert!(item.is_some_and(|item| item.note.contains(told)), "{told}"));
   }
}

#[test]
fn a_badge_token_read_that_was_sent_is_not_reported_as_unsent() {
   fn lost_in_blink(_: &str) -> (u16, String) {
      blink();
      (0, String::new())
   }
   fn stopped(_: &str) -> (u16, String) {
      stop();
      (0, String::new())
   }
   for (server, told) in [
      (lost_in_blink as fn(&str) -> (u16, String), "no answer"),
      (stopped, "cancelled before its result could be used"),
   ] {
      stop();
      sign_in(Some(11));
      host::with(|h| h.clock += 1_000_000);
      serve(server);
      let reply = host::run(start_badge(1, badge::HOUR_MS));
      assert!(reply.contains(told), "{reply}");
   }
}

#[test]
fn a_suspended_account_sends_no_badge_batch() {
   badge_of_eleven();
   serve(|_| (204, String::new()));
   traffic::suspend(11, u64::MAX);
   elapse(30);
   assert_eq!(sent_to("/science"), Vec::<String>::new());
   assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Failed));
}

#[test]
fn an_unknown_task_without_a_target_does_not_block_the_others() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("v", "WATCH_VIDEO", 20, true)
            .replace(r#""tasks":{"#, r#""tasks":{"SOMETHING_NEW":{},"#)]);
      }
      video(call)
   });
   elapse(10);
   assert!(!sent_to(ONE_VIDEO).is_empty(), "{}", status_text());
}

#[test]
fn an_enrollment_limit_survives_an_account_switch_and_a_reload() {
   fn limited(call: &str) -> (u16, String) {
      if call == SCAN { return listed(&[quest("u", "WATCH_VIDEO", 20, false)]); }
      (429, r#"{"retry_after":600}"#.to_owned())
   }
   begin(limited);
   set("autoEnroll", true);
   run_state().last_scan.set(0);
   elapse(10);
   assert_eq!(sent_to("/enroll").len(), 1);
   sign_in(Some(22));
   on_account_switched(22);
   sign_in(Some(11));
   on_account_switched(11);
   start();
   elapse(120);
   assert_eq!(sent_to("/enroll").len(), 1);
   // A reload keeps only storage. A new thread has no memory of the limit.
   let (storage, clock) = host::with(|h| (h.storage.clone(), h.clock));
   std::thread::spawn(move || {
      host::with(|h| (h.storage, h.clock) = (storage, clock));
      set("autoEnroll", true);
      sign_in(Some(11));
      serve(limited);
      start();
      elapse(120);
      assert!(!sent_to(SCAN).is_empty());
      assert_eq!(sent_to("/enroll"), Vec::<String>::new());
   }).join().unwrap();
}

#[test]
fn resuming_a_failed_badge_starts_nothing() {
   badge_of_eleven();
   serve(|_| (500, "{}".to_owned()));
   elapse(3);
   assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Failed));
   sent();
   resume_command("");
   elapse(70);
   assert_eq!(sent(), Vec::<String>::new());
   assert!(!running());
}

/// A filter is removed when the typed target contains it.
#[test]
fn a_targeted_resume_keeps_the_longer_of_two_overlapping_filters() {
   sign_in(Some(11));
   pause_command("alpha");
   pause_command("alphabet");
   resume_command("alpha");
   assert_eq!(run_state().paused(Clone::clone), ["alphabet"]);
   pause_command("alpha");
   resume_command("alphabet");
   assert!(run_state().paused(Vec::is_empty));
}

#[test]
fn a_global_limit_refuses_the_badge_command_without_a_request() {
   begin(|_| (429, r#"{"retry_after":600,"global":true}"#.to_owned()));
   elapse(2);
   stop();
   sent();
   let reply = host::run(start_badge(1, badge::HOUR_MS));
   assert!(reply.contains("rate limit"), "{reply}");
   assert_eq!(sent(), Vec::<String>::new());
   assert!(!badge::present());
}

#[test]
fn a_rate_limited_terminal_heartbeat_is_sent_again_after_the_limit() {
   begin(|call| {
      if call == SCAN { return listed(&[quest("a", "PLAY_ACTIVITY", 30, true)]); }
      if call == "GET /users/@me/channels" { return (200, r#"[{"id":"7","type":1}]"#.to_owned()); }
      if !call.contains(r#""terminal":true"#) { return progress("PLAY_ACTIVITY", 30, false); }
      if sent_to(r#""terminal":true"#).len() == 1 { return (429, r#"{"retry_after":5}"#.to_owned()); }
      progress("PLAY_ACTIVITY", 30, true)
   });
   elapse(60);
   assert_eq!(sent_to(r#""terminal":true"#).len(), 2);
   row("a", |item| assert!(item.is_some_and(|item| item.completed)));
}

#[test]
fn the_badge_action_reports_the_chosen_hours() {
   for (hours, duration) in [
      (None, 3_600_000),
      (Some(0.5), 1_800_000),
      (Some(24.0), 86_400_000),
   ] {
      host::with(|h| {
         h.user = Some(7);
         h.storage.clear();
         h.clock = 100_000_000;
         h.replies.extend([
            (200, r#"{"quests":[]}"#.to_owned()),
            (200, r#"{"analytics_token":"test"}"#.into()),
            (200, r#"[{"id":"7","name":"Example","executables":[{"os":"win32","name":"game.exe"}]}]"#.into()),
            (204, String::new()),
         ]);
      });
      let mut args = vec![
         Argument { name: "action".into(), value: CommandValue::Text("badge".into()) },
         Argument { name: "games".into(), value: CommandValue::Integer(1) },
      ];
      if let Some(hours) = hours {
         args.push(Argument { name: "hours".into(), value: CommandValue::Number(hours) });
      }
      assert!(matches!(host::run(dispatch_command(Hook::Command, args)), Outcome::Reply(text) if text.contains("started")));
      host::run(turn());
      let calls = sent();
      assert_eq!(calls.len(), 4);
      assert!(calls[0].ends_with(SCAN));
      let body = calls[3].split_once(" /science ").unwrap().1;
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
         Argument { name: "action".into(), value: CommandValue::Text("badge".into()) },
         Argument { name: "games".into(), value: CommandValue::Integer(10) },
         Argument { name: "hours".into(), value: CommandValue::Number(value) },
      ];
      assert!(matches!(host::run(dispatch_command(Hook::Command, args)), Outcome::Reply(text) if text.contains("hours")));
   }
   assert!(sent().is_empty());
}

/// Half an hour per game, so a lost duration shows.
const HALF_HOUR: u64 = badge::HOUR_MS / 2;

fn durations(batch: &str) -> Vec<u64> {
   let body = batch.split_once(" /science ").unwrap().1;
   let body: serde_json::Value = serde_json::from_str(body).unwrap();
   body["events"].as_array().unwrap().iter()
      .filter(|event| event["properties"]["final_heartbeat"] == true)
      .map(|event| event["properties"]["duration_tracked_ms"].as_u64().unwrap())
      .collect()
}

fn timed_badge() {
   sign_in(Some(11));
   host::with(|h| h.clock = 1_000_000);
   serve(badge_server);
   let reply = host::run(start_badge(1, HALF_HOUR));
   assert!(reply.starts_with("Badge run started"), "{reply}");
   sent();
}

#[test]
fn a_timed_badge_sends_nothing_for_another_account() {
   timed_badge();
   sign_in(Some(22));
   elapse(5);
   assert_eq!(sent_to("/science"), Vec::<String>::new());
   assert!(!badge::present());
}

#[test]
fn a_timed_badge_stops_at_a_signed_out_answer() {
   timed_badge();
   serve(|_| (401, "{}".to_owned()));
   let shown = banners();
   elapse(60);
   assert_eq!(sent_to("/science").len(), 1);
   assert_eq!(banners(), shown + 1);
   assert!(!badge::present());
}

#[test]
fn a_timed_badge_resends_the_same_events_only_after_the_limit() {
   timed_badge();
   serve(|call| {
      if sent_to("/science").len() == 1 { return (429, r#"{"retry_after":30}"#.to_owned()); }
      badge_server(call)
   });
   elapse(29);
   assert_eq!(sent_to("/science").len(), 1);
   elapse(5);
   let batches = sent_to("/science");
   assert_eq!(batches.len(), 2, "{batches:?}");
   let body = |batch: &String| batch.split_once(" /science ").map(|parts| parts.1.to_owned());
   assert_eq!(body(&batches[0]), body(&batches[1]));
   assert_eq!(durations(&batches[1]), [HALF_HOUR]);
   assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Completed));
}

/// The catalog holds two games. With the only other one saved, the held game is
/// not used to fill the second slot either.
#[test]
fn a_timed_badge_never_picks_a_batch_still_in_flight() {
   timed_badge();
   host::with(|h| h.held = true);
   let mut post = std::pin::pin!(badge::tick());
   assert!(host::poll(post.as_mut()).is_pending());
   stop();
   host::with(|h| h.held = false);
   crate::progress::save(11, &[2]).unwrap();
   let reply = host::run(start_badge(2, HALF_HOUR));
   assert!(reply.contains("only 1 eligible"), "{reply}");
   assert!(host::run(start_badge(1, HALF_HOUR)).starts_with("Badge run started"));
   assert!(host::poll(post.as_mut()).is_ready());
   elapse(5);
   let batches = sent_to("/science");
   assert_eq!(batches.len(), 2, "{batches:?}");
   assert!(batches[1].contains(r#""game_id":"2""#) && !batches[1].contains(r#""game_id":"1""#), "{batches:?}");
   assert_eq!(durations(&batches[1]), [HALF_HOUR]);
}

const SUSPENDED_LIST: &str = r#"{"quests":[],"quest_access_suspended_until":"2099-01-01T00:00:00+00:00"}"#;

/// Runs `check` as after a reload: only storage and the clock are kept.
fn after_reload(check: fn()) {
   let (storage, clock) = host::with(|h| (h.storage.clone(), h.clock));
   std::thread::spawn(move || {
      host::with(|h| (h.storage, h.clock) = (storage, clock));
      sign_in(Some(11));
      check();
   }).join().unwrap();
}

#[test]
fn a_suspension_survives_a_reload_and_refuses_every_start() {
   sign_in(Some(11));
   traffic::suspend(11, 4_000_000_000_000);
   after_reload(|| {
      serve(|_| (200, "{}".to_owned()));
      start();
      assert!(!running());
      load();
      assert!(!running());
      let reply = host::run(start_badge(1, badge::HOUR_MS));
      assert!(reply.contains("suspended"), "{reply}");
      elapse(30);
      assert_eq!(sent(), Vec::<String>::new());
   });
}

#[test]
fn after_a_suspension_ends_only_a_manual_start_runs_and_nothing_enrolls() {
   sign_in(Some(11));
   traffic::suspend(11, 1);
   after_reload(|| {
      host::with(|h| h.clock = 1_000_000);
      serve(|call| if call == SCAN {
         listed(&[quest("u", "WATCH_VIDEO", 20, false)])
      } else {
         (200, "{}".to_owned())
      });
      set("autoEnroll", true);
      load();
      elapse(30);
      assert_eq!(sent(), Vec::<String>::new());
      start();
      assert!(running());
      elapse(120);
      assert!(!sent_to(SCAN).is_empty());
      assert_eq!(sent_to("/enroll"), Vec::<String>::new());
   });
}

#[test]
fn an_unreadable_end_is_checked_again_after_a_reload() {
   sign_in(Some(11));
   traffic::suspend(11, u64::MAX);
   assert!(traffic::suspended());
   after_reload(|| {
      assert!(!traffic::suspended());
      assert!(traffic::manual_only());
   });
}

#[test]
fn a_badge_start_reads_the_quest_list_first_and_stops_on_a_suspension() {
   sign_in(Some(11));
   host::with(|h| h.clock = 1_000_000);
   serve(|call| if call == SCAN { (200, SUSPENDED_LIST.to_owned()) } else { (200, "{}".to_owned()) });
   let reply = host::run(start_badge(1, badge::HOUR_MS));
   assert!(reply.contains("suspended"), "{reply}");
   assert!(!badge::present());
   assert!(traffic::suspended());
   assert_eq!(sent(), [format!("0: {SCAN}")]);
}

#[test]
fn a_badge_does_not_start_when_quest_access_is_unknown() {
   sign_in(Some(11));
   host::with(|h| h.clock = 1_000_000);
   serve(|_| (500, "{}".to_owned()));
   let reply = host::run(start_badge(1, badge::HOUR_MS));
   assert!(reply.contains("could not be confirmed"), "{reply}");
   assert_eq!(sent(), [format!("0: {SCAN}")]);
}

/// Two accepted quests, one that is open, and one whose reward waits.
fn watched(call: &str) -> (u16, String) {
   if call != SCAN { return (200, r#"{"balance":1250}"#.to_owned()); }
   let ends = |row: String| row.replace(r#""config":{"#, r#""config":{"expires_at":"1970-01-01T10:16:40Z","#);
   let half = quest("half", "PLAY_ON_DESKTOP", 200, true)
      .replace(r#""enrolled_at":"x""#, r#""enrolled_at":"x","progress":{"PLAY_ON_DESKTOP":{"value":100}}"#)
      .replace(r#""config":{"#, r#""config":{"rewards_config":{"rewards":[{"orb_quantity":700}]},"#);
   listed(&[ends(half), quest("open", "WATCH_VIDEO", 20, false), completed("won")])
}

#[test]
fn view_only_is_the_default_and_sends_no_write() {
   for key in ["autoEnroll", "tryToClaimReward"] { set(key, true); }
   host::with(|h| h.settings.remove("viewOnly"));
   host::with(|h| {
      h.user = Some(11);
      h.clock = 1_000_000;
      h.server = Some(watched);
   });
   start();
   elapse(700);
   // One read at the start, then one every five minutes.
   assert_eq!(sent(), ["1: GET /quests/@me", "301: GET /quests/@me", "601: GET /quests/@me"]);
   assert!(running());
   // No warning, and each notice once.
   assert_eq!(host::with(|h| h.toasts.clone()), ["Reward waiting · won", "Ends within 24 h · half", "New quest · open"]);
   let status = status_text();
   for line in ["View only", "REWARD WAITING\nwon", "ACCEPTED\nhalf · 50% · ends in 9h 49m · 🔮 700", "NOT ACCEPTED\nopen"] {
      assert!(status.contains(line), "{line}: {status}");
   }
   let card = run_state().queue(|items| panel::card(items, true));
   assert_eq!(card.title, "view only");
   assert!(card.subtitle.starts_with("1 rewards · 1 accepted · 1 new\nreward · won\n50% · half · 9h 49m"), "{}", card.subtitle);
}

#[test]
fn view_only_announces_a_completion_once_and_notify_silences_it() {
   for notify in [true, false] {
      stop();
      host::with(|h| h.clock += 1_000_000);
      set("viewOnly", true);
      set("notify", notify);
      sign_in(Some(11));
      serve(|call| {
         assert_eq!(call, SCAN);
         listed(&[quest("v", "WATCH_VIDEO", 20, true)])
      });
      start();
      elapse(1);
      toasts();
      serve(|_| listed(&[completed("v")]));
      elapse(700);
      let expected: &[&str] = if notify { &["Completed · v"] } else { &[] };
      assert_eq!(toasts(), expected);
   }
}

/// Two open quests, one with Orbs, and an accepted one without that ends in 5 hours.
fn notices(call: &str) -> (u16, String) {
   assert_eq!(call, SCAN);
   let ends = |row: String, at: &str| row.replace(r#""config":{"#, &format!(r#""config":{{"expires_at":"1970-01-01T{at}Z","#));
   let orbs = quest("orbs", "WATCH_VIDEO", 20, false)
      .replace(r#""config":{"#, r#""config":{"rewards_config":{"rewards":[{"orb_quantity":700}]},"#);
   listed(&[ends(orbs, "20:16:40"), quest("plain", "WATCH_VIDEO", 20, false),
      ends(quest("mine", "WATCH_VIDEO", 20, true), "05:16:40")])
}

/// A load with the default settings, as when Discord starts.
fn launch(server: fn(&str) -> (u16, String)) -> Vec<String> {
   host::with(|h| h.settings.remove("viewOnly"));
   serve(server);
   auto_start();
   elapse(10);
   toasts()
}

#[test]
fn a_launch_in_view_only_announces_new_quests_once_across_restarts() {
   sign_in(Some(11));
   host::with(|h| h.clock = 1_000_000);
   assert_eq!(launch(notices), ["Ends within 24 h · mine", "2 new quests · see /phoenix status"]);
   assert!(running());
   after_reload(|| {
      assert_eq!(launch(notices), ["Ends within 24 h · mine"]);
      // Only the added quest is new, and it is announced with its details.
      serve(|_| {
         let (status, body) = notices(SCAN);
         (status, body.replace(r#""id":"orbs""#, r#""id":"fresh""#))
      });
      elapse(310);
      assert_eq!(toasts(), ["New quest · fresh · 🔮 700 · ends in 19h 55m"]);
      assert!(sent().iter().all(|call| call.ends_with(SCAN)));
      // Another account has its own list.
      stop();
      host::with(|h| h.user = Some(22));
      start();
      elapse(10);
      assert!(toasts().contains(&"2 new quests · see /phoenix status".to_owned()));
   });
}

#[test]
fn view_only_starts_on_load_only_with_notices_or_start_on_load() {
   sign_in(Some(11));
   set("notify", false);
   assert_eq!(launch(notices), Vec::<String>::new());
   assert!(!running());
   set("autoStart", true);
   assert_eq!(launch(notices), Vec::<String>::new());
   assert!(running());
}

#[test]
fn a_wait_for_the_account_does_not_start_quests_after_view_only_is_turned_off() {
   sign_in(None);
   assert_eq!(launch(video), Vec::<String>::new());
   set("viewOnly", false);
   sign_in(Some(11));
   elapse(30);
   assert_eq!((sent(), running()), (Vec::<String>::new(), false));
}

#[test]
fn a_launch_in_view_only_waits_for_the_end_of_a_suspension() {
   sign_in(Some(11));
   traffic::suspend(11, 2_000_000);
   after_reload(|| {
      host::with(|h| h.clock = 1_000_000);
      assert_eq!(launch(notices), Vec::<String>::new());
      assert!(!running());
      assert_eq!((sent(), host::with(|h| h.banners.len())), (Vec::<String>::new(), 0));
   });
   after_reload(|| {
      host::with(|h| h.clock = 3_000_000);
      assert_eq!(launch(notices).len(), 2);
      assert!(sent().iter().all(|call| call.ends_with(SCAN)));
   });
}

#[test]
fn notices_follow_the_orb_filter_and_the_reminder_time() {
   for (hours, ending) in [("24", true), ("6", true), ("1", false)] {
      for orbs_only in [false, true] {
         stop();
         host::with(|h| {
            h.storage.clear();
            h.clock = 1_000_000;
            h.settings.insert("endReminder".into(), sunbird::plugin::settings::Value::Text(hours.into()));
         });
         set("noticeOrbsOnly", orbs_only);
         sign_in(Some(11));
         let shown = launch(notices);
         let mine = format!("Ends within {hours} h · mine");
         assert_eq!(shown.contains(&mine), ending && !orbs_only, "{hours} {orbs_only}: {shown:?}");
         let new = if orbs_only { "New quest · orbs · 🔮 700 · ends in 20h 00m" } else { "2 new quests · see /phoenix status" };
         assert_eq!(shown.last().map(String::as_str), Some(new));
         // The filter hides no quest from the status.
         assert!(status_text().contains("plain"));
      }
   }
}

#[test]
fn turning_view_only_on_stops_a_write_that_waits_and_the_run() {
   begin(video);
   elapse(10);
   assert!(sent().iter().any(|call| call.contains("/video-progress")));
   set("viewOnly", true);
   let lease = traffic::Lease::current().unwrap();
   assert!(matches!(host::run(quest::video(lease, "v", "WATCH_VIDEO", 9.0)), Err(traffic::Error::Cancelled)));
   elapse(120);
   assert!(sent().iter().all(|call| call.ends_with(SCAN)));
   assert!(queued_ids().is_empty());
   // Turning it off needs a new start, and that start warns.
   set("viewOnly", false);
   elapse(400);
   assert!(sent().iter().all(|call| call.ends_with(SCAN)));
   pause_quest("other");
   host::with(|h| h.toasts.clear());
   start();
   elapse(10);
   assert!(sent().iter().any(|call| call.contains("/video-progress")));
   assert_eq!(host::with(|h| h.toasts.clone()), [commands::WARNING]);
   assert!(paused("other", "other"));
}

#[test]
fn view_only_leaves_the_badge_alone() {
   host::with(|h| h.clock = 1_000_000);
   set("viewOnly", true);
   sign_in(Some(11));
   serve(badge_server);
   let reply = host::run(start_badge(1, badge::HOUR_MS));
   assert!(reply.starts_with("Badge run started"), "{reply}");
   sent();
   elapse(30);
   assert!(sent().iter().any(|call| call.contains("Post")));
}

fn status_reply() -> String {
   let arguments = vec![Argument { name: "action".to_owned(), value: CommandValue::Text("status".to_owned()) }];
   match host::run(dispatch_command(Hook::Command, arguments)) {
      Outcome::Reply(text) => text,
      _ => panic!("status sent no reply"),
   }
}

#[test]
fn status_reads_the_orb_balance_once_and_survives_a_failed_read() {
   host::with(|h| h.clock = 1_000_000);
   sign_in(Some(11));
   serve(watched);
   assert!(status_reply().ends_with("Orb balance: 1250"));
   assert_eq!(sent(), ["0: GET /users/@me/virtual-currency/balance"]);
   elapse(600);
   assert!(sent().is_empty());
   for server in [(|_| (200, r#"{"balance":-1}"#.to_owned())) as fn(&str) -> (u16, String),
      |_| (200, r#"{"balance":null}"#.to_owned()), |_| (500, "secret".to_owned())]
   {
      serve(server);
      let reply = status_reply();
      assert!(reply.starts_with("Phoenix Quests") && reply.contains("Orb balance unavailable: "), "{reply}");
      assert!(!reply.contains("secret"), "{reply}");
      assert_eq!(sent().len(), 1);
   }
   sign_in(None);
   assert!(status_reply().contains("Orb balance unavailable: no signed-in account"));
   assert!(sent().is_empty());
}

fn two_of_one_game(call: &str) -> (u16, String) {
   if call == SCAN {
      let other = quest("other", "PLAY_ON_DESKTOP", 600, true).replace(r#""id":"123""#, r#""id":"456""#);
      return listed(&[quest("a", "PLAY_ON_DESKTOP", 600, true), other, quest("b", "PLAY_ON_DESKTOP", 600, true)]);
   }
   let minute = i64::try_from(host::with(|h| h.clock) / 60_000).unwrap() - 16;
   // Discord credits the first quest until it is done, then the second one.
   if call.contains("/a/") { return progress("PLAY_ON_DESKTOP", (minute * 60).min(600), minute >= 10); }
   progress("PLAY_ON_DESKTOP", ((minute - 10) * 60).clamp(0, 600), minute >= 20)
}

#[test]
fn quests_of_one_game_share_a_slot_and_wait_without_an_error() {
   begin(two_of_one_game);
   elapse(300);
   let posts = sent();
   assert!(posts.iter().any(|call| call.contains("/a/")) && posts.iter().any(|call| call.contains("/b/")));
   assert!(!posts.iter().any(|call| call.contains("/other/")), "{posts:?}");
   elapse(600);
   // The first quest ended, but the second still uses the session.
   assert!(row("a", |item| item.is_some_and(|item| item.completed)));
   assert!(row("b", |item| item.is_some_and(|item| !item.done && item.failures == 0)));
   assert!(!sent().iter().any(|call| call.contains(r#""terminal":true"#)));
   elapse(600);
   assert!(row("b", |item| item.is_some_and(|item| item.completed)));
   assert_eq!(sent().iter().filter(|call| call.contains(r#""terminal":true"#) && call.contains("/b/")).count(), 1);
}

#[test]
fn a_game_that_earns_nothing_ends_after_five_attempts() {
   begin(|call| {
      if call == SCAN {
         return listed(&[quest("a", "PLAY_ON_DESKTOP", 600, true), quest("b", "PLAY_ON_DESKTOP", 600, true)]);
      }
      progress("PLAY_ON_DESKTOP", 0, false)
   });
   elapse(900);
   let posts = sent();
   for id in ["a", "b"] {
      // The first post opens the session, so it is not an attempt that failed.
      assert_eq!(posts.iter().filter(|call| call.contains(&format!("/{id}/heartbeat"))).count(), MAX_FAILURES as usize + 1);
      assert!(row(id, |item| item.is_some_and(|item| item.note.contains("did not confirm desktop play"))));
   }
}

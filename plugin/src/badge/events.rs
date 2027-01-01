use super::Game;
#[cfg(test)]
use super::HOUR_MS;

fn json_string(value: &str) -> String {
   let mut output = String::with_capacity(value.len() + 2);
   output.push('"');
   for character in value.chars() {
      match character {
         '"' => output.push_str("\\\""),
         '\\' => output.push_str("\\\\"),
         character if character.is_control() => output.push_str(&format!("\\u{:04x}", u32::from(character))),
         character => output.push(character),
      }
   }
   output.push('"');
   output
}

fn mix(mut value: u64) -> u64 {
   value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
   value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
   value ^ (value >> 31)
}

fn uuid(serial: u64, index: u64) -> String {
   let high = mix(serial ^ index.rotate_left(17) ^ 0x6261_6467_652d_7275);
   let low = mix(index ^ serial.rotate_left(29) ^ 0x6e2d_7365_7373_696f);
   format!(
      "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
      high >> 32,
      high >> 16 & 0xffff,
      high & 0x0fff,
      (low >> 48 & 0x3fff) | 0x8000,
      low & 0x0000_ffff_ffff_ffff,
   )
}

fn heartbeat(game: &Game, heartbeat_id: &str, session_id: &str, signature: &str,
   timestamp: u64, duration: u64, sequence: usize) -> String {
   let final_event = duration > 0;
   format!(
      r#"{{"type":"running_game_heartbeat","properties":{{"client_track_timestamp":{timestamp},"client_heartbeat_session_id":{},"event_sequence_number":{sequence},"game_id":"{}","game_name":{},"game_metadata":null,"game_executable":{},"game_detection_enabled":true,"initial_heartbeat":{},"final_heartbeat":{final_event},"game_session_id":{},"duration_tracked_ms":{duration},"rtc_connection_id":null,"media_session_id":null,"launch_signature":{},"client_app_state":"focused","client_send_timestamp":{timestamp}}}}}"#,
      json_string(heartbeat_id), game.id, json_string(&game.name), json_string(&game.executable),
      !final_event, json_string(session_id), json_string(signature),
   )
}

fn launch(game: &Game, heartbeat_id: &str, signature: &str, timestamp: u64, sequence: usize) -> String {
   format!(
      r#"{{"type":"launch_game","properties":{{"client_track_timestamp":{timestamp},"client_heartbeat_session_id":{},"event_sequence_number":{sequence},"game":{},"game_id":"{}","verified":true,"elevated":false,"is_launcher":false,"game_platform":"desktop","detection_method":"verified_game","is_overlay_enabled":false,"is_overlay_game_enabled":true,"is_overlay_game_source":"OOP_DEFAULT_DATABASE","fullscreen_type":"UNKNOWN","hardware_display_count":1,"overlay_method":"Disabled","activity_status_enabled":true,"activity_status_shared_guilds":[],"current_user_status":"online","game_detection_enabled":true,"executable_path":{},"voice_channel_id":null,"voice_channel_type":null,"voice_channel_bitrate":null,"voice_channel_guild_id":null,"hidden_by_distributor":false,"game_metadata":null,"client_performance_cpu":null,"client_performance_memory":null,"cpu_core_count":null,"accessibility_features":0,"rendered_locale":"en-GB","launch_signature":{},"client_rtc_state":null,"client_app_state":"focused","client_send_timestamp":{timestamp}}}}}"#,
      json_string(heartbeat_id), json_string(&game.name), game.id, json_string(&game.executable),
      json_string(signature),
   )
}

pub(super) fn payload(token: &str, games: &[Game], serial: u64, first_game: usize, stamp: u64,
   duration_ms: u64) -> String {
   let heartbeat_id = uuid(serial, 0);
   let signature = uuid(serial, 1);
   let mut events = Vec::with_capacity(games.len() * 3);
   for (offset, game) in games.iter().enumerate() {
      let index = first_game + offset;
      let session = uuid(serial, index as u64 + 2);
      let sequence = index * 3 + 1;
      events.push(heartbeat(game, &heartbeat_id, &session, &signature,
         stamp.checked_sub(duration_ms).unwrap_or(stamp), 0, sequence));
      events.push(launch(game, &heartbeat_id, &signature, stamp, sequence + 1));
      events.push(heartbeat(game, &heartbeat_id, &session, &signature,
         stamp, duration_ms, sequence + 2));
   }
   format!(r#"{{"token":{},"events":[{}]}}"#, json_string(token), events.join(","))
}

#[cfg(test)]
mod tests {
   use super::*;
   use serde_json::Value;

   fn game(id: u64, name: &str) -> Game {
      Game { id, name: name.to_owned(), executable: format!("bin/{id}.exe") }
   }

   fn events(body: &str) -> Vec<Value> {
      serde_json::from_str::<Value>(body).unwrap()["events"].as_array().unwrap().clone()
   }

   #[test]
   fn builds_complete_one_hour_sessions_and_escapes_catalog_text() {
      let game = game(42, "A \"Quoted\" Game");
      let body = payload("analytics-token", std::slice::from_ref(&game), 17, 0, 9_000_000, HOUR_MS);
      let parsed: Value = serde_json::from_str(&body).unwrap();
      let events = events(&body);

      assert_eq!(parsed["token"], "analytics-token");
      assert_eq!(events.len(), 3);
      assert_eq!(events[0]["type"], "running_game_heartbeat");
      assert_eq!(events[0]["properties"]["initial_heartbeat"], true);
      assert_eq!(events[0]["properties"]["final_heartbeat"], false);
      assert_eq!(events[0]["properties"]["duration_tracked_ms"], 0);
      assert_eq!(events[0]["properties"]["client_track_timestamp"], 5_400_000);
      assert_eq!(events[1]["type"], "launch_game");
      assert_eq!(events[1]["properties"]["game"], game.name);
      assert_eq!(events[1]["properties"]["rendered_locale"], "en-GB");
      assert_eq!(events[2]["properties"]["final_heartbeat"], true);
      assert_eq!(events[2]["properties"]["duration_tracked_ms"], HOUR_MS);
      assert_eq!(events[2]["properties"]["client_track_timestamp"], 9_000_000);
      assert_eq!(events[0]["properties"]["game_session_id"], events[2]["properties"]["game_session_id"]);
      assert_eq!(events[0]["properties"]["client_heartbeat_session_id"], events[1]["properties"]["client_heartbeat_session_id"]);
      assert_ne!(events[0]["properties"]["game_session_id"], events[0]["properties"]["client_heartbeat_session_id"]);
   }

   #[test]
   fn keeps_ids_and_sequence_across_batches_and_retries() {
      let first = payload("token", &[game(42, "One")], 17, 0, 9_000_000, HOUR_MS);
      let second = payload("token", &[game(43, "Two")], 17, 1, 9_000_000, HOUR_MS);
      let retry = payload("token", &[game(43, "Two")], 17, 1, 9_000_000, HOUR_MS);
      let first_events = events(&first);
      let second_events = events(&second);

      assert_eq!(first, payload("token", &[game(42, "One")], 17, 0, 9_000_000, HOUR_MS));
      assert_eq!(second, retry);
      assert_eq!(first_events[0]["properties"]["event_sequence_number"], 1);
      assert_eq!(second_events[0]["properties"]["event_sequence_number"], 4);
      assert_eq!(second_events[2]["properties"]["event_sequence_number"], 6);
      assert_eq!(first_events[0]["properties"]["client_heartbeat_session_id"], second_events[0]["properties"]["client_heartbeat_session_id"]);
      assert_ne!(first_events[0]["properties"]["game_session_id"], second_events[0]["properties"]["game_session_id"]);
   }

   #[test]
   fn uses_requested_duration_and_uuid_shape() {
      let body = payload("token", &[game(42, "One")], 17, 0, 9_000_000, 1_800_000);
      let events = events(&body);
      let session = events[0]["properties"]["game_session_id"].as_str().unwrap();

      assert_eq!(events[0]["properties"]["client_track_timestamp"], 7_200_000);
      assert_eq!(events[2]["properties"]["duration_tracked_ms"], 1_800_000);
      assert_eq!(session.len(), 36);
      assert_eq!(&session[14..15], "4");
      assert!(matches!(&session[19..20], "8" | "9" | "a" | "b"));
   }
}

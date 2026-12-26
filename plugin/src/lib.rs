//! OrionQuests for Sunbird: enrolls quests, advances the REST-completable
//! task types, and claims rewards. Ported from nyxxbit/discord-quest-completer
//! (MIT, Copyright (c) 2026 Gabriel Bertolassi, Copyright (c) 2026 nyxxbit).

// A native build leaves out the `Plugin` impl, so what only it calls looks unused.
// Run state stays in `RefCell`s; a borrow held across an await would panic.
#![deny(clippy::await_holding_refcell_ref)]
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code, unused_imports))]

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

use host::{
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
   runtime::{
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
      notify,
      toast,
   },
};

mod achievement;
mod badge;
mod cooldown;
mod floating;
mod host;

// The `plugin` attribute installs a wasm allocator and a wasm section, so a
// native build generates the same bindings without it. Keep `include` in step
// with `grants` on the attribute below.
#[cfg(not(target_arch = "wasm32"))]
mod bindings {
   sunbird_sdk::wit_bindgen::generate!({
      runtime_path: "::sunbird_sdk::wit_bindgen::rt",
      inline: "package sunbird:guest; world plugin {
         include sunbird:plugin/base@0.1.0;
         include sunbird:plugin/with-discord-write@0.1.0;
         include sunbird:plugin/with-http@0.1.0;
         include sunbird:plugin/with-gateway@0.1.0;
         export sunbird:plugin/ui-handler@0.1.0;
      }",
      path: "../wit",
      world: "sunbird:guest/plugin",
      generate_all,
   });
}
#[cfg(not(target_arch = "wasm32"))]
use bindings::exports;
// The `Settings` derive names `crate::sunbird::plugin::settings`, so the native
// tree swaps its reader there for the fake one.
#[cfg(not(target_arch = "wasm32"))]
mod sunbird {
   pub mod plugin {
      pub use crate::bindings::sunbird::plugin::*;
      pub mod settings {
         pub use crate::bindings::sunbird::plugin::settings::*;
         pub use crate::host::setting as get;
      }
   }
}
mod progress;
mod quest;
mod traffic;
#[cfg_attr(not(feature = "presence"), path = "sessions_off.rs")]
mod sessions;
mod commands;
mod panel;
mod process;
mod scan;
mod scheduler;
mod state;
#[cfg(test)]
mod request_tests;

// The split files and the older modules reach these items through the crate root.
use {
   commands::*,
   panel::*,
   process::*,
   scan::*,
   scheduler::*,
   state::*,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Command,
   Tick,
   Sessions,
   Pause,
   Resume,
   Stop,
   Details,
   Close,
   /// The floating panel and its plain nodes.
   Window,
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
   #[cfg(feature = "presence")]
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
   #[cfg(feature = "presence")]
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
      default = 1.0,
      min = 1.0,
      max = 3.0,
      step = 1.0
   )]
   game_concurrency:    f64,
   #[setting(
      key = "videoConcurrency",
      title = "Video Concurrency",
      description = "How many video quests run at once (1-4; higher finishes faster)",
      default = 2.0,
      min = 1.0,
      max = 4.0,
      step = 1.0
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
   #[cfg(feature = "presence")]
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

fn log(level: Level, text: &str) {
   write(level, &format!("phoenix-quests: {text}"));
}

pub(crate) fn log_info(text: &str) {
   log(Level::Info, text);
}

/// One pass of the run loop.
async fn turn() {
   if badge::present() {
      badge::tick().await;
   } else if running() {
      run_state().begin_tick();
      tick().await;
   }
   draw_panel();
}

fn on_account_switched(user: u64) {
   if !run_state().account_switched(user) { return; }
   let had_queue = !matches!(run_state().engine.get(), Engine::Stopped) || badge::present();
   stop();
   if had_queue {
      alert("Phoenix Quests stopped", "The account changed. Restart Sunbird before starting again.");
   }
}

#[cfg_attr(not(feature = "presence"), allow(unused_variables))]
async fn on_setting_changed(key: OptionsKey) {
   #[cfg(feature = "presence")]
   if key == OptionsKey::HideActivity {
      sessions::hiding_changed();
      sessions::sync().await;
   }
}

#[cfg(target_arch = "wasm32")]
struct PhoenixQuests;

#[cfg(target_arch = "wasm32")]
// Upstream Sunbird does not know the `source` field, so the stock edition omits it.
#[cfg_attr(
   feature = "presence",
   sunbird_sdk::plugin(
      tags: Hook,
      settings: Options,
      grants: [discord_write, http, gateway],
      description: "Desktop play, video and activity quest progress (OrionQuests fork)",
      version: "0.3.6",
      min_sunbird: "2026.12.19.2012",
      author: "2geeky (Rust fork)",
      source: "https://github.com/2geeky/phoenix-quest-completer",
      platform: "desktop",
   )
)]
#[cfg_attr(
   not(feature = "presence"),
   sunbird_sdk::plugin(
      tags: Hook,
      settings: Options,
      grants: [discord_write, http, gateway],
      description: "Desktop play, video and activity quest progress (OrionQuests fork)",
      version: "0.3.6",
      min_sunbird: "2026.12.19.2012",
      author: "2geeky (Rust fork)",
      platform: "desktop",
   )
)]
impl Plugin for PhoenixQuests {
   async fn init() -> Result<(), String> {
      run_state().account.set(current_user());
      let action_choices = ["start", "stop", "status", "preview", "types", "debug", "badge", "pause", "resume"]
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
            description: "Quest ID or name for pause and resume".to_owned(),
            kind:        OptionKind::Text,
            required:    false,
            autocomplete: true,
            ..Default::default()
         },
         CommandOption {
            name:        "games".to_owned(),
            description: "Badge game count (1-500)".to_owned(),
            kind:        OptionKind::Integer,
            required:    false,
            min_value:   Some(1.0),
            max_value:   Some(badge::MAX_REQUESTED_GAMES as f64),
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
         turn().await;
      }
   }

   async fn command_with(tag: Hook, arguments: Vec<Argument>, _place: Place) -> Outcome {
      if tag != Hook::Command {
         return Outcome::None;
      }
      let mut action = String::new();
      let mut target = String::new();
      let mut requested = None;
      for argument in arguments {
         match (argument.name.as_str(), argument.value) {
            ("action", CommandValue::Text(text)) => action = text,
            ("resume" | "quest", CommandValue::Text(text)) => target = text,
            ("games", CommandValue::Integer(value)) => requested = Some(value),
            _ => {},
         }
      }
      match action.trim().to_lowercase().as_str() {
         "start" => {
            start();
            Outcome::Reply(title())
         },
         "stop" => {
            stop();
            Outcome::Reply("Phoenix Quests stopped".to_owned())
         },
         "status" => {
            floating::reopen();
            draw_panel();
            Outcome::Reply(status_text())
         },
         "badge" => {
            let Some(value) = requested else {
               return Outcome::Reply("Badge needs a game count from 1 to 500".to_owned());
            };
            Outcome::Reply(match badge::requested_games(value) {
               Ok(games) => start_badge(games).await,
               Err(error) => format!("Badge: {error}"),
            })
         },
         "types" => Outcome::Reply(match quest_types().await {
            Ok(summary) => summary,
            Err(err) => format!("types: {err}"),
         }),
         "preview" => {
            PREVIEW_UNTIL.set(now() + 15_000);
            floating::reopen();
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
            run_state().paused_mut(|paused| paused.push(needle.clone()));
            let stamp = pause_slot_stamp();
            run_state().queue_mut(|active_list| {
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
               if matches!(run_state().engine.get(), Engine::Paused(_)) || badge::present() { start(); }
               return Outcome::Reply(title());
            }
            run_state().paused_mut(|paused| {
               paused.retain(|item| !target.to_lowercase().contains(&item.to_lowercase()));
            });
            draw_panel();
            Outcome::Reply(format!("Resumed {}", target.trim()))
         },
         _ => Outcome::Reply(
            "usage: /orion or /phoenix start | stop | status | preview | types | debug | badge games:<1-500> | pause [quest] | resume [quest]"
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
      let _ = (invocation, option, typed);
      Vec::new()
   }

   async fn invoked(tag: Hook, invocation: Invocation, place: Place) -> Outcome {
      let arguments = invocation.arguments.into_iter().filter_map(|argument| {
         let value = match argument.value {
            OptionValue::Text(text) => CommandValue::Text(text),
            OptionValue::Integer(value) => CommandValue::Integer(value),
            _ => return None,
         };
         Some(Argument { name: argument.name, value })
      }).collect();
      Self::command_with(tag, arguments, place).await
   }

   async fn account_switched(user: u64) {
      on_account_switched(user);
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      on_setting_changed(key).await;
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      on_ui_event(tag, event);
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
mod fixtures {
   use super::*;

   pub fn item(id: &str, kind: quest::Kind) -> Active {
      Active {
         id: id.into(),
         name: id.into(),
         key: "WATCH_VIDEO".into(),
         target: 300,
         app_id: Some("123".into()),
         kind,
         started: false,
         opened: false,
         progress: 0,
         next_due: 0,
         last_post: 1_000,
         video_suspended_at: None,
         failures: 0,
         done: false,
         completed: false,
         earlier: false,
         claimed: false,
         claim_attempted: false,
         orbs: Default::default(),
         sealed: None,
         expires: None,
         bypass_tried: false,
         note: String::new(),
      }
   }
}

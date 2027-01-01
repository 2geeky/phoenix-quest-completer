//! OrionQuests for Sunbird: enrolls quests, advances the REST-completable
//! task types, and claims rewards. Ported from nyxxbit/discord-quest-completer
//! (MIT, Copyright (c) 2026 Gabriel Bertolassi, Copyright (c) 2026 nyxxbit).
//! Changes after the port: Copyright (c) 2026 2geeky, EUPL-1.2 (see LICENSE).

// A native build leaves out the `Plugin` impl, so what only it calls looks unused.
// Run state stays in `RefCell`s; a borrow held across an await would panic.
#![deny(clippy::await_holding_refcell_ref)]
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code, unused_imports))]

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{BTreeMap, BTreeSet},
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
mod commands;
mod panel;
mod process;
mod scan;
mod scheduler;
mod state;
mod watch;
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
   Pause,
   Resume,
   Stop,
   Details,
   Close,
   /// The floating panel and its plain nodes.
   Window,
   Badge,
}

/// How long before its end an accepted quest is announced.
#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Reminder {
   #[choice(value = "24", label = "24 hours")]
   Day,
   #[choice(value = "6", label = "6 hours")]
   SixHours,
   #[choice(value = "1", label = "1 hour")]
   Hour,
}

impl Reminder {
   const fn hours(self) -> u64 {
      match self {
         Self::Day => 24,
         Self::SixHours => 6,
         Self::Hour => 1,
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "viewOnly",
      title = "View only",
      description = "Only read the quest list: show progress, end times and rewards, and send no quest requests. Turn off to run quests, which can get your Quest access suspended. Then start again",
      default = true
   )]
   view_only:           bool,
   #[setting(
      key = "autoStart",
      title = "Start on load",
      description = "Run quests as soon as the plugin loads. Stays off for an account whose quests Discord suspended. View only with Notify on starts by itself",
      default = false
   )]
   auto_start:          bool,
   #[setting(
      key = "autoEnroll",
      title = "Enroll quests",
      description = "Accept quests before running them. Automated questing can get your Quest access suspended. Does nothing in View only, or for an account whose quests Discord suspended",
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
      key = "randomDelay",
      title = "Random Delay",
      description = "Maximum extra delay in seconds for parallel starts (0-3600)",
      default = 15.0
   )]
   random_delay: f64,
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
      key = "verbose",
      title = "Verbose Logging",
      description = "Log each task write",
      default = false
   )]
   verbose:             bool,
   #[setting(
      key = "notify",
      title = "Notify",
      description = "Toast when a quest completes. In View only, also for new quests, waiting rewards and quests about to end, and the quest list is read when Discord starts",
      default = true
   )]
   notify:              bool,
   #[setting(
      key = "noticeOrbsOnly",
      title = "Notices for Orb quests only",
      description = "In View only, toast only for quests with an Orb reward. The panel still shows the others",
      default = false
   )]
   notice_orbs_only:    bool,
   #[setting(
      key = "endReminder",
      title = "End reminder",
      description = "In View only, how long before its end an accepted quest gets a toast",
      default = Reminder::Day
   )]
   reminder:            Reminder,
}

impl Options {
   /// Whether the plugin may accept quests. A suspension ends that for good, and
   /// view only accepts none.
   fn enrolls(&self) -> bool {
      self.auto_enroll && !watch::view_only() && !traffic::manual_only()
   }
}

fn log(level: Level, text: &str) {
   write(level, &format!("phoenix-quests: {text}"));
}

pub(crate) fn log_info(text: &str) {
   log(Level::Info, text);
}

/// One pass of the run loop.
async fn turn() {
   notice_account();
   if run_state().auto_start.get() && current_user().is_some() {
      auto_start();
   }
   if badge::present() {
      badge::tick().await;
   } else if running() {
      run_state().begin_tick();
      tick().await;
   }
   draw_panel();
}

/// The host can change accounts without calling back, so the loop and every
/// command look before they touch anything an account owns. Returns whether
/// another account ended a run. A missing account changes nothing.
fn notice_account() -> bool {
   current_user().is_some_and(on_account_switched)
}

/// The one path that hands the plugin to another account. Queue, pause filters,
/// skipped signups, stream key, halt reason and badge run all go.
fn on_account_switched(user: u64) -> bool {
   if !run_state().account_switched(user) { return false; }
   let ended = matches!(run_state().engine.get(), Engine::Running | Engine::Paused(_)) || badge::active();
   stop();
   if ended {
      alert("Phoenix Quests stopped", "The account changed. Restart Sunbird before starting again.");
   }
   ended
}

async fn dispatch_command(tag: Hook, arguments: Vec<Argument>) -> Outcome {
   if !matches!(tag, Hook::Command | Hook::Badge) {
      return Outcome::None;
   }
   let mut action = if tag == Hook::Badge { "badge".to_owned() } else { String::new() };
   let mut target = String::new();
   let mut requested = None;
   let mut hours = 1.0;
   for argument in arguments {
      match (argument.name.as_str(), argument.value) {
         ("action", CommandValue::Text(text)) if tag == Hook::Command => action = text,
         ("resume" | "quest", CommandValue::Text(text)) => target = text,
         ("games", CommandValue::Integer(value)) => requested = Some(value),
         ("hours", CommandValue::Number(value)) => hours = value,
         ("hours", CommandValue::Integer(value)) => hours = value as f64,
         _ => {},
      }
   }
   match action.trim().to_lowercase().as_str() {
      "start" => {
         floating::close();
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
         let balance = match quest::orb_balance().await {
            Ok(balance) => format!("Orb balance: {balance}"),
            Err(err) => format!("Orb balance unavailable: {err}"),
         };
         Outcome::Reply(format!("{}\n\n{balance}", status_text()))
      },
      "badge" => {
         let Some(value) = requested else {
            return Outcome::Reply("Badge needs a game count from 1 to 500".to_owned());
         };
         let duration_ms = (hours * badge::HOUR_MS as f64).round();
         if !(0.0..=24.0).contains(&hours) || duration_ms < 1.0 {
            return Outcome::Reply("Choose more than 0 and at most 24 hours per game".to_owned());
         }
         Outcome::Reply(match badge::requested_games(value) {
            Ok(games) => start_badge(games, duration_ms as u64).await,
            Err(error) => format!("Badge: {error}"),
         })
      },
      "types" => Outcome::Reply(match quest_types().await {
         Ok(summary) => summary,
         Err(err) => format!("types: {err}"),
      }),
      "preview" => {
         floating::reopen();
         preview();
         Outcome::Reply("Status card previewed for 15 seconds".to_owned())
      },
      "debug" => match quest::snapshot().await {
         Ok(snapshot) => Outcome::Reply(format!(
            "scanned {}, tasks {}, runnable {}, enrolled {}, claimed {}, orb {}",
            snapshot.scanned,
            snapshot.with_tasks,
            snapshot.runnable,
            snapshot.enrolled,
            snapshot.claimed,
            snapshot.orb_quests
         )),
         Err(err) => Outcome::Reply(format!("debug: {err}")),
      },
      "pause" => Outcome::Reply(pause_command(&target)),
      "resume" => Outcome::Reply(resume_command(&target)),
      _ => Outcome::Reply(
         "usage: /orion or /phoenix start | stop | status | preview | types | debug | badge games:<1-500> [hours] | pause [quest] | resume [quest]"
            .to_owned(),
      ),
   }
}

#[cfg(target_arch = "wasm32")]
struct PhoenixQuests;

#[cfg(target_arch = "wasm32")]
#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, http, gateway],
   description: "Desktop play, video and activity quest progress (OrionQuests fork)",
   version: "0.3.7",
   min_sunbird: "2026.12.19.2012",
   author: "2geeky (Rust fork)",
   platform: "desktop",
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
      let games = CommandOption {
         name:        "games".to_owned(),
         description: "Number of games to report".to_owned(),
         kind:        OptionKind::Integer,
         min_value:   Some(1.0),
         max_value:   Some(badge::MAX_REQUESTED_GAMES as f64),
         ..Default::default()
      };
      let hours = CommandOption {
         name:        "hours".to_owned(),
         description: "Hours per game, up to 24 (default 1)".to_owned(),
         kind:        OptionKind::Number,
         min_value:   Some(0.0),
         max_value:   Some(24.0),
         ..Default::default()
      };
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
            description: "Pause/resume only · quest ID or name".to_owned(),
            kind:        OptionKind::Text,
            required:    false,
            ..Default::default()
         },
         CommandOption {
            description: format!("Badge only · {}", games.description.to_lowercase()),
            ..games.clone()
         },
         CommandOption {
            description: format!("Badge only · {}", hours.description.to_lowercase()),
            ..hours.clone()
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
      let badge_shape = CommandShape::Options(vec![CommandOption { required: true, ..games }, hours]);
      match declare_command(
         Hook::Badge.into(), "badge", "Report game sessions for Game Variety", None, &badge_shape,
      ) {
         Ok(command) => commands.push(command),
         Err(sunbird::plugin::commands::DeclareError::Taken) => {
            log(Level::Warn, "/badge is taken. Use /phoenix badge.");
         },
         Err(error) => return Err(format!("{error:?}")),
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
      auto_start();
      // All queue states share one deferred loop.
      defer(Hook::Tick.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag != Hook::Tick {
         return;
      }
      loop {
         sleep(badge::tick_delay_ms()).await;
         turn().await;
      }
   }

   async fn command_with(tag: Hook, arguments: Vec<Argument>, _place: Place) -> Outcome {
      dispatch_command(tag, arguments).await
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

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      on_ui_event(tag, event);
   }

   /// The debug shell's `POST /plugins/phoenix-quests/press` reaches this; with
   /// `preview` it shows the card for 15 seconds without running a quest.
   async fn setting_pressed(key: String) {
      on_setting_pressed(&key);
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
         credited_at: None,
         done: false,
         completed: false,
         unconfirmed: false,
         earlier: false,
         claimed: false,
         claim_attempted: false,
         orbs: Default::default(),
         sealed: None,
         expires: None,
         note: String::new(),
         withheld: None,
      }
   }
}

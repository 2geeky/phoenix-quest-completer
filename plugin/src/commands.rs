use crate::*;

/// Told once at each start that may send quest progress.
pub(crate) const WARNING: &str = "Phoenix Quests is running quests. Automated questing can get your Quest access suspended.";

pub(crate) fn start() {
   // A run of another account ends here and is not resumed.
   if notice_account() { return; }
   run_state().auto_start.set(false);
   floating::reopen();
   // Nothing could be sent, so nothing starts or resumes.
   if traffic::endless() {
      alert("Phoenix Quests did not start", traffic::ENDLESS);
      draw_panel();
      return;
   }
   if traffic::suspended() {
      alert("Phoenix Quests did not start", "Discord has suspended quests on this account.");
      draw_panel();
      return;
   }
   if badge::active() {
      badge::resume();
      draw_panel();
      return;
   }
   // A finished badge run only holds the card open.
   badge::clear();
   if current_user().is_none() {
      toast("Phoenix Quests did not start: no signed-in account yet. Start it again.");
      draw_panel();
      return;
   }
   let view_only = Options::load().view_only;
   // Turning the setting off takes a new run. The pause filters are the user's.
   if run_state().watching.get() && !view_only {
      let filters = run_state().paused(Clone::clone);
      run_state().stop();
      run_state().set_paused(filters);
   }
   match run_state().start(now()) {
      Some(true) => {
         DETAILS.set(true);
         run_state().watching.set(view_only);
         if !view_only { toast(WARNING); }
      },
      Some(false) => {},
      None => {
         draw_panel();
         return;
      },
   }
   PREVIEW_UNTIL.set(0);
   draw_panel();
}

/// Applied once on load. `autoStart` runs quests. View only only reads, so with
/// notices on it starts without that setting. The host may not know the user yet;
/// the loop then asks again on the first turn that sees one.
pub(crate) fn auto_start() {
   let options = Options::load();
   let watches = options.view_only && options.notify;
   if !options.auto_start && !watches {
      run_state().auto_start.set(false);
   } else if current_user().is_some() {
      run_state().auto_start.set(false);
      if options.view_only {
         // The panel shows the suspension. An alert at every launch adds nothing.
         if traffic::suspended() {
            draw_panel();
            return;
         }
      } else if traffic::manual_only() {
         toast("Start on load is off for this account because Discord suspended its quests.");
         return;
      }
      start();
   } else {
      run_state().auto_start.set(true);
   }
}

/// Shows the card for 15 seconds without running a quest.
pub(crate) fn preview() {
   notice_account();
   PREVIEW_UNTIL.set(now() + 15_000);
   draw_panel();
}

pub(crate) fn pause_queue() {
   // A pause of everything also ends the wait for the first user.
   run_state().auto_start.set(false);
   if badge::present() {
      badge::pause();
      draw_panel();
      return;
   }
   if run_state().pause(now()) {
      draw_panel();
   }
}

/// What a quest filter reply adds when the filter matches no queued quest.
fn unmatched(needle: &str) -> &'static str {
   let lower = needle.to_lowercase();
   let matched = run_state().queue(|items| {
      items.iter().any(|item| item.id == needle || item.name.to_lowercase().contains(&lower))
   });
   if matched { "" } else { ". No current quest matches." }
}

/// The `pause` action: the whole run, or the quests matching `target`.
pub(crate) fn pause_command(target: &str) -> String {
   notice_account();
   if target.trim().is_empty() {
      pause_queue();
      return title();
   }
   let needle = target.trim().to_owned();
   run_state().paused_mut(|paused| {
      if !paused.iter().any(|item| item.to_lowercase() == needle.to_lowercase()) {
         paused.push(needle.clone());
      }
   });
   let stamp = pause_slot_stamp();
   run_state().queue_mut(|active_list| {
      for active in active_list {
         if !active.done
            && (active.id == needle || active.name.to_lowercase().contains(&needle.to_lowercase()))
         {
            active.pause_slot(stamp);
         }
      }
   });
   draw_panel();
   format!("Paused {needle}{}", unmatched(&needle))
}

/// The `resume` action: a paused run, or the pause filters contained in `target`.
pub(crate) fn resume_command(target: &str) -> String {
   notice_account();
   if target.trim().is_empty() {
      let paused = match badge::snapshot() {
         Some(run) => run.state == badge::State::Paused,
         None => matches!(run_state().engine.get(), Engine::Paused(_)),
      };
      if !paused { return "Nothing is paused".to_owned(); }
      start();
      return title();
   }
   let removed = run_state().paused_mut(|paused| {
      let before = paused.len();
      paused.retain(|item| !target.to_lowercase().contains(&item.to_lowercase()));
      paused.len() < before
   });
   if !removed { return format!("No pause filter matches {}", target.trim()); }
   draw_panel();
   format!("Resumed {}{}", target.trim(), unmatched(target.trim()))
}

pub(crate) fn stop() {
   run_state().auto_start.set(false);
   run_state().stop();
   badge::clear();
   PREVIEW_UNTIL.set(0);
   draw_panel();
}

/// Ends the run for a reason only the user can clear, and keeps it for Status.
/// Nothing is sent again until an explicit Start, which scans first.
pub(crate) fn halt(reason: &'static str) {
   stop();
   run_state().halted.set(Some(reason));
   log(Level::Warn, reason);
   alert("Phoenix Quests stopped", reason);
}

pub(crate) async fn quest_types() -> Result<String, String> {
   notice_account();
   let account = current_user().ok_or("no confirmed account for the quest scan")?;
   traffic::ready().map_err(|err| err.to_string())?;
   let lease = traffic::Lease::current().ok_or("no confirmed account for the quest scan")?;
   let quests = quest::fetch(lease, || true).await.map_err(|err| err.to_string())?.quests;
   if current_user() != Some(account) {
      return Err("account changed during quest scan".to_owned());
   }
   let orb_only = Options::load().orb_quests_only;
   let keys = quests
      .iter()
      .filter(|quest| {
         !quest.completed && !quest.claimed
            && (!orb_only || quest.orbs.any())
            && !skipped(&quest.id)
            && !paused(&quest.id, &quest.name)
      })
      .filter_map(quest::pick)
      .filter(|task| is_unsupported(task.kind))
      .map(|task| task.key);
   let summary = unsupported_summary(keys);
   Ok(if summary.is_empty() { "0 unsupported quests".to_owned() } else { summary })
}

pub(crate) async fn start_badge(requested: usize, duration_ms: u64) -> String {
   floating::reopen();
   notice_account();
   if !matches!(run_state().engine.get(), Engine::Stopped | Engine::Finished) || badge::active() {
      return "Stop or close the current run before starting the badge".to_owned();
   }
   run_state().auto_start.set(false);
   let result = badge::start(requested, duration_ms).await;
   // Only a badge that started replaces the queue run. The pause filters are
   // the user's and stay, as they do for Start.
   if result.is_ok() {
      let filters = run_state().paused(Clone::clone);
      run_state().stop();
      run_state().set_paused(filters);
      PREVIEW_UNTIL.set(0);
   }
   draw_panel();
   match result {
      Ok(()) => format!("Badge run started for {requested} games"),
      Err(error) => format!("Badge: {error}"),
   }
}

pub(crate) fn on_setting_pressed(key: &str) {
   if key == "preview" {
      preview();
   }
}

/// The floating panel's ×. It ends quest and badge work, also a paused one. View
/// only sends nothing and its notices do not need the panel, so there, and once
/// a run is over, the panel only closes.
fn close_panel() {
   let quests = matches!(run_state().engine.get(), Engine::Running | Engine::Paused(_))
      && !run_state().watching.get();
   if quests || badge::active() {
      stop();
      toast("Phoenix Quests stopped. /phoenix start runs it again.");
   } else {
      floating::dismissed();
   }
}

pub(crate) fn on_ui_event(tag: Hook, event: ui_handler::Event) {
   if tag == Hook::Window && matches!(event, ui_handler::Event::Dismissed) {
      close_panel();
      return;
   }
   // A press on the card of another account does nothing more than end it.
   if !matches!(event, ui_handler::Event::Press) || notice_account() {
      return;
   }
   match tag {
      Hook::Details => {
         DETAILS.set(!DETAILS.get());
         draw_panel();
      },
      Hook::Close if badge::snapshot().is_some_and(|run|
         matches!(run.state, badge::State::Completed | badge::State::Failed)) => stop(),
      Hook::Stop if badge::snapshot().is_some_and(|run| run.state == badge::State::Paused) => stop(),
      Hook::Resume if badge::snapshot().is_some_and(|run| run.state == badge::State::Paused) => start(),
      Hook::Close if matches!(run_state().engine.get(), Engine::Stopped | Engine::Finished) => {
         stop();
      },
      Hook::Pause => pause_queue(),
      Hook::Resume if matches!(run_state().engine.get(), Engine::Paused(_)) => start(),
      Hook::Stop if matches!(run_state().engine.get(), Engine::Paused(_)) => {
         stop();
         toast("Phoenix Quests stopped");
      },
      _ => {},
   }
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::{fixtures::item, host::{self, run}};

   fn filters() -> Vec<String> {
      run_state().paused(Clone::clone)
   }

   /// A one-game badge run that has finished.
   fn finished_badge() {
      host::with(|h| {
         h.user = Some(7);
         h.clock = 10_000_000;
         h.replies = [
            (200, r#"{"quests":[]}"#.to_owned()),
            (200, r#"{"analytics_token":"token"}"#.to_owned()),
            (200, r#"[{"id":"1","name":"Game","executables":[{"os":"win32","name":"g.exe"}]}]"#.to_owned()),
            (204, String::new()),
         ].into();
      });
      run(badge::start(1, badge::HOUR_MS)).unwrap();
      run(badge::tick());
   }

   #[test]
   fn resume_on_a_finished_badge_starts_nothing_and_keeps_the_card() {
      finished_badge();
      let reply = resume_command("");
      assert_eq!(badge::snapshot().map(|run| run.state), Some(badge::State::Completed));
      assert!(run_state().engine.get() == Engine::Stopped);
      assert_eq!(reply, "Nothing is paused");
   }

   #[test]
   fn resume_acts_only_on_a_paused_run() {
      crate::host::with(|h| h.user = Some(11));
      run_state().account.set(Some(11));
      for engine in [Engine::Stopped, Engine::Running, Engine::Finished] {
         run_state().engine.set(engine);
         assert_eq!(resume_command("  "), "Nothing is paused");
         assert!(run_state().engine.get() == engine);
      }
      run_state().engine.set(Engine::Paused(1));
      assert_eq!(resume_command(""), "Phoenix Quests · Running");
      assert!(run_state().engine.get() == Engine::Running);
   }

   #[test]
   fn a_duplicate_pause_adds_no_second_filter() {
      assert_eq!(pause_command("Alpha"), "Paused Alpha. No current quest matches.");
      assert_eq!(pause_command(" alpha "), "Paused alpha. No current quest matches.");
      assert_eq!(filters(), ["Alpha"]);
   }

   #[test]
   fn resume_reports_success_only_when_it_removed_a_filter() {
      run_state().set_paused(vec!["alpha".to_owned(), "beta".to_owned()]);
      assert_eq!(resume_command("gamma"), "No pause filter matches gamma");
      assert_eq!(filters(), ["alpha", "beta"]);
      assert_eq!(resume_command("   "), "Nothing is paused");
      assert_eq!(filters(), ["alpha", "beta"]);
      assert_eq!(resume_command("ALPHA quest"), "Resumed ALPHA quest. No current quest matches.");
      assert_eq!(filters(), ["beta"]);
   }

   #[test]
   fn pause_by_name_releases_the_matching_slot_once() {
      host::with(|h| h.clock = 5_000);
      let mut video = item("q", quest::Kind::Video);
      video.started = true;
      run_state().set_queue(vec![video]);
      pause_command("q");
      host::with(|h| h.clock = 9_000);
      pause_command("q");
      assert_eq!(run_state().queue(|items| items[0].video_suspended_at), Some(5_000));
   }
}

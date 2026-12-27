use crate::*;

pub(crate) fn start() {
   floating::reopen();
   if badge::active() {
      badge::resume();
      draw_panel();
      return;
   }
   // A finished badge run only holds the card open.
   badge::clear();
   let state = run_state();
   if state.account.get().is_none() { state.account.set(current_user()); }
   match state.start(now()) {
      Some(true) => DETAILS.set(true),
      Some(false) => {},
      None => {
         draw_panel();
         return;
      },
   }
   PREVIEW_UNTIL.set(0);
   draw_panel();
}

pub(crate) fn pause_queue() {
   if badge::present() {
      badge::pause();
      draw_panel();
      return;
   }
   if run_state().pause(now()) {
      draw_panel();
   }
}

pub(crate) fn stop() {
   run_state().stop();
   badge::clear();
   PREVIEW_UNTIL.set(0);
   draw_panel();
}

/// Discord restricted this account's quests: end the queue instead of rescanning.
pub(crate) fn halt_suspended() {
   if !matches!(run_state().engine.get(), Engine::Stopped) { stop(); }
   let text = "Discord has suspended quests on this account.";
   log(Level::Warn, text);
   alert("Phoenix Quests stopped", text);
}

pub(crate) async fn quest_types() -> Result<String, String> {
   let account = current_user().ok_or("no confirmed account for the quest scan")?;
   traffic::ready()?;
   let quests = quest::fetch(|| true).await?;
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
   if !matches!(run_state().engine.get(), Engine::Stopped | Engine::Finished) || badge::active() {
      return "Stop or close the current run before starting the badge".to_owned();
   }
   stop();
   run_state().account.set(current_user());
   let result = badge::start(requested, duration_ms).await;
   draw_panel();
   match result {
      Ok(()) => format!("Badge run started for {requested} games"),
      Err(error) => format!("Badge: {error}"),
   }
}

pub(crate) fn on_ui_event(tag: Hook, event: ui_handler::Event) {
   if tag == Hook::Window && matches!(event, ui_handler::Event::Dismissed) {
      floating::dismissed();
      return;
   }
   if !matches!(event, ui_handler::Event::Press) {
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

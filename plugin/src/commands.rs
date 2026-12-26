use crate::*;

pub(crate) fn start() {
   if badge::active() {
      badge::resume();
      draw_panel();
      return;
   }
   // A finished badge run only holds the card open.
   badge::clear();
   if ACCOUNT.get().is_none() { ACCOUNT.set(current_user()); }
   match ENGINE.replace(Engine::Running) {
      Engine::Paused(since) => {
         let elapsed = now().saturating_sub(since);
         INITIAL_STARTS.update(|mut lanes| {
            for (count, due) in &mut lanes { if *count > 0 { *due = due.saturating_add(elapsed); } }
            lanes
         });
         ACTIVE.with_borrow_mut(|items| {
            for item in items {
               // Paused time earns no video progress.
               if item.video_suspended_at.is_none() {
                  item.last_post = item.last_post.saturating_add(elapsed);
               }
               item.next_due = item.next_due.saturating_add(elapsed);
               item.opened = false;
            }
         });
      },
      Engine::Finished => {
         INITIAL_STARTS.set([(0, 0); 2]);
         // A new run starts from the server's current uncompleted quests.
         // Terminal entries from the previous run must not inflate its count.
         ACTIVE.set(Vec::new());
         DETAILS.set(true);
         LAST_SCAN.set(0);
         BYPASS_HINT_UNTIL.set(0);
      },
      Engine::Stopped => {
         INITIAL_STARTS.set([(0, 0); 2]);
         DETAILS.set(true);
         LAST_SCAN.set(0);
         BYPASS_HINT_UNTIL.set(0);
      },
      Engine::Running => return,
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
   if running() {
      ENGINE.set(Engine::Paused(now()));
      CANCELLED.set(true);
      sessions::clear();
      SCAN.set(Scan::Idle);
      draw_panel();
   }
}

pub(crate) fn stop() {
   ENGINE.set(Engine::Stopped);
   CANCELLED.set(true);
   sessions::clear();
   badge::clear();
   PREVIEW_UNTIL.set(0);
   ACTIVE.set(Vec::new());
   PAUSED.set(Vec::new());
   SKIPPED.set(Vec::new());
   STREAM_KEY.set(None);
   LAST_SCAN.set(0);
   INITIAL_STARTS.set([(0, 0); 2]);
   SCAN.set(Scan::Idle);
   BYPASS_HINT_UNTIL.set(0);
   draw_panel();
}

/// Discord restricted this account's quests: end the queue instead of rescanning.
pub(crate) fn halt_suspended() {
   if !matches!(ENGINE.get(), Engine::Stopped) { stop(); }
   let text = "Discord has suspended quests on this account. Phoenix Quests stopped.";
   log(Level::Warn, text);
   toast(text);
}

pub(crate) async fn quest_types() -> Result<String, String> {
   let account = current_user().ok_or("no confirmed account for the quest scan")?;
   let quests = quest::fetch().await?;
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

pub(crate) async fn start_badge(requested: usize) -> String {
   if !matches!(ENGINE.get(), Engine::Stopped | Engine::Finished) || badge::active() {
      return "Stop or close the current run before starting the badge".to_owned();
   }
   stop();
   ACCOUNT.set(current_user());
   let result = badge::start(requested).await;
   draw_panel();
   match result {
      Ok(()) => format!("Badge run started for {requested} games"),
      Err(error) => format!("Badge: {error}"),
   }
}

pub(crate) fn on_ui_event(tag: Hook, event: ui_handler::Event) {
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
      Hook::Close if matches!(ENGINE.get(), Engine::Stopped | Engine::Finished) => {
         stop();
      },
      Hook::Pause => pause_queue(),
      Hook::Resume if matches!(ENGINE.get(), Engine::Paused(_)) => start(),
      Hook::Stop if matches!(ENGINE.get(), Engine::Paused(_)) => {
         stop();
         toast("Phoenix Quests stopped");
      },
      _ => {},
   }
}

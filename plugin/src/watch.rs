//! View only: reads the quest list and tells the user what it says. The rows
//! here never enter the run queue, so nothing in this mode has work to send.

use crate::*;

/// How often view only reads the quest list. Nothing waits for its answer.
pub(crate) const SCAN_MS: u64 = 300_000;

/// How long before its end an unfinished quest is announced.
const ENDING_MS: u64 = 24 * 60 * 60 * 1_000;

/// The quest rows the panel has room for.
const PANEL_ROWS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
   Completed,
   RewardWaiting,
   Ending,
}

/// Whether quest writes are off: for this run, or by the setting as it is now.
pub(crate) fn view_only() -> bool {
   run_state().watching.get() || Options::load().view_only
}

/// Turns a running queue into a view-only run. The setting works at once in this
/// direction; the other one needs a new Start.
pub(crate) fn enter() {
   if run_state().watching.replace(true) { return; }
   run_state().set_queue(Vec::new());
   run_state().held.set(Held::Nothing);
   run_state().last_scan.set(0);
}

/// Reads the quest list and announces what changed.
pub(crate) async fn refresh(lease: traffic::Lease) -> Result<(), Missed> {
   let stamp = now();
   let quest::Listing { mut quests, repeated, .. } = quest::fetch(lease, tick_active).await?;
   if !tick_active() { return Ok(()); }
   let options = Options::load();
   quests.retain(|quest| {
      !repeated.contains(&quest.id) && !(options.orb_quests_only && !quest.orbs.any())
   });
   run_state().last_scan.set(stamp);
   let before = run_state().watched.replace(quests);
   if options.notify {
      for kind in [Notice::Completed, Notice::RewardWaiting, Notice::Ending] {
         announce(kind, &before, stamp);
      }
   }
   Ok(())
}

/// One toast for every quest that reached `kind` and was not announced for it.
fn announce(kind: Notice, before: &[quest::Quest], stamp: u64) {
   let quests = run_state().watched.borrow();
   let mut told = run_state().told.borrow_mut();
   let mut names = Vec::new();
   for quest in quests.iter() {
      let reached = match kind {
         Notice::Completed => quest.completed
            && before.iter().any(|old| old.id == quest.id && !old.completed),
         Notice::RewardWaiting => quest.completed && !quest.claimed,
         Notice::Ending => quest.enrolled && !quest.completed
            && quest.expires.is_some_and(|end| end.saturating_sub(stamp) <= ENDING_MS),
      };
      if !reached || told.iter().any(|(id, said)| *id == quest.id && *said == kind) { continue; }
      told.push((quest.id.clone(), kind));
      if kind == Notice::Completed && !quest.claimed {
         // One message covers both.
         told.push((quest.id.clone(), Notice::RewardWaiting));
      }
      names.push(short_name(&quest.name, 24));
   }
   let what = match names.as_slice() {
      [] => return,
      [name] => name.clone(),
      _ => format!("{} quests", names.len()),
   };
   toast(&match kind {
      Notice::Completed => format!("Completed · {what}"),
      Notice::RewardWaiting => format!("Reward waiting · {what}"),
      Notice::Ending => format!("Ends within a day · {what}"),
   });
}

/// The watched quests, in the order the panel and the status command show them.
struct Groups<'a> {
   rewards: Vec<&'a quest::Quest>,
   accepted: Vec<&'a quest::Quest>,
   open: Vec<&'a quest::Quest>,
}

fn groups(quests: &[quest::Quest]) -> Groups<'_> {
   let mut groups = Groups { rewards: Vec::new(), accepted: Vec::new(), open: Vec::new() };
   for quest in quests.iter().filter(|quest| !quest.claimed) {
      if quest.completed {
         groups.rewards.push(quest);
      } else if quest.enrolled {
         groups.accepted.push(quest);
      } else {
         groups.open.push(quest);
      }
   }
   groups
}

/// The time to `end`, rounded up to a minute.
fn time_left(end: u64, stamp: u64) -> String {
   let minutes = end.saturating_sub(stamp).div_ceil(60_000);
   match minutes {
      0..60 => format!("{minutes}m"),
      60..1_440 => format!("{}h {:02}m", minutes / 60, minutes % 60),
      _ => format!("{}d {}h", minutes / 1_440, minutes / 60 % 24),
   }
}

fn progress(quest: &quest::Quest) -> Option<String> {
   if !quest.enrolled || quest.completed { return None; }
   let task = quest::pick(quest)?;
   let value = i128::from(progress_of(quest, &task.key).clamp(0, task.target));
   Some(format!("{}%", value * 100 / i128::from(task.target)))
}

fn reward(quest: &quest::Quest) -> Option<String> {
   if quest.orbs.base > 0 { return Some(format!("🔮 {}", quest.orbs.base)); }
   quest.reward.as_deref().map(|name| short_name(name, 40))
}

fn status_line(quest: &quest::Quest, stamp: u64) -> String {
   let end = quest.expires.filter(|_| !quest.completed)
      .map(|end| format!("ends in {}", time_left(end, stamp)));
   [Some(quest.name.clone()), progress(quest), end, reward(quest)]
      .into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn panel_line(quest: &quest::Quest, stamp: u64) -> String {
   let prefix = if quest.completed { "reward · ".to_owned() } else {
      progress(quest).map_or_else(|| "new · ".to_owned(), |percent| format!("{percent} · "))
   };
   let suffix = quest.expires.filter(|_| !quest.completed)
      .map(|end| format!(" · {}", time_left(end, stamp))).unwrap_or_default();
   let limit = 40usize.saturating_sub(prefix.chars().count() + suffix.chars().count());
   format!("{prefix}{}{suffix}", short_name_dots(&quest.name, limit.max(4)))
}

pub(crate) fn status() -> String {
   let quests = run_state().watched.borrow();
   let stamp = now();
   let Groups { rewards, accepted, open } = groups(&quests);
   let mut lines = vec![title(), "Reads the quest list and sends no quest progress".to_owned()];
   if run_state().last_scan.get() == 0 { lines.push("No list read yet".to_owned()); }
   if matches!(run_state().scan.get(), Scan::Failed) {
      lines.push("The last read failed, so these rows can be old".to_owned());
   }
   for (name, rows) in [("REWARD WAITING", rewards), ("ACCEPTED", accepted), ("NOT ACCEPTED", open)] {
      if rows.is_empty() { continue; }
      lines.push(format!("\n{name}"));
      lines.extend(rows.into_iter().map(|quest| status_line(quest, stamp)));
   }
   lines.join("\n")
}

pub(crate) fn panel(expanded: bool) -> Panel {
   let quests = run_state().watched.borrow();
   let stamp = now();
   let Groups { rewards, accepted, open } = groups(&quests);
   let engine = run_state().engine.get();
   let title = match engine {
      Engine::Paused(_) => "paused",
      _ if matches!(run_state().scan.get(), Scan::Failed) => "retrying",
      _ if run_state().last_scan.get() == 0 => "scanning…",
      _ => "view only",
   };
   let total = rewards.len() + accepted.len() + open.len();
   let mut lines = vec![format!("{} rewards · {} accepted · {} new", rewards.len(), accepted.len(), open.len())];
   if expanded {
      let rows = rewards.into_iter().chain(accepted).chain(open);
      lines.extend(rows.take(PANEL_ROWS).map(|quest| panel_line(quest, stamp)));
      if total > PANEL_ROWS {
         lines.push(format!("{} more in /phoenix status", total - PANEL_ROWS));
      }
   }
   Panel {
      image: None,
      title: title.to_owned(),
      subtitle: lines.join("\n"),
      progress: None,
      buttons: panel_buttons(engine, (total > 0).then_some(expanded)),
   }
}

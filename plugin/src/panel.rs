use crate::*;

/// The host adds an overflow marker to subtitle rows, but title text is cut
/// directly. Keep the title within the card and mark omitted details here.
pub(crate) const PANEL_TITLE_LIMIT: usize = 36;

pub(crate) fn status_text() -> String {
   notice_account();
   if let Some(run) = badge::snapshot() {
      let mut lines = vec![title(), format!("{}/{} · {} failed", run.number, run.total, run.failed)];
      if let Some(advice) = run.advice { lines.push(advice.to_owned()); }
      if let Some(error) = run.error { lines.push(error); }
      if let Some(seconds) = run.eta_seconds { lines.push(format!("ETA: {}", estimate(seconds))); }
      return lines.join("\n");
   }
   if run_state().watching.get() { return watch::status(); }
   run_state().queue(|items| {
      let queue = Queue::new(items);
      let stamp = now();
      let mut lines = vec![title(), queue.summary(stamp, false)];
      let halted = run_state().halted.get();
      lines.extend(halted.map(str::to_owned));
      // A Stop forgets the halt reason, but the limit is still there.
      if traffic::endless() && halted != Some(traffic::ENDLESS) {
         lines.push(traffic::ENDLESS.to_owned());
      }
      lines.extend(run_state().signups_stopped.get().map(str::to_owned));
      let (left, total) = queue.counts();
      if total > 0 {
         lines.push(format!("{}/{} done     {} failed", queue.completed.len(), total, queue.failed.len()));
      }
      let mut section = |name: &str, rows: Vec<String>| {
         if !rows.is_empty() {
            lines.push(format!("\n{name}"));
            lines.extend(rows);
         }
      };
      let name = |item: &&Active| format!("{} {}", task_label(item.kind), item.name);
      let active = queue.video.held.iter().chain(&queue.game.held);
      let waiting = queue.video.waiting.iter().chain(&queue.game.waiting);
      if left > 0 {
         let mut rows: Vec<_> = active.map(|item| task_line(item, stamp, &item.name)).collect();
         if running() {
            section("ACTIVE", std::mem::take(&mut rows));
         }
         rows.extend(queue.paused.iter().map(name));
         section("PAUSED", rows);
         section("QUEUED", waiting.map(name).collect());
      }
      let filters = run_state().paused(Clone::clone);
      section("PAUSE FILTERS", filters);
      section("FAILED", queue.failed.iter().map(|item| format!("{} · {}", name(item), item.note)).collect());
      section("UNCONFIRMED", queue.unconfirmed.iter().map(|item| format!("{} · {}", name(item), item.note)).collect());
      // A completed row that cannot be claimed now says why.
      let open_claim = items.iter().filter(|item| {
         item.completed && !item.claimed && !item.claim_attempted && !is_unsupported(item.kind)
            && item.withheld.is_some()
      });
      section("WITHHELD", queue.withheld.iter().copied().chain(open_claim)
         .map(|item| format!("{} · {}", name(&item), item.withheld.unwrap_or_default()))
         .collect());
      // A claim that did not go through is told, also for a quest that was
      // completed before this run.
      let claim_failed = |item: &Active| item.claim_attempted && !item.claimed;
      section("COMPLETED", items.iter()
         .filter(|item| item.completed && !is_unsupported(item.kind) && (!item.earlier || claim_failed(item)))
         .map(|item| if claim_failed(item) { format!("{} · {}", name(&item), item.note) } else { name(&item) })
         .collect());
      section("UNSUPPORTED", queue.unsupported.iter().map(|item| {
         format!("{}\n  {} · {}", item.name, unsupported_reason(&item.key), item.key)
      }).collect());
      lines.join("\n")
   })
}

pub(crate) fn title() -> String {
   if let Some(run) = badge::snapshot() {
      return format!("Phoenix Badge · {}", run.state.label());
   }
   let state = match run_state().engine.get() {
      Engine::Running if run_state().watching.get() => "View only",
      Engine::Running => "Running",
      Engine::Paused(_) => "Paused",
      Engine::Stopped => "Stopped",
      Engine::Finished => "Finished",
   };
   format!("Phoenix Quests · {state}")
}

pub(crate) fn unsupported_reason(key: &str) -> &'static str {
   match key {
      "PLAY_ON_PLAYSTATION" => "Requires PlayStation",
      "PLAY_ON_XBOX" => "Requires Xbox",
      "ACHIEVEMENT_IN_GAME" => "Requires an in-game achievement",
      _ if key.starts_with("STREAM") => "Requires streaming",
      _ => "No supported task",
   }
}

pub(crate) fn unsupported_summary(keys: impl Iterator<Item = String>) -> String {
   let mut counts = BTreeMap::new();
   let mut total = 0;
   for key in keys {
      *counts.entry(key).or_insert(0) += 1;
      total += 1;
   }
   if total == 0 {
      return String::new();
   }
   let mut summary = format!("{total} unsupported quests");
   for (key, count) in counts {
      summary.push_str(&format!("\n{key}: {count}"));
   }
   summary
}

pub(crate) fn task_label(kind: quest::Kind) -> &'static str {
   match kind {
      quest::Kind::Video => "🍿",
      quest::Kind::Game => "🎮",
      quest::Kind::Activity => "Activity",
      quest::Kind::Achievement => "Achievement",
      quest::Kind::Stream | quest::Kind::Unsupported => "Unsupported",
   }
}

/// Time to the numeric target, assuming one second of credit per second.
pub(crate) fn remaining(active: &Active, stamp: u64) -> Option<u64> {
   if active.failures > 0 || active.progress < 0 || active.progress >= active.target {
      return None;
   }
   match active.key.as_str() {
      "WATCH_VIDEO" | "WATCH_VIDEO_ON_MOBILE" | "PLAY_ON_DESKTOP" | "PLAY_ACTIVITY" => {
         let seconds = u64::try_from(active.target - active.progress).ok()?;
         Some(seconds.max(active.next_due.saturating_sub(stamp).div_ceil(1_000)))
      },
      _ => None,
   }
}

/// What an activity achievement counts for in the queue's total. It has no timer
/// of its own, and takes one credited heartbeat and a closing one.
const ACHIEVEMENT_SECONDS: u64 = 60;

/// The share of one quest in the queue's total. Unlike `remaining`, it always has
/// an answer, so a retry or a pending confirmation does not hide the total.
fn share(active: &Active, stamp: u64) -> u64 {
   let wait = active.next_due.saturating_sub(stamp).div_ceil(1_000);
   if active.kind == quest::Kind::Achievement {
      return wait.max(ACHIEVEMENT_SECONDS);
   }
   let left = active.target.saturating_sub(active.progress.max(0)).max(0);
   left.unsigned_abs().max(wait)
}

pub(crate) fn estimate(seconds: u64) -> String {
   let minutes = seconds.div_ceil(60);
   match seconds {
      0..60 => "<1m".to_owned(),
      60..3600 => format!("~{minutes}m"),
      _ => format!("~{}h {:02}m", minutes / 60, minutes % 60),
   }
}

#[derive(Default)]
pub(crate) struct Lane<'a> {
   pub(crate) held: Vec<&'a Active>,
   pub(crate) waiting: Vec<&'a Active>,
}

impl Lane<'_> {
   /// The sessions in flight. Quests of one game share one.
   pub(crate) fn sessions(&self) -> usize {
      self.held.iter().map(|active| active.session()).collect::<BTreeSet<_>>().len()
   }

   /// Quests of one game count one after another, which is the longest they take.
   pub(crate) fn duration(&self, limit: usize, stamp: u64) -> u64 {
      // A lowered limit does not take the slots of quests that already run.
      let limit = limit.max(self.sessions());
      let mut slots = vec![0u64; limit];
      let mut places: BTreeMap<&str, usize> = BTreeMap::new();
      // Reserve held slots first, even when waiting entries come first in the queue.
      for active in &self.held {
         let next = places.len();
         let slot = *places.entry(active.session()).or_insert(next);
         slots[slot] = slots[slot].saturating_add(share(active, stamp));
      }
      for active in &self.waiting {
         let shortest = (0..limit).min_by_key(|slot| slots[*slot]).unwrap_or_default();
         let slot = *places.entry(active.session()).or_insert(shortest);
         slots[slot] = slots[slot].saturating_add(share(active, stamp));
      }
      slots.into_iter().max().unwrap_or_default()
   }
}

pub(crate) fn task_line(active: &Active, stamp: u64, name: &str) -> String {
   let label = task_label(active.kind);
   let progress = if active.target > 0 {
      let value = i128::from(active.progress.clamp(0, active.target));
      format!("{}%", value * 100 / i128::from(active.target))
   } else {
      "?".to_owned()
   };
   let mut line = format!("{label} {progress} · {name}");
   if running() && let Some(seconds) = remaining(active, stamp) {
      line.push_str(&format!(" · {}", estimate(seconds)));
   }
   line
}

pub(crate) fn slot_line(active: &Active, stamp: u64) -> String {
   let suffix = if running() {
      remaining(active, stamp).map(|seconds| format!(" · {}", estimate(seconds))).unwrap_or_default()
   } else { String::new() };
   let prefix = format!("{} {} · ", task_label(active.kind), task_progress(active));
   let limit = 40usize.saturating_sub(prefix.chars().count() + suffix.chars().count());
   let name = short_name_dots(&active.name, limit.max(4));
   format!("{prefix}{name}{suffix}")
}

pub(crate) fn task_progress(active: &Active) -> String {
   if active.target > 0 {
      let value = i128::from(active.progress.clamp(0, active.target));
      format!("{}%", value * 100 / i128::from(active.target))
   } else { "?".to_owned() }
}

pub(crate) fn short_name(name: &str, limit: usize) -> String {
   let mut chars = name.chars().map(|ch| if ch.is_control() { ' ' } else { ch });
   let mut short: String = chars.by_ref().take(limit).collect();
   if chars.next().is_some() {
      short.push('…');
   }
   short
}

pub(crate) fn short_name_dots(name: &str, limit: usize) -> String {
   let clean = name.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect::<String>();
   if clean.chars().count() <= limit { return clean; }
   let keep = limit.saturating_sub(3);
   format!("{}...", clean.chars().take(keep).collect::<String>())
}

pub(crate) fn scan_line(stamp: u64) -> String {
   let delay = run_state().last_scan.get().saturating_add(SCAN_MS).saturating_sub(stamp).div_ceil(1_000);
   match run_state().scan.get() {
      Scan::Busy => "Scanning…".to_owned(),
      Scan::Failed => format!("Retry in {delay}s"),
      Scan::Idle if run_state().last_scan.get() == 0 || delay == 0 => "Scan due".to_owned(),
      Scan::Idle => format!("Scan in {delay}s"),
   }
}

#[derive(Default)]
pub(crate) struct Queue<'a> {
   pub(crate) video: Lane<'a>,
   pub(crate) game: Lane<'a>,
   pub(crate) completed: Vec<&'a Active>,
   pub(crate) failed: Vec<&'a Active>,
   pub(crate) unconfirmed: Vec<&'a Active>,
   pub(crate) unsupported: Vec<&'a Active>,
   pub(crate) paused: Vec<&'a Active>,
   /// Unfinished rows the latest list allows no write for.
   pub(crate) withheld: Vec<&'a Active>,
   pub(crate) orbs: i64,
   pub(crate) video_limit: usize,
   pub(crate) game_limit: usize,
}

impl<'a> Queue<'a> {
   pub(crate) fn new(items: &'a [Active]) -> Self {
      let options = Options::load();
      let mut queue = Self {
         video_limit: lane_limit(options.video_concurrency, MAX_VIDEO_CONCURRENCY),
         game_limit: lane_limit(options.game_concurrency, MAX_GAME_CONCURRENCY),
         ..Self::default()
      };
      for item in items {
         if item.withheld.is_some() && !item.done && !item.completed {
            queue.withheld.push(item);
         } else if is_unsupported(item.kind) {
            if !item.completed { queue.unsupported.push(item); }
         } else if item.completed {
            if !item.earlier { queue.completed.push(item); }
         } else if item.unconfirmed {
            queue.unconfirmed.push(item);
         } else if item.done {
            queue.failed.push(item);
         } else if paused(&item.id, &item.name) {
            queue.paused.push(item);
         } else {
            if !item.claimed {
               // A premium quote alone does not establish account eligibility.
               queue.orbs = queue.orbs.saturating_add(item.orbs.base);
            }
            let lane = if item.kind == quest::Kind::Video { &mut queue.video } else { &mut queue.game };
            if item.started { lane.held.push(item); } else { lane.waiting.push(item); }
         }
      }
      queue
   }

   pub(crate) fn counts(&self) -> (usize, usize) {
      let left = self.video.held.len() + self.video.waiting.len()
         + self.game.held.len() + self.game.waiting.len() + self.paused.len() + self.withheld.len();
      (left, left + self.completed.len() + self.failed.len() + self.unconfirmed.len())
   }

   /// The time until both lanes are empty, while a run has work in one. Quests
   /// that are paused one by one or withheld do not count.
   fn eta(&self, stamp: u64) -> Option<String> {
      let work = [&self.video, &self.game].iter().any(|lane| lane.held.len() + lane.waiting.len() > 0);
      (running() && work).then(|| {
         let video = self.video.duration(self.video_limit, stamp);
         estimate(video.max(self.game.duration(self.game_limit, stamp)))
      })
   }

   pub(crate) fn append_orbs(&self, line: &mut String) {
      if self.orbs > 0 {
         line.push_str(&format!(" · 🔮 {} left", self.orbs));
      }
   }

   pub(crate) fn summary(&self, stamp: u64, panel: bool) -> String {
      let (left, total) = self.counts();
      let (engine, held) = (run_state().engine.get(), run_state().held.get());
      let open = matches!(engine, Engine::Running | Engine::Paused(_));
      let mut line = if left == 0 {
         match engine {
            _ if open && held == Held::Signup => "Signups blocked",
            _ if open && held == Held::Filter => "Waiting for a paused quest",
            _ if total == 0 => "Queue empty",
            // Only a scan ends a run.
            _ if open => "Queue not confirmed yet",
            _ if self.failed.is_empty() && self.unconfirmed.is_empty() => "Queue complete",
            _ => "Queue ended",
         }.to_owned()
      } else if left == self.paused.len() {
         format!("Queue paused · {left} left")
      } else {
         format!("{left} left")
      };
      if let Some(eta) = self.eta(stamp) {
         line.push_str(&format!(" · {eta}"));
      }
      if panel && running() {
         line.push_str(&format!(" · {}", scan_line(stamp)));
      } else if !panel || matches!(run_state().engine.get(), Engine::Paused(_)) {
         self.append_orbs(&mut line);
      }
      line
   }
}

/// Whether no task is left to run, so a scan can confirm the end.
pub(crate) fn tasks_settled(items: &[Active]) -> bool {
   let (left, _) = Queue::new(items).counts();
   left == 0 && items.iter().any(|item| !is_unsupported(item.kind))
}

/// Whether the run has nothing left to do, a claim still to be sent included.
pub(crate) fn queue_finished(items: &[Active]) -> bool {
   tasks_settled(items)
      && !(Options::load().try_to_claim_reward && items.iter().any(claim_due))
}

/// The card's text is all lowercase, quest and game names included.
pub(crate) fn panel_view(active_list: &[Active]) -> Panel {
   card(active_list, DETAILS.get())
}

pub(crate) fn card(active_list: &[Active], expanded: bool) -> Panel {
   let mut panel = match badge::snapshot() {
      Some(run) => badge_panel(&run),
      None if run_state().watching.get() => watch::panel(expanded),
      None => queue_panel(active_list, expanded),
   };
   panel.title = panel.title.to_lowercase();
   panel.subtitle = panel.subtitle.to_lowercase();
   if let Some(progress) = &mut panel.progress {
      progress.start = progress.start.to_lowercase();
   }
   panel
}

pub(crate) fn queue_panel(active_list: &[Active], expanded: bool) -> Panel {
   let stamp = now();
   let queue = Queue::new(active_list);
   let (_, total) = queue.counts();
   let completed = queue.completed.len();
   let failed = queue.failed.len();
   let value = panel_progress_value(active_list);
   let (left, _) = queue.counts();
   let wait = cooldown::until(current_user()).saturating_sub(stamp).div_ceil(1_000);
   let mut title = match run_state().engine.get() {
      Engine::Finished if failed == 0 && queue.unconfirmed.is_empty() => "completed",
      Engine::Finished => "queue ended",
      Engine::Paused(_) => "paused",
      Engine::Stopped if traffic::suspended() || traffic::endless() => "blocked",
      Engine::Stopped => "stopped",
      Engine::Running if matches!(run_state().scan.get(), Scan::Failed) => "retrying",
      Engine::Running if left == 0 && run_state().held.get() == Held::Signup => "blocked",
      Engine::Running if left == 0 && run_state().held.get() == Held::Filter => "waiting",
      Engine::Running if total == 0 && (matches!(run_state().scan.get(), Scan::Busy) || run_state().last_scan.get() == 0) => "scanning…",
      Engine::Running if total == 0 => "no quests · checking again",
      // Every row has settled, but no scan has confirmed the end of the run.
      Engine::Running if total > 0 && left == 0 => "confirming",
      Engine::Running => "running",
   }.to_owned();
   let word = title.clone();
   let eta = queue.eta(stamp);
   if running() && total > 0 {
      title.push_str(&format!(" · 🍿 {}/{} · 🎮 {}/{}",
         queue.video.sessions(), queue.video_limit, queue.game.sessions(), queue.game_limit));
      if queue.orbs > 0 { title.push_str(&format!(" · 🔮 {}", queue.orbs)); }
   } else if matches!(run_state().engine.get(), Engine::Paused(_)) {
      queue.append_orbs(&mut title);
   }
   let mut lines = Vec::new();
   let has_rows = !queue.game.held.is_empty() || !queue.video.held.is_empty();
   let collapsed = has_rows && !expanded
      && matches!(run_state().engine.get(), Engine::Running | Engine::Paused(_));
   if expanded {
      for active in queue.game.held.iter().chain(&queue.video.held) {
         lines.push(slot_line(active, stamp));
      }
   }
   if traffic::endless() {
      lines.push(traffic::ENDLESS.to_owned());
   }
   if wait > 0 && running() {
      lines.push(format!("🔒 signups in {}", estimate(wait)));
   }
   if collapsed {
      if failed > 0 { lines.insert(0, format!("{failed} failed")); }
      return collapsed_panel(&queue, word, &lines);
   }
   Panel {
      image: None,
      title: short_name(&title, PANEL_TITLE_LIMIT),
      subtitle: lines.join("\n"),
      progress: (total > 0).then(|| PanelProgress {
         value,
         start: if failed > 0 { format!("{completed}/{total} · {failed} failed") } else { format!("{completed}/{total}") },
         end: eta.unwrap_or_default(),
      }),
      buttons: panel_buttons(run_state().engine.get(), has_rows.then_some(expanded)),
   }
}

/// The status sits in the button row, between `more` and the run controls.
/// The host always reserves a title line and a subtitle line, so both get a
/// space to hold the row at the bottom of the card.
fn collapsed_panel(queue: &Queue, mut status: String, notices: &[String]) -> Panel {
   if running() {
      status.push_str(&format!(" 🍿{}/{} 🎮{}/{}",
         queue.video.sessions(), queue.video_limit, queue.game.sessions(), queue.game_limit));
   }
   if queue.orbs > 0 { status.push_str(&format!(" 🔮{}", queue.orbs)); }
   let mut buttons = panel_buttons(run_state().engine.get(), Some(false));
   // Pressing the status does what `more` does.
   buttons.insert(1, PanelButton {
      tag: Hook::Details.into(),
      label: status,
      icon: None,
      active: false,
   });
   Panel {
      image: None,
      title: " ".to_owned(),
      subtitle: if notices.is_empty() { " ".to_owned() } else { notices.join("\n") },
      progress: None,
      buttons,
   }
}

/// `expanded` is `None` when there are no rows to show or hide.
pub(crate) fn panel_buttons(state: Engine, expanded: Option<bool>) -> Vec<PanelButton> {
   let button = |tag: Hook, label: &str| PanelButton {
      tag: tag.into(),
      label: label.to_owned(),
      icon: None,
      active: false,
   };
   let mut buttons = Vec::new();
   if let Some(expanded) = expanded {
      buttons.push(button(Hook::Details, if expanded { "less" } else { "more" }));
   }
   match state {
      Engine::Running => buttons.push(button(Hook::Pause, "pause")),
      Engine::Paused(_) => {
         buttons.push(button(Hook::Stop, "stop"));
         buttons.push(button(Hook::Resume, "resume"));
      },
      Engine::Stopped | Engine::Finished => buttons.push(button(Hook::Close, "close")),
   }
   buttons
}

pub(crate) fn badge_panel(run: &badge::Snapshot) -> Panel {
   let state = match run.state {
      badge::State::Running | badge::State::Loading => Engine::Running,
      badge::State::Paused => Engine::Paused(0),
      badge::State::Completed | badge::State::Failed => Engine::Finished,
   };
   let mut footer = format!("{}/{}", run.number, run.total);
   if run.failed > 0 { footer.push_str(&format!(" · {} failed", run.failed)); }
   Panel {
      image: None,
      title: format!("badge · {}", run.state.label().to_lowercase()),
      subtitle: run.advice.unwrap_or_default().to_owned(),
      progress: Some(PanelProgress {
         value: run.progress,
         start: footer,
         end: run.eta_seconds.map(estimate).unwrap_or_default(),
      }),
      buttons: panel_buttons(state, None),
   }
}

pub(crate) fn panel_progress_value(active_list: &[Active]) -> f32 {
   let mut total = 0.0_f64;
   let mut current = 0.0_f64;
   for item in active_list.iter().filter(|item| !is_unsupported(item.kind) && !item.earlier) {
      let target = item.target.max(1) as f64;
      total += target;
      let progress = if item.completed {
         target
      } else if item.done && !item.unconfirmed {
         0.0
      } else {
         item.progress.clamp(0, item.target.max(0)) as f64
      };
      current += progress.min(target);
   }
   if total == 0.0 { 0.0 } else { (current / total) as f32 }
}

pub(crate) fn draw_panel() {
   let visible = run_state().engine.get() != Engine::Stopped
      || badge::present()
      || now() < PREVIEW_UNTIL.get();
   if !visible && !PANEL_SHOWN.get() {
      return;
   }
   if !visible {
      DETAILS.set(false);
   }
   PANEL_SHOWN.set(visible);
   if floating::draw(visible.then(|| run_state().queue(|items| floating::view(items)))) {
      return;
   }
   PANEL.with_borrow(|panel| {
      let Some(panel) = panel else {
         return;
      };
      if visible {
         panel.update(Some(&run_state().queue(|items| panel_view(items))));
      } else {
         panel.update(None);
      }
   });
}

#[cfg(test)]
mod regression_tests {
   #[test]
   fn video_clock_excludes_queue_and_single_quest_pause() {
      let mut video = pending("Video", quest::Kind::Video, 300, false);
      video.last_post = 1_000;
      video.start_slot(46_000);
      assert_eq!(video.video_timestamp(46_000), 0.0);
      video.progress = 30;
      video.last_post = 76_000;
      video.pause_slot(81_000);
      video.start_slot(201_000);
      assert_eq!(video.video_timestamp(201_000), 35.0);
   }

   #[test]
   fn pausing_one_video_during_queue_pause_does_not_count_queue_pause_time() {
      host::with(|host| host.user = Some(11));
      let mut video = pending("Video", quest::Kind::Video, 300, true);
      video.progress = 30;
      video.last_post = 1_000;
      run_state().engine.set(Engine::Paused(6_000));
      set_clock(30_000);
      video.pause_slot(pause_slot_stamp());
      run_state().set_queue(vec![video]);
      set_clock(120_000);
      start();
      run_state().queue_mut(|items| {
         items[0].start_slot(126_000);
         assert_eq!(items[0].video_timestamp(126_000), 35.0);
      });
   }

   #[test]
   fn scan_keeps_a_pause_requested_while_enrollment_is_pending() {
      let mut current = pending("Video", quest::Kind::Video, 300, true);
      current.last_post = 1_000;
      let mut scanned = current.clone();
      current.pause_slot(6_000);
      scanned.preserve_slot_state(&current);
      assert!(!scanned.started);
      assert_eq!(scanned.video_suspended_at, Some(6_000));
      scanned.start_slot(126_000);
      assert_eq!(scanned.video_timestamp(126_000), 5.0);
   }

   #[test]
   fn queue_pause_does_not_double_count_a_single_quest_pause() {
      host::with(|host| host.user = Some(11));
      let mut video = pending("Video", quest::Kind::Video, 300, true);
      video.progress = 30;
      video.last_post = 1_000;
      video.pause_slot(6_000);
      run_state().set_queue(vec![video]);
      run_state().engine.set(Engine::Paused(20_000));
      set_clock(120_000);
      start();
      run_state().queue_mut(|items| {
         items[0].start_slot(126_000);
         assert_eq!(items[0].video_timestamp(126_000), 35.0);
      });
   }

   #[test]
   fn random_delay_stays_bounded_and_can_vary() {
      RANDOM_STATE.set(1);
      assert_eq!(random_delay_ms(0.0), 0);
      assert_eq!(random_delay_ms(f64::NAN), 0);
      let samples: Vec<_> = (0..20).map(|_| random_delay_ms(15.0)).collect();
      assert!(samples.iter().all(|value| *value <= 15_000));
      assert!(samples.iter().any(|value| *value != samples[0]));
   }

   #[test]
   fn initial_parallel_starts_are_spaced_only_until_slots_are_filled() {
      let mut lane = (0, 0);
      assert!(initial_start_allowed(lane, 3, 1_000));
      record_initial_start(&mut lane, 3, 1_000, 7_000);
      assert!(!initial_start_allowed(lane, 3, 52_999));
      assert!(initial_start_allowed(lane, 3, 53_000));
      record_initial_start(&mut lane, 3, 53_000, 15_000);
      assert!(!initial_start_allowed(lane, 3, 112_999));
      assert!(initial_start_allowed(lane, 3, 113_000));
      record_initial_start(&mut lane, 3, 113_000, 0);
      assert!(initial_start_allowed(lane, 3, 113_000));
   }

   use super::*;

   fn set_clock(ms: u64) {
      host::with(|host| host.clock = ms);
   }

   fn sign_in(user: Option<u64>) {
      host::with(|host| host.user = user);
   }

   fn banners() -> Vec<String> {
      host::with(|host| host.banners.clone())
   }

   fn labels(panel: &Panel) -> Vec<&str> {
      panel.buttons.iter().map(|button| button.label.as_str()).collect()
   }

   fn item(id: &str, kind: quest::Kind, completed: bool) -> Active {
      Active {
         id: id.to_owned(), name: id.to_owned(), key: "WATCH_VIDEO".to_owned(),
         target: 120, app_id: None, kind, started: false, opened: false, progress: 0,
         next_due: 0, last_post: 0, video_suspended_at: None, failures: 0, done: true, completed,
         earlier: false, claimed: false, unconfirmed: false, bypass_tried: false, orbs: quest::Orbs::default(), sealed: None, expires: None, note: "video HTTP 403".to_owned(),
         claim_attempted: false, withheld: None, credited_at: None,
      }
   }

   fn pending(name: &str, kind: quest::Kind, seconds: i64, started: bool) -> Active {
      let key = match kind {
         quest::Kind::Game => "PLAY_ON_DESKTOP",
         quest::Kind::Activity => "PLAY_ACTIVITY",
         quest::Kind::Achievement => "ACHIEVEMENT_IN_ACTIVITY",
         _ => "WATCH_VIDEO",
      };
      Active {
         key: key.to_owned(), target: seconds, started, opened: false, done: false,
         ..item(name, kind, false)
      }
   }

   #[test]
   fn orbs_show_only_the_remaining_base_reward() {
      use quest::Kind::{Game, Video, Unsupported};
      assert_eq!(status_text(), "Phoenix Quests · Stopped\nQueue empty");
      let mut first = pending("Trailer", Video, 120, true);
      first.orbs.add(100, 120);
      first.orbs.add(50, 0);
      first.orbs.add(-10, -5);
      let mut next = pending("Game", Game, 900, false);
      next.orbs.add(200, 200);
      assert_eq!(Queue::new(std::slice::from_ref(&next)).orbs, 200);
      let mut console = pending("Console", Unsupported, 900, false);
      console.key = "PLAY_ON_PLAYSTATION".to_owned();
      console.orbs = next.orbs;
      run_state().set_paused(vec!["paused".to_owned()]);
      let tasks = vec![
         first, console,
         Active { orbs: next.orbs, ..item("Done", Game, true) },
         Active { orbs: next.orbs, ..item("Failed", Game, false) },
         Active { orbs: next.orbs, ..pending("Paused", Game, 60, false) },
         Active { orbs: next.orbs, claimed: true, ..pending("Claimed", Game, 60, false) },
         next,
      ];
      run_state().engine.set(Engine::Running);
      for expanded in [false, true] {
         DETAILS.set(expanded);
         let panel = panel_view(&tasks);
         if expanded {
            assert_eq!(panel.title, "running · 🍿 1/2 · 🎮 0/1 · 🔮 350");
         } else {
            assert_eq!(panel.buttons[1].label, "running 🍿1/2 🎮0/1 🔮350");
         }
         assert!(!panel.subtitle.contains("boosted"));
      }
      run_state().set_queue(tasks);
      let status = status_text();
      assert!(status.lines().nth(1).unwrap().ends_with("🔮 350 left"));
      assert!(!status.contains("370"));
      assert!(status.contains("Requires PlayStation · PLAY_ON_PLAYSTATION"));
      run_state().queue_mut(|tasks| tasks.iter_mut().for_each(|item| item.done = true));
      assert!(!status_text().contains("🔮"));
   }

   #[test]
   fn parallel_slots_and_queue_use_the_longer_lane() {
      use quest::Kind::{Activity, Game, Video};
      let tasks = [
         pending("Waiting", Video, 180, false),
         pending("First", Video, 120, true),
         Active { progress: 60, ..pending("Second", Video, 120, true) },
         pending("Third", Game, 180, true),
         pending("Fourth", Activity, 120, false),
      ];
      run_state().engine.set(Engine::Running);
      DETAILS.set(true);
      run_state().last_scan.set(now());
      run_state().set_queue(tasks.to_vec());
      let status = status_text();
      assert!(status.contains("ACTIVE\n🍿 0% · First · ~2m\n🍿 50% · Second · ~1m\n🎮 0% · Third · ~3m"));
      assert!(status.contains("QUEUED\n🍿 Waiting\nActivity Fourth"));
      assert!(!status.contains("FAILED"));
      let panel = panel_view(&tasks);
      assert_eq!(panel.title, "running · 🍿 2/2 · 🎮 1/1");
      assert_eq!(panel.subtitle, concat!(
         "🎮 0% · third · ~3m\n",
         "🍿 0% · first · ~2m\n",
         "🍿 50% · second · ~1m"
      ));
      assert_eq!(panel.buttons[1].label, "pause");
      let videos = panel_view(&tasks[..3]);
      assert_eq!(videos.progress.unwrap().end, "~4m");
      DETAILS.set(false);
      let compact = panel_view(&tasks);
      assert_eq!((compact.title.as_str(), compact.subtitle.as_str()), (" ", " "));
      assert!(compact.progress.is_none());
      assert_eq!(labels(&compact), ["more", "running 🍿2/2 🎮1/1", "pause"]);
   }

   #[test]
   fn uncertain_targets_and_retries_have_no_estimate() {
      let mut task = pending("Task", quest::Kind::Achievement, 1, true);
      run_state().engine.set(Engine::Running);
      DETAILS.set(true);
      let panel = panel_view(std::slice::from_ref(&task));
      assert!(panel.title.contains("🎮 1/1"));
      assert!(panel.subtitle.contains("achievement 0% · task"));
      assert!(!panel.subtitle.contains("No ETA"));
      task = pending("Task", quest::Kind::Video, 100, true);
      task.failures = 1;
      assert_eq!(remaining(&task, now()), None);
      task.failures = 0;
      task.progress = 100;
      assert_eq!(remaining(&task, now()), None);
      task.progress = 99;
      task.next_due = now() + 8_500;
      assert_eq!(remaining(&task, now()), Some(9));
      task.key = "FUTURE_VIDEO".to_owned();
      assert_eq!(remaining(&task, now()), None);
   }

   #[test]
   fn the_queue_total_stays_while_one_quest_has_no_estimate() {
      use quest::Kind::{Achievement, Game, Video};
      run_state().engine.set(Engine::Running);
      let game = pending("Game", Game, 900, true);
      let video = pending("Video", Video, 120, true);
      let total = |second: Active| {
         let rows = [game.clone(), second];
         (panel_view(&rows), Queue::new(&rows).summary(now(), false))
      };
      DETAILS.set(true);
      for second in [
         Active { progress: 120, ..video.clone() },
         Active { failures: 1, ..video.clone() },
         Active { progress: -1, ..video.clone() },
         pending("Werewolf", Achievement, 1, false),
      ] {
         let name = second.name.clone();
         let (panel, summary) = total(second);
         let minutes = if name == "Werewolf" { "~16m" } else { "~15m" };
         assert_eq!(panel.progress.unwrap().end, minutes, "{name}");
         assert!(summary.contains(minutes), "{summary}");
      }
      // A quest paused on its own leaves the total of the others.
      run_state().set_paused(vec!["Video".to_owned()]);
      assert_eq!(total(video.clone()).0.progress.unwrap().end, "~15m");
      // With nothing left to run there is no total.
      assert_eq!(panel_view(&[video]).progress.unwrap().end, "");
   }

   #[test]
   fn the_header_says_completed_only_for_an_ended_run_without_failures() {
      let rows = [item("done", quest::Kind::Game, true), item("failed", quest::Kind::Game, false)];
      run_state().engine.set(Engine::Running);
      assert!(card(&rows, false).title.starts_with("confirming"));
      assert!(card(&rows[..1], false).title.starts_with("confirming"));
      run_state().engine.set(Engine::Finished);
      assert_eq!(card(&rows, false).title, "queue ended");
      assert_eq!(card(&rows[..1], false).title, "completed");
   }

   #[test]
   fn a_held_signup_or_a_suspended_account_reads_as_blocked() {
      sign_in(Some(7));
      set_clock(1_000);
      run_state().engine.set(Engine::Running);
      run_state().last_scan.set(1);
      cooldown::record(current_user().unwrap(), 600_000).unwrap();
      // A stored cooldown alone holds nothing.
      assert!(!card(&[], false).title.starts_with("blocked"));
      run_state().held.set(Held::Signup);
      assert!(card(&[], false).title.starts_with("blocked"));
      assert!(card(&[item("done", quest::Kind::Game, true)], false).title.starts_with("blocked"));
      run_state().engine.set(Engine::Stopped);
      assert_eq!(card(&[], false).title, "stopped");
      traffic::suspend(current_user().unwrap(), 600_000);
      assert_eq!(card(&[], false).title, "blocked");
   }

   #[test]
   fn paused_and_terminal_entries_never_hold_slots() {
      let tasks = [
         pending("Paused", quest::Kind::Video, 10, true),
         Active { started: true, ..item("Done", quest::Kind::Game, true) },
         Active { started: true, ..item("Failed", quest::Kind::Game, false) },
      ];
      run_state().set_paused(vec!["paused".to_owned()]);
      run_state().engine.set(Engine::Running);
      let panel = panel_view(&tasks);
      assert!(panel.title.starts_with("running · "));
      let bar = panel.progress.unwrap();
      assert_eq!(bar.start, "1/3 · 1 failed");
      assert_eq!(bar.end, "");
      assert!(panel_view(&tasks[1..]).title.starts_with("confirming · "));
      assert_eq!(panel_view(&tasks[1..]).subtitle, "");
   }

   #[test]
   fn preview_controls_do_not_start_work_and_stop_frees_slots() {
      host::with(|host| host.user = Some(11));
      fn press(tag: Hook) {
         on_ui_event(tag, ui_handler::Event::Press);
      }
      PREVIEW_UNTIL.set(now() + 15_000);
      press(Hook::Details);
      assert!(DETAILS.get() && PANEL_SHOWN.get() && !running());
      let preview = panel_view(&[]);
      assert!(preview.title.contains("stopped"));
      assert!(preview.subtitle.is_empty());
      assert_eq!(preview.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["close"]);
      let (header, body) = float().expect("panel open");
      assert!(!header.iter().chain(&body).any(|text| text == "[close]"), "× already closes the floating panel");
      press(Hook::Resume);
      assert!(!running());
      press(Hook::Close);
      assert!(!PANEL_SHOWN.get() && !DETAILS.get());
      let mut first = pending("One", quest::Kind::Video, 30, true);
      first.orbs.add(100, 120);
      first.last_post = now();
      first.next_due = now() + 3000;
      run_state().set_queue(vec![first, pending("Two", quest::Kind::Game, 90, true)]);
      start();
      press(Hook::Stop);
      assert!(running(), "a stale Stop must not bypass Pause");
      press(Hook::Details);
      press(Hook::Pause);
      assert!(!running() && PANEL_SHOWN.get() && !tick_active());
      let compact = run_state().queue(|items| panel_view(items));
      assert_eq!(labels(&compact), ["more", "paused 🔮100", "stop", "resume"]);
      assert_eq!(compact.buttons[1].tag, u32::from(Hook::Details));
      press(Hook::Details);
      let expanded = run_state().queue(|items| panel_view(items));
      assert_eq!(expanded.subtitle, "🎮 0% · two\n🍿 0% · one");
      assert!(status_text().contains("PAUSED\n🍿 0% · One\n🎮 0% · Two"));
      set_clock(61_000);
      press(Hook::Resume);
      assert!(running() && DETAILS.get() && !tick_active());
      run_state().queue(|items| {
         assert_eq!(items[0].last_post, now());
         assert_eq!(items[0].next_due, now() + 3000);
      });
      press(Hook::Pause);
      press(Hook::Stop);
      assert!(!running() && !PANEL_SHOWN.get() && run_state().queue(Vec::is_empty));
      assert_eq!(status_text(), "Phoenix Quests · Stopped\nQueue empty");
   }

   fn float() -> Option<(Vec<String>, Vec<String>)> {
      host::with(|host| host.float.as_ref().map(|(header, body)| (header.texts(), body.texts())))
   }

   fn press_float(label: &str) {
      let tag = host::with(|host| {
         let (header, body) = host.float.as_ref().expect("panel open");
         header.button(label).or_else(|| body.button(label)).expect("button shown")
      });
      let tag = [Hook::Pause, Hook::Resume, Hook::Stop, Hook::Close]
         .into_iter()
         .find(|hook| u32::from(*hook) == tag)
         .expect("a panel control");
      on_ui_event(tag, ui_handler::Event::Press);
   }

   #[test]
   fn explicit_start_restores_the_expanded_panel_but_updates_keep_it_in_place() {
      host::with(|host| host.user = Some(7));
      run_state().set_queue(vec![pending("One", quest::Kind::Video, 120, true)]);
      for count in 1..=2 {
         let action = Argument { name: "action".into(), value: CommandValue::Text("start".into()) };
         host::run(dispatch_command(Hook::Command, vec![action]));
         draw_panel();
         assert!(float().is_some());
         host::with(|host| {
            assert_eq!(host.float_opens.len(), count);
            let panel = host.float_opens.last().unwrap();
            assert!(!panel.minimized);
            assert_eq!(panel.at, Some((500.0, 360.0)));
         });
      }
   }

   #[test]
   fn floating_panel_follows_the_run() {
      host::with(|host| host.user = Some(11));
      let mut video = pending("One", quest::Kind::Video, 120, true);
      video.orbs.add(100, 120);
      run_state().set_queue(vec![video, item("Broken", quest::Kind::Game, false)]);
      start();
      draw_panel();
      let (header, body) = float().expect("panel open");
      assert_eq!(header, ["running", "· 0/2 · 1 failed · ~2m · 100 🔮", "[pause]"]);
      assert_eq!(body, ["🍿 0% · one · ~2m", "bar 0/2 · 1 failed · ~2m"]);
      press_float("pause");
      let (header, _) = float().expect("panel open");
      assert_eq!(header, ["paused", "· 0/2 · 1 failed · 100 left 🔮", "[stop]", "[resume]"]);
      press_float("stop");
      assert!(float().is_none());
   }

   #[test]
   fn closing_the_panel_stops_running_and_paused_quests() {
      host::with(|host| host.user = Some(11));
      for paused in [false, true] {
         run_state().set_queue(vec![pending("One", quest::Kind::Video, 120, true)]);
         start();
         if paused { pause_queue(); }
         draw_panel();
         on_ui_event(Hook::Window, ui_handler::Event::Dismissed);
         draw_panel();
         assert!(float().is_none());
         assert!(run_state().engine.get() == Engine::Stopped, "paused: {paused}");
         assert!(run_state().queue(|items| items.is_empty()));
         assert_eq!(host::with(|host| host.toasts.last().cloned()).unwrap(), "Phoenix Quests stopped. /phoenix start runs it again.");
      }
   }

   #[test]
   fn a_closed_view_only_panel_stays_closed_until_asked_for() {
      host::with(|host| host.user = Some(11));
      run_state().set_queue(vec![pending("One", quest::Kind::Video, 120, true)]);
      start();
      run_state().watching.set(true);
      draw_panel();
      on_ui_event(Hook::Window, ui_handler::Event::Dismissed);
      draw_panel();
      assert!(float().is_none());
      assert!(running(), "view only keeps reading the list for its notices");
      assert_eq!(host::with(|host| host.toasts.last().cloned()).unwrap(), "Panel closed. /phoenix status opens it again.");
      floating::reopen();
      draw_panel();
      assert!(float().is_some());
   }

   #[test]
   fn a_build_without_floating_panels_keeps_the_docked_card() {
      host::with(|host| host.user = Some(11));
      host::with(|host| host.float_refused = true);
      PANEL.with_borrow_mut(|slot| *slot = host::ui::add_user_panel(None).ok());
      run_state().set_queue(vec![pending("One", quest::Kind::Video, 120, true)]);
      start();
      draw_panel();
      assert!(float().is_none());
      assert!(host::with(|host| host.events.iter().any(|event| event.starts_with("panel "))));
   }

   #[test]
   fn late_responses_cannot_update_a_paused_or_restarted_queue() {
      host::with(|host| host.user = Some(11));
      let task = pending("Video", quest::Kind::Video, 120, true);
      let update = Active { progress: 10, ..task.clone() };
      run_state().set_queue(vec![task.clone()]);
      start();
      pause_queue();
      for restart in [false, true] {
         if restart { start(); }
         store(update.clone());
         done(&task.id, "late", true);
         run_state().queue(|items| assert!(items[0].progress == 0 && !items[0].done));
      }
      run_state().begin_tick();
      store(update.clone());
      run_state().queue(|items| assert_eq!(items[0].progress, 10));
      stop();
      store(update);
      done(&task.id, "late", true);
      assert!(run_state().queue(Vec::is_empty));
   }

   #[test]
   fn footer_keeps_separate_labels_and_only_status_lists_unsupported_tasks() {
      use quest::Kind::{Video, Game, Unsupported};
      run_state().engine.set(Engine::Running);
      let mut items = vec![item("Done", Video, true); 4];
      items.extend(vec![pending("Waiting", Game, 60, false); 6]);
      items.push(item("Console", Unsupported, false));
      let panel = panel_view(&items);
      let bar = panel.progress.unwrap();
      assert_eq!((bar.start.as_str(), bar.end.as_str()), ("4/10", "~6m"));
      assert!(!panel.subtitle.contains("unsupported"));
      run_state().set_queue(items);
      assert!(status_text().contains("UNSUPPORTED\nConsole"));
   }

   #[test]
   fn scan_and_signup_deadlines_are_independent() {
      run_state().engine.set(Engine::Running);
      DETAILS.set(true);
      sign_in(Some(7));
      cooldown::record(7, now() + 871_000).unwrap();
      assert!(panel_view(&[]).subtitle.contains("🔒 signups in ~15m"));
      run_state().scan.set(Scan::Busy);
      let panel = panel_view(&[pending("Clip", quest::Kind::Video, 120, true)]);
      assert_eq!(panel.title, "running · 🍿 1/2 · 🎮 0/1");
      assert_eq!(panel.subtitle, "🍿 0% · clip · ~2m\n🔒 signups in ~15m");
      DETAILS.set(false);
      let compact = panel_view(&[pending("Clip", quest::Kind::Video, 120, true)]);
      assert_eq!(compact.buttons[1].label, "running 🍿1/2 🎮0/1");
      assert_eq!(compact.subtitle, "🔒 signups in ~15m");
      let mut blocked = item("Locked", quest::Kind::Game, false);
      blocked.done = true;
      let failing = panel_view(&[pending("Clip", quest::Kind::Video, 120, true), blocked]);
      assert_eq!(failing.subtitle, "1 failed\n🔒 signups in ~15m");
      assert!(!panel.subtitle.contains("Enrolled quests"));
      run_state().scan.set(Scan::Failed);
      run_state().last_scan.set(now());
      // The longest deadline wins, so only time ends the cooldown.
      host::with(|h| h.clock += 871_000);
      run_state().last_scan.set(now());
      assert!(panel_view(&[]).title.starts_with("retrying"));
      assert_eq!(panel_view(&[]).subtitle, "");
   }

   #[test]
   fn estimates_respect_clamps_and_untrusted_values() {
      assert_eq!(lane_limit(99.0, MAX_VIDEO_CONCURRENCY), 4);
      assert_eq!(lane_limit(2.9, MAX_GAME_CONCURRENCY), 2);
      assert_eq!(lane_limit(f64::NAN, MAX_GAME_CONCURRENCY), 1);
      let mut task = pending("One\nTwo\t三四五六七八九十", quest::Kind::Video, i64::MAX, true);
      task.progress = i64::MAX - 1;
      let line = slot_line(&task, now());
      assert!(line.starts_with("🍿 99% · "));
      assert!(line.contains("One Two 三四五六七八九十") && !line.contains(char::is_control));
      let other = Active { id: "other".to_owned(), ..task.clone() };
      let lane = Lane { held: vec![&task, &other], waiting: vec![] };
      assert_eq!(lane.duration(1, now()), 1);
      let (huge, more) = (Active { progress: 0, ..task.clone() }, Active { progress: i64::MIN, ..task.clone() });
      let lane = Lane { held: vec![], waiting: vec![&huge, &more, &huge] };
      assert_eq!(lane.duration(1, now()), u64::MAX);
   }

   #[test]
   fn slot_names_leave_display_width_to_the_host() {
      run_state().engine.set(Engine::Running);
      let mut task = pending("Sample", quest::Kind::Game, 120, true);
      for name in ["i".repeat(60), "W".repeat(60), "界".repeat(256)] {
         task.name = name;
         let line = slot_line(&task, now());
         assert!(line.starts_with("🎮 0% · ") && line.ends_with(" · ~2m"));
         assert!(line.chars().count() <= 40);
      }
      task.name.push('尾');
      assert!(slot_line(&task, now()).ends_with(" · ~2m"));
      run_state().set_queue(vec![task]);
      assert!(status_text().contains("界尾"));
   }

   #[test]
   fn long_panel_title_ends_with_an_ellipsis() {
      run_state().engine.set(Engine::Running);
      DETAILS.set(true);
      let mut task = pending("Quest", quest::Kind::Game, 120, true);
      task.orbs.add(123_456_789, 123_456_789);
      let panel = panel_view(&[task]);
      assert!(panel.title.ends_with('…'));
      assert!(panel.title.chars().count() <= PANEL_TITLE_LIMIT + 1);
   }

   #[test]
   fn cooldown_belongs_to_the_account_that_received_the_response() {
      cooldown::record(11, 61_000).unwrap();
      assert_eq!(cooldown::until(Some(11)), 61_000);
      assert_eq!(cooldown::until(Some(22)), 0);
      cooldown::record(22, 91_000).unwrap();
      assert_eq!(cooldown::until(Some(11)), 61_000);
      assert_eq!(cooldown::until(Some(22)), 91_000);
      assert_eq!(cooldown::until(None), 0);
   }

   #[test]
   fn legacy_global_cooldown_does_not_block_any_account() {
      host::storage::set("enroll-after", "999999").unwrap();
      assert_eq!(cooldown::until(Some(33)), 0);
   }

   #[test]
   fn startup_account_notification_does_not_report_a_switch() {
      run_state().engine.set(Engine::Stopped);
      on_account_switched(123);
      assert!(banners().is_empty());
   }

   #[test]
   fn idle_startup_identity_change_does_not_claim_to_stop_quests() {
      run_state().account.set(Some(122));
      run_state().engine.set(Engine::Stopped);
      on_account_switched(123);
      assert!(banners().is_empty());
      assert_eq!(run_state().account.get(), Some(123));
   }

   #[test]
   fn repeated_same_account_notifications_keep_the_queue() {
      on_account_switched(123);
      host::with(|host| host.banners.clear());
      run_state().engine.set(Engine::Running);
      run_state().set_queue(vec![item("same account", quest::Kind::Video, false)]);
      for _ in 0..5 { on_account_switched(123); }
      assert!(running());
      assert_eq!(run_state().queue(Vec::len), 1);
      assert!(banners().is_empty());
   }

   #[test]
   fn start_records_the_account_before_any_switch_notification() {
      sign_in(Some(122));
      start();
      on_account_switched(123);
      assert!(!running());
      assert_eq!(banners().len(), 1);
   }

   #[test]
   fn starting_a_new_run_discards_terminal_entries_from_the_previous_run() {
      sign_in(Some(122));
      run_state().engine.set(Engine::Finished);
      run_state().set_queue(vec![
         item("old completed", quest::Kind::Game, true),
         pending("new quest", quest::Kind::Game, 120, false),
      ]);
      start();
      assert!(running());
      assert_eq!(run_state().queue(Vec::len), 0);
   }

   #[test]
   fn a_first_notification_for_the_owner_is_not_a_switch() {
      sign_in(Some(123));
      start();
      on_account_switched(123);
      assert!(running());
      assert!(banners().is_empty());
      on_account_switched(124);
      assert!(!running());
      assert_eq!(banners().len(), 1);
   }

   #[test]
   fn account_switch_still_warns_and_clears_a_paused_queue() {
      run_state().account.set(Some(122));
      run_state().engine.set(Engine::Paused(now()));
      run_state().set_queue(vec![item("paused account", quest::Kind::Video, false)]);
      on_account_switched(123);
      assert!(matches!(run_state().engine.get(), Engine::Stopped));
      assert!(run_state().queue(Vec::is_empty));
      assert_eq!(banners().len(), 1);
   }

   #[test]
   fn account_switch_stops_and_clears_the_previous_queue() {
      on_account_switched(122);
      host::with(|host| host.banners.clear());
      run_state().engine.set(Engine::Running);
      run_state().set_queue(vec![item("previous account", quest::Kind::Video, false)]);
      run_state().set_paused(vec!["old pause".to_owned()]);
      run_state().set_skipped(vec!["old skip".to_owned()]);
      run_state().set_stream_key(Some(Ok("old channel".to_owned())));
      run_state().last_scan.set(123);
      on_account_switched(123);
      assert!(!running());
      assert!(run_state().queue(Vec::is_empty));
      assert!(run_state().paused(Vec::is_empty));
      assert!(run_state().skipped(Vec::is_empty));
      assert!(run_state().stream_key().is_none());
      assert_eq!(run_state().last_scan.get(), 0);
      assert_eq!(banners().len(), 1);
   }

   #[test]
   fn enrollment_cooldown_is_visible_even_without_a_queue() {
      run_state().set_queue(Vec::new());
      run_state().set_paused(Vec::new());
      sign_in(Some(44));
      cooldown::record(44, 61_000).unwrap();
      run_state().engine.set(Engine::Running);
      assert_eq!(panel_view(&[]).subtitle, "🔒 signups in ~1m");
      sign_in(None);
   }

   #[test]
   fn completion_requires_terminal_work_not_reward_claims() {
      let mut tasks = vec![item("Done", quest::Kind::Video, true)];
      assert!(!queue_finished(&[]));
      assert!(queue_finished(&tasks));
      tasks[0].claimed = true;
      assert!(queue_finished(&tasks));
      tasks.push(pending("Waiting", quest::Kind::Game, 60, false));
      assert!(!queue_finished(&tasks));
      run_state().set_paused(vec!["waiting".to_owned()]);
      assert!(!queue_finished(&tasks));
   }

   #[test]
   fn quests_completed_before_the_run_do_not_count() {
      run_state().engine.set(Engine::Running);
      let old = Active { earlier: true, ..item("Old", quest::Kind::Video, true) };
      assert!(queue_finished(std::slice::from_ref(&old)));
      assert!(panel_view(std::slice::from_ref(&old)).progress.is_none());
      let tasks = [old, pending("New", quest::Kind::Video, 120, true)];
      DETAILS.set(true);
      let bar = panel_view(&tasks).progress.unwrap();
      assert_eq!((bar.start.as_str(), bar.value), ("0/1", 0.0));
   }

   #[test]
   fn utc_expiry_parser_handles_leap_days_and_fractional_seconds() {
      assert_eq!(quest::expiry_ms("1970-01-01T00:00:00Z"), Some(0));
      assert_eq!(quest::expiry_ms("2000-02-29T12:34:56.789+00:00"), Some(951827696789));
      assert_eq!(quest::expiry_ms("2026-02-29T00:00:00Z"), None);
      assert_eq!(quest::expiry_ms("2026-12-17T25:00:00Z"), None);
      assert_eq!(quest::expiry_ms("2026-12-17T00:00:00+02:00"), Some(1_797_458_400_000));
   }

   #[test]
   fn failed_quest_is_not_completed_in_panel() {
      run_state().set_queue(vec![item("failed video", quest::Kind::Video, false)]);
      run_state().set_paused(Vec::new());
      let panel = run_state().queue(|items| panel_view(items));
      let progress = panel.progress.unwrap();
      assert_eq!(progress.start, "0/1 · 1 failed");
      assert_eq!(progress.value, 0.0, "a failed quest must not fill the completion bar");
      assert_eq!(panel.title, "stopped");
   }

   #[test]
   fn a_running_queue_with_no_rows_says_why_and_offers_no_row_toggle() {
      run_state().engine.set(Engine::Running);
      run_state().scan.set(Scan::Idle);
      let waiting = panel_view(&[]);
      assert_eq!(waiting.title, "scanning…");
      run_state().last_scan.set(now());
      let empty = panel_view(&[]);
      assert_eq!(empty.title, "no quests · checking again");
      assert_eq!(empty.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["pause"]);
   }

   fn badge_view(state: badge::State) -> badge::Snapshot {
      badge::Snapshot {
         state, number: 50, total: 100, failed: 0, advice: None, error: None,
         eta_seconds: (state == badge::State::Running).then_some(5_900), progress: 0.5,
      }
   }

   #[test]
   fn badge_card_shows_progress_and_the_controls_for_its_state() {
      for (state, title, end, buttons) in [
         (badge::State::Running, "badge · running", "~1h 39m", vec!["pause"]),
         (badge::State::Paused, "badge · paused", "", vec!["stop", "resume"]),
         (badge::State::Completed, "badge · completed", "", vec!["close"]),
      ] {
         let panel = badge_panel(&badge_view(state));
         assert_eq!(panel.title, title);
         assert_eq!(panel.subtitle, "");
         let bar = panel.progress.unwrap();
         assert_eq!((bar.start.as_str(), bar.end.as_str()), ("50/100", end));
         assert_eq!(panel.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), buttons);
      }
   }

   #[test]
   fn badge_failure_shows_the_count_and_actionable_advice() {
      let mut view = badge_view(badge::State::Failed);
      view.failed = 50;
      view.advice = Some("Check Discord connection and retry the badge");
      let panel = badge_panel(&view);
      assert_eq!(panel.progress.unwrap().start, "50/100 · 50 failed");
      assert_eq!(panel.subtitle, "Check Discord connection and retry the badge");
   }

   #[test]
   fn panel_progress_tracks_partial_work() {
      let mut task = pending("partial video", quest::Kind::Video, 120, true);
      task.progress = 60;
      let panel = panel_view(&[task]);
      assert_eq!(panel.progress.unwrap().value, 0.5);
   }

   #[test]
   fn unsupported_quests_are_counted_by_exact_task_key() {
      let unsupported = |id, key: &str, kind, completed| Active {
         key: key.to_owned(),
         ..item(id, kind, completed)
      };
      run_state().set_queue(vec![
         item("completed video", quest::Kind::Video, true),
         unsupported("first game", "PLAY_ON_DESKTOP", quest::Kind::Game, true),
         unsupported("second game", "PLAY_ON_DESKTOP", quest::Kind::Game, true),
         unsupported("console", "PLAY_ON_CONSOLE", quest::Kind::Unsupported, false),
         unsupported("stream", "STREAM_ON_DESKTOP", quest::Kind::Stream, false),
         unsupported("unknown", "UNKNOWN_TASK", quest::Kind::Unsupported, false),
         unsupported("completed game", "PLAY_ON_DESKTOP", quest::Kind::Game, true),
      ]);
      run_state().set_paused(Vec::new());
      let panel = run_state().queue(|items| panel_view(items));
      run_state().engine.set(Engine::Finished);
      assert_eq!(run_state().queue(|items| panel_view(items)).title, "completed");
      assert!(!panel.subtitle.contains("unsupported"));
      let status = status_text();
      for key in ["PLAY_ON_CONSOLE", "STREAM_ON_DESKTOP", "UNKNOWN_TASK"] {
         assert!(status.contains(key));
      }
      assert_eq!(panel.progress.unwrap().value, 1.0);
   }
}

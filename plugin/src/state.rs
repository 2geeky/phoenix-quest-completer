use crate::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Engine {
   #[default]
   Stopped,
   Running,
   Finished,
   Paused(u64),
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Scan {
   #[default]
   Idle,
   Busy,
   Failed,
}

#[derive(Clone)]
pub(crate) struct Active {
   pub(crate) id:          String,
   pub(crate) name:        String,
   pub(crate) key:         String,
   pub(crate) target:      i64,
   pub(crate) app_id:      Option<String>,
   pub(crate) kind:        quest::Kind,
   /// Whether this quest holds a lane slot for its whole run, as upstream's
   /// scheduler lanes do. A per-quest pause releases the slot. Queue pause retains it.
   pub(crate) started:     bool,
   /// Whether this slot has an accepted desktop-play beat. The opening beat only
   /// starts Discord's clock, so it cannot be expected to add progress.
   pub(crate) opened:      bool,
   pub(crate) progress:    i64,
   pub(crate) next_due:    u64,
   pub(crate) last_post:   u64,
   pub(crate) video_suspended_at: Option<u64>,
   pub(crate) failures:    u32,
   /// When Discord last credited this quest in the run.
   pub(crate) credited_at: Option<u64>,
   pub(crate) done:        bool,
   pub(crate) completed:   bool,
   /// The final write is out and no scan has reported the completion: the
   /// task is done, but neither completed nor failed.
   pub(crate) unconfirmed: bool,
   /// Whether this run already authorized the quest's application, or tried to.
   pub(crate) bypass_tried: bool,
   /// Completed before this run first saw it: claimable, but not this run's work.
   pub(crate) earlier:     bool,
   pub(crate) claimed:     bool,
   /// Whether the one automatic claim attempt already settled.
   pub(crate) claim_attempted: bool,
   pub(crate) orbs:        quest::Orbs,
   pub(crate) sealed:      Option<String>,
   pub(crate) expires:     Option<u64>,
   pub(crate) note:        String,
   /// Why the latest accepted list allows no write for this row.
   pub(crate) withheld:    Option<&'static str>,
}

impl Active {
   pub(crate) fn video_timestamp(&self, stamp: u64) -> f64 {
      (self.progress as f64 + (stamp.saturating_sub(self.last_post) as f64) / 1000.0)
         .min(self.target as f64)
   }

   /// Takes Discord's credit. A video counts on from it only when it is above
   /// the position already reached, so its timestamps never go back.
   pub(crate) fn credit(&mut self, value: i64, stamp: u64) {
      if value <= self.progress { return; }
      if self.kind == quest::Kind::Video {
         let at = self.video_suspended_at.unwrap_or(stamp);
         let position = self.progress.saturating_mul(1_000)
            .saturating_add_unsigned(at.saturating_sub(self.last_post));
         let ahead = position.saturating_sub(value.saturating_mul(1_000)).max(0).unsigned_abs();
         self.last_post = at.saturating_sub(ahead);
      } else {
         self.last_post = stamp;
      }
      self.progress = value;
      self.credited_at = Some(stamp);
   }

   /// What holds the lane slot: the game for desktop play, so quests of one game
   /// share a session, and the quest itself for everything else.
   pub(crate) fn session(&self) -> &str {
      match &self.app_id {
         Some(app) if self.kind == quest::Kind::Game => app,
         _ => &self.id,
      }
   }

   pub(crate) fn start_slot(&mut self, stamp: u64) {
      if self.kind == quest::Kind::Video {
         self.last_post = match self.video_suspended_at.take() {
            Some(since) => self.last_post.saturating_add(stamp.saturating_sub(since)),
            None => stamp,
         };
      }
      self.started = true;
   }

   pub(crate) fn pause_slot(&mut self, stamp: u64) {
      if self.started && self.kind == quest::Kind::Video {
         self.video_suspended_at = Some(stamp);
      }
      self.started = false;
      self.opened = false;
   }

   /// Records Discord's own report that the quest is completed.
   pub(crate) fn confirm(&mut self) {
      if !self.completed && !is_unsupported(self.kind) {
         self.note = if self.claim_attempted && !self.claimed {
            "a claim was already sent for this quest and is not repeated"
         } else {
            "completed"
         }.to_owned();
      }
      self.done = true;
      self.completed = true;
      self.unconfirmed = false;
   }

   /// Whether both rows ask for the same work. A name or a reward can change,
   /// these cannot.
   pub(crate) fn same_task(&self, other: &Self) -> bool {
      self.id == other.id && self.key == other.key && self.kind == other.kind
         && self.target == other.target && self.app_id == other.app_id
   }

   /// Whether a write may be made for this row: the latest list, the pause
   /// filters and the settings all still allow it.
   pub(crate) fn eligible(&self) -> bool {
      self.withheld.is_none() && !paused(&self.id, &self.name)
         && !(Options::load().orb_quests_only && !self.orbs.any())
   }

   /// Whether task progress may be sent for this row.
   pub(crate) fn workable(&self, stamp: u64) -> bool {
      !self.done && !is_unsupported(self.kind) && !expired(self, stamp) && self.eligible()
   }

   pub(crate) fn preserve_slot_state(&mut self, current: &Self) {
      if !self.same_task(current) { return; }
      self.started = current.started;
      self.opened = current.opened;
      self.bypass_tried = current.bypass_tried;
      self.video_suspended_at = current.video_suspended_at;
      // The video anchor is the queue's; this row only adds the scan's credit.
      let credit = self.progress;
      self.progress = current.progress;
      self.last_post = current.last_post;
      self.credit(credit, now());
   }
}

/// What the last accepted scan left open, so the run cannot end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Held {
   #[default]
   Nothing,
   /// A signup waits out its cooldown.
   Signup,
   /// An unclaimed quest matches a pause filter.
   Filter,
}

/// Everything one queue run owns. Each thread of the plugin, and each test, has
/// one. Borrows end inside the accessors, so none can be held across an await.
#[derive(Default)]
pub(crate) struct RunState {
   pub(crate) held:         Cell<Held>,
   /// `autoStart` is on and still waits for the first signed-in user.
   pub(crate) auto_start:   Cell<bool>,
   /// The run whose stream key lookup is in flight.
   pub(crate) walking:      Cell<Option<u64>>,
   /// The last confirmed account. It owns everything here that an account set.
   pub(crate) account:      Cell<Option<u64>>,
   pub(crate) engine:       Cell<Engine>,
   /// Counts the pauses and stops.
   generation:              Cell<u64>,
   /// Counts the stops and new runs, not the pauses.
   run:                     Cell<u64>,
   /// The generation of the last tick. Only the engine loop can begin a tick, so
   /// a quick resume never reactivates a request left over from the previous one.
   ticking:                 Cell<u64>,
   queue:                   RefCell<Vec<Active>>,
   /// Name or ID filters of the quests the user paused.
   paused:                  RefCell<Vec<String>>,
   skipped:                 RefCell<Vec<String>>,
   /// Unfinished rows that left the queue in this run, so that one that returns
   /// goes on from where it was.
   departed:                RefCell<Vec<Active>>,
   stream_key:              RefCell<Option<Result<String, quest::ReadError>>>,
   pub(crate) scan:         Cell<Scan>,
   /// Quest list reads that failed in a row. A rate limit is not one.
   pub(crate) scan_failures: Cell<u32>,
   /// The last list read was not accepted, so claims and jobs wait. Unlike
   /// `scan`, a pause or the next read leaves it alone.
   pub(crate) list_rejected: Cell<bool>,
   /// Why Discord ended the last run, for the status command.
   /// Why this run signs up no more quests.
   pub(crate) signups_stopped: Cell<Option<&'static str>>,
   pub(crate) halted:       Cell<Option<&'static str>>,
   pub(crate) last_scan:    Cell<u64>,
   pub(crate) initial_starts: Cell<[(usize, u64); 2]>,
   /// This run only reads the quest list.
   pub(crate) watching:     Cell<bool>,
   /// The quests a view-only run last read.
   pub(crate) watched:      RefCell<Vec<quest::Quest>>,
   /// What a view-only run has already announced, by quest id.
   pub(crate) told:         RefCell<Vec<(String, watch::Notice)>>,
}

thread_local! {
   static RUN_STATE: &'static RunState = Box::leak(Box::default());
}

pub(crate) fn run_state() -> &'static RunState {
   RUN_STATE.with(|state| *state)
}

impl RunState {
   pub(crate) fn queue<R>(&self, read: impl FnOnce(&Vec<Active>) -> R) -> R {
      read(&self.queue.borrow())
   }

   pub(crate) fn queue_mut<R>(&self, change: impl FnOnce(&mut Vec<Active>) -> R) -> R {
      change(&mut self.queue.borrow_mut())
   }

   pub(crate) fn set_queue(&self, queue: Vec<Active>) {
      self.queue.replace(queue);
   }

   pub(crate) fn paused<R>(&self, read: impl FnOnce(&Vec<String>) -> R) -> R {
      read(&self.paused.borrow())
   }

   pub(crate) fn paused_mut<R>(&self, change: impl FnOnce(&mut Vec<String>) -> R) -> R {
      change(&mut self.paused.borrow_mut())
   }

   pub(crate) fn set_paused(&self, filters: Vec<String>) {
      self.paused.replace(filters);
   }

   pub(crate) fn skipped<R>(&self, read: impl FnOnce(&Vec<String>) -> R) -> R {
      read(&self.skipped.borrow())
   }

   pub(crate) fn skip(&self, id: String) {
      self.skipped.borrow_mut().push(id);
   }

   /// Keeps a row that the list no longer allows, as one released from its slot.
   pub(crate) fn depart(&self, mut row: Active, stamp: u64) {
      row.pause_slot(stamp);
      let mut departed = self.departed.borrow_mut();
      departed.retain(|kept| kept.id != row.id);
      departed.push(row);
   }

   /// What the run knew of a quest when it left the queue.
   pub(crate) fn recall(&self, id: &str) -> Option<Active> {
      let mut departed = self.departed.borrow_mut();
      let at = departed.iter().position(|kept| kept.id == id)?;
      Some(departed.remove(at))
   }

   pub(crate) fn set_skipped(&self, ids: Vec<String>) {
      self.skipped.replace(ids);
   }

   /// The key, or the finding that there is no channel to build one from.
   pub(crate) fn stream_key(&self) -> Option<Result<String, quest::ReadError>> {
      self.stream_key.borrow().clone()
   }

   pub(crate) fn set_stream_key(&self, key: Option<Result<String, quest::ReadError>>) {
      self.stream_key.replace(key);
   }

   pub(crate) fn run(&self) -> u64 {
      self.run.get()
   }

   /// Whether the current tick may still send.
   pub(crate) fn tick_active(&self) -> bool {
      current_user().is_some() && self.tick_current()
   }

   /// Whether the current tick may still record an answer. A missing account
   /// keeps the run, so only another account stops this.
   pub(crate) fn tick_current(&self) -> bool {
      self.engine.get() == Engine::Running
         && self.ticking.get() == self.generation.get()
         && self.account.get().is_some_and(|owner| current_user().is_none_or(|user| user == owner))
   }

   pub(crate) fn begin_tick(&self) {
      self.ticking.set(self.generation.get());
   }

   /// Starts or resumes. Returns whether a new run began, or `None` when the
   /// queue already runs.
   pub(crate) fn start(&self, stamp: u64) -> Option<bool> {
      let previous = self.engine.replace(Engine::Running);
      match previous {
         Engine::Running => return None,
         Engine::Paused(since) => {
            self.resume(stamp.saturating_sub(since));
            return Some(false);
         },
         // A new run starts from the server's current uncompleted quests.
         // Terminal entries from the previous run must not inflate its count.
         // Neither does what else it learnt: skipped signups and the stream key.
         // Pause filters are the user's and stay.
         Engine::Finished => {
            self.set_queue(Vec::new());
            self.set_skipped(Vec::new());
            self.departed.borrow_mut().clear();
            self.set_stream_key(None);
         },
         Engine::Stopped => {},
      }
      self.run.set(self.run.get() + 1);
      self.scan_failures.set(0);
      self.list_rejected.set(false);
      self.halted.set(None);
      self.signups_stopped.set(None);
      self.held.set(Held::Nothing);
      self.initial_starts.set([(0, 0); 2]);
      self.last_scan.set(0);
      Some(true)
   }

   /// Moves every deadline by the paused time.
   fn resume(&self, elapsed: u64) {
      let mut lanes = self.initial_starts.get();
      for (count, due) in &mut lanes { if *count > 0 { *due = due.saturating_add(elapsed); } }
      self.initial_starts.set(lanes);
      self.queue_mut(|items| {
         for item in items {
            // Paused time earns no video progress.
            if item.video_suspended_at.is_none() {
               item.last_post = item.last_post.saturating_add(elapsed);
            }
            item.next_due = item.next_due.saturating_add(elapsed);
            item.opened = false;
         }
      });
   }

   /// Pauses a running queue. Returns whether it did.
   pub(crate) fn pause(&self, stamp: u64) -> bool {
      if self.engine.get() != Engine::Running { return false; }
      self.engine.set(Engine::Paused(stamp));
      self.generation.set(self.generation.get() + 1);
      // A read in flight is abandoned; an earlier failure still stands.
      if matches!(self.scan.get(), Scan::Busy) {
         self.scan.set(if self.list_rejected.get() { Scan::Failed } else { Scan::Idle });
      }
      true
   }

   /// Ends the run and forgets everything but the account.
   pub(crate) fn stop(&self) {
      self.engine.set(Engine::Stopped);
      self.generation.set(self.generation.get() + 1);
      self.run.set(self.run.get() + 1);
      self.set_queue(Vec::new());
      self.set_paused(Vec::new());
      self.set_skipped(Vec::new());
      self.departed.borrow_mut().clear();
      self.set_stream_key(None);
      self.scan.set(Scan::Idle);
      self.held.set(Held::Nothing);
      self.scan_failures.set(0);
      self.list_rejected.set(false);
      self.halted.set(None);
      self.signups_stopped.set(None);
      self.last_scan.set(0);
      self.initial_starts.set([(0, 0); 2]);
      self.watching.set(false);
      self.watched.take();
      self.told.take();
   }

   /// Records the account. Returns whether it replaced a different one; a
   /// delayed startup notification can name the account already in use.
   pub(crate) fn account_switched(&self, user: u64) -> bool {
      self.account.replace(Some(user)).is_some_and(|previous| previous != user)
   }
}

thread_local! {
   pub(crate) static DETAILS: Cell<bool> = const { Cell::new(false) };
   pub(crate) static RANDOM_STATE: Cell<u64> = const { Cell::new(0) };
   pub(crate) static COMMAND: RefCell<Option<Vec<Command>>> = const { RefCell::new(None) };
   /// The status card next to the account controls, present for the plugin's lifetime.
   pub(crate) static PANEL: RefCell<Option<UserPanel>> = const { RefCell::new(None) };
   /// Until when the debug preview keeps the card up, in epoch milliseconds.
   pub(crate) static PREVIEW_UNTIL: Cell<u64> = const { Cell::new(0) };
   /// Whether the card is currently on screen, so idle ticks skip the host.
   pub(crate) static PANEL_SHOWN: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn paused(id: &str, name: &str) -> bool {
   run_state().paused(|paused| {
      paused.iter().any(|item| {
         item == id || name.to_lowercase().contains(&item.to_lowercase())
      })
   })
}

pub(crate) fn pause_slot_stamp() -> u64 {
   match run_state().engine.get() { Engine::Paused(since) => since, _ => now() }
}

pub(crate) fn skipped(id: &str) -> bool {
   run_state().skipped(|skipped| skipped.iter().any(|item| item == id))
}

/// The card only counts failures, so the reason goes to a banner and the log.
fn report_failure(name: &str, note: &str) {
   // Logs name no quest.
   log(Level::Warn, &format!("a quest failed: {note}"));
   alert(&format!("{name} failed"), note);
}

/// An error banner that stays until the user closes it.
pub(crate) fn alert(title: &str, body: &str) {
   notify(title, Some(body), true);
}

pub(crate) fn store(active: Active) {
   if !tick_active() { return; }
   let failed = run_state().queue_mut(|active_list| {
      if let Some(slot) = active_list.iter_mut().find(|item| item.id == active.id) {
         // A stale response must not reclaim a slot released by a quest filter.
         let started = slot.started;
         let failed = (active.done && !active.completed && !slot.done)
            .then(|| (active.name.clone(), active.note.clone()));
         *slot = active;
         slot.started = started;
         return failed;
      }
      None
   });
   if let Some((name, note)) = failed { report_failure(&name, &note); }
}

pub(crate) fn done(id: &str, note: &str, completed: bool) {
   if !run_state().tick_current() { return; }
   let mut newly_failed = false;
   let mut failed_name = String::new();
   run_state().queue_mut(|active_list| {
      if let Some(active) = active_list.iter_mut().find(|item| item.id == id) {
         newly_failed = !completed && !active.done;
         active.done = true;
         active.completed |= completed;
         active.note = note.to_owned();
         if newly_failed { failed_name = active.name.clone(); }
      }
   });
   if newly_failed { report_failure(&failed_name, note); }
}

pub(crate) fn running() -> bool {
   run_state().engine.get() == Engine::Running
}

pub(crate) fn tick_active() -> bool {
   run_state().tick_active()
}

pub(crate) fn is_unsupported(kind: quest::Kind) -> bool {
   matches!(kind, quest::Kind::Stream | quest::Kind::Unsupported)
}

#[cfg(test)]
mod tests {
   use crate::{Engine, done, fixtures::item, host, on_account_switched, quest, run_state, start, stop, store};

   fn queued() -> crate::Active {
      run_state().queue(|items| items[0].clone())
   }

   fn run_with_one_quest() {
      host::with(|h| h.user = Some(11));
      start();
      run_state().set_queue(vec![item("q", quest::Kind::Video)]);
      run_state().begin_tick();
   }

   #[test]
   fn every_transition_from_every_engine_state() {
      use Engine::{Finished, Paused, Running, Stopped};
      for (from, started, paused) in [
         (Stopped, Some(true), false),
         (Running, None, true),
         (Paused(1), Some(false), false),
         (Finished, Some(true), false),
      ] {
         let state = run_state();
         state.engine.set(from);
         assert!(state.start(10) == started);
         assert!(state.engine.get() == Running);

         state.engine.set(from);
         assert_eq!(state.pause(10), paused);
         assert!(state.engine.get() == if paused { Paused(10) } else { from });

         state.engine.set(from);
         state.stop();
         assert!(state.engine.get() == Stopped);
      }
   }

   #[test]
   fn only_a_new_run_drops_the_finished_queue() {
      for (from, kept) in [(Engine::Paused(1), 1), (Engine::Finished, 0)] {
         run_state().engine.set(from);
         run_state().set_queue(vec![item("q", quest::Kind::Video)]);
         run_state().start(10);
         assert_eq!(run_state().queue(Vec::len), kept);
      }
   }

   #[test]
   fn resume_moves_deadlines_by_the_paused_time() {
      let state = run_state();
      state.engine.set(Engine::Paused(100));
      state.initial_starts.set([(1, 500), (0, 700)]);
      let mut video = item("q", quest::Kind::Video);
      video.next_due = 200;
      state.set_queue(vec![video]);
      state.start(400);
      assert_eq!(state.initial_starts.get(), [(1, 800), (0, 700)]);
      assert_eq!((queued().next_due, queued().last_post), (500, 1_300));
   }

   #[test]
   fn only_a_different_account_counts_as_a_switch() {
      let state = run_state();
      assert!(!state.account_switched(11));
      assert!(!state.account_switched(11));
      assert!(state.account_switched(12));
   }

   #[test]
   fn results_of_a_tick_from_before_a_pause_and_resume_are_dropped() {
      run_with_one_quest();
      let stale = queued();
      crate::pause_queue();
      start();
      let mut late = stale;
      late.progress = 30;
      store(late);
      done("q", "late", true);
      assert!(queued().progress == 0 && !queued().done);
      run_state().begin_tick();
      done("q", "fresh", true);
      assert!(queued().done);
   }

   #[test]
   fn results_of_a_tick_from_before_a_restart_are_dropped() {
      run_with_one_quest();
      stop();
      start();
      run_state().set_queue(vec![item("q", quest::Kind::Video)]);
      done("q", "late", true);
      assert!(!queued().done);
   }

   #[test]
   fn results_of_a_tick_from_before_an_account_switch_are_dropped() {
      run_with_one_quest();
      on_account_switched(12);
      assert!(run_state().queue(Vec::is_empty));
      start();
      run_state().set_queue(vec![item("q", quest::Kind::Video)]);
      done("q", "late", true);
      assert!(!queued().done);
   }
}

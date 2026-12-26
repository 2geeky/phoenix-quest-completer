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
   pub(crate) done:        bool,
   pub(crate) completed:   bool,
   /// Completed before this run first saw it: claimable, but not this run's work.
   pub(crate) earlier:     bool,
   pub(crate) claimed:     bool,
   /// Whether the one automatic claim attempt already settled.
   pub(crate) claim_attempted: bool,
   pub(crate) orbs:        quest::Orbs,
   pub(crate) sealed:      Option<String>,
   pub(crate) expires:     Option<u64>,
   pub(crate) bypass_tried: bool,
   pub(crate) note:        String,
}

impl Active {
   pub(crate) fn video_timestamp(&self, stamp: u64) -> f64 {
      (self.progress as f64 + (stamp.saturating_sub(self.last_post) as f64) / 1000.0)
         .min(self.target as f64)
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

   pub(crate) fn preserve_slot_state(&mut self, current: &Self) {
      self.started = current.started;
      self.opened = current.opened;
      self.video_suspended_at = current.video_suspended_at;
      if current.video_suspended_at.is_some() { self.last_post = current.last_post; }
   }
}

/// Everything one queue run owns. Each thread of the plugin, and each test, has
/// one. Borrows end inside the accessors, so none can be held across an await.
#[derive(Default)]
pub(crate) struct RunState {
   pub(crate) account:      Cell<Option<u64>>,
   pub(crate) engine:       Cell<Engine>,
   /// Counts the pauses and stops.
   generation:              Cell<u64>,
   /// The generation of the last tick. Only the engine loop can begin a tick, so
   /// a quick resume never reactivates a request left over from the previous one.
   ticking:                 Cell<u64>,
   queue:                   RefCell<Vec<Active>>,
   /// Name or ID filters of the quests the user paused.
   paused:                  RefCell<Vec<String>>,
   skipped:                 RefCell<Vec<String>>,
   stream_key:              RefCell<Option<Result<String, String>>>,
   pub(crate) scan:         Cell<Scan>,
   pub(crate) last_scan:    Cell<u64>,
   pub(crate) initial_starts: Cell<[(usize, u64); 2]>,
   /// Expiry for the short achievement-bypass hint in the progress bar.
   pub(crate) bypass_hint_until: Cell<u64>,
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

   pub(crate) fn set_skipped(&self, ids: Vec<String>) {
      self.skipped.replace(ids);
   }

   /// The key, or the finding that there is no channel to build one from.
   pub(crate) fn stream_key(&self) -> Option<Result<String, String>> {
      self.stream_key.borrow().clone()
   }

   pub(crate) fn set_stream_key(&self, key: Option<Result<String, String>>) {
      self.stream_key.replace(key);
   }

   pub(crate) fn tick_active(&self) -> bool {
      self.engine.get() == Engine::Running && self.ticking.get() == self.generation.get()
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
         Engine::Finished => self.set_queue(Vec::new()),
         Engine::Stopped => {},
      }
      self.initial_starts.set([(0, 0); 2]);
      self.last_scan.set(0);
      self.bypass_hint_until.set(0);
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
      self.scan.set(Scan::Idle);
      true
   }

   /// Ends the run and forgets everything but the account.
   pub(crate) fn stop(&self) {
      self.engine.set(Engine::Stopped);
      self.generation.set(self.generation.get() + 1);
      self.set_queue(Vec::new());
      self.set_paused(Vec::new());
      self.set_skipped(Vec::new());
      self.set_stream_key(None);
      self.scan.set(Scan::Idle);
      self.last_scan.set(0);
      self.initial_starts.set([(0, 0); 2]);
      self.bypass_hint_until.set(0);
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

pub(crate) fn store(active: Active) {
   if !tick_active() { return; }
   let (completed, failed) = run_state().queue_mut(|active_list| {
      if let Some(slot) = active_list.iter_mut().find(|item| item.id == active.id) {
         // A stale response must not reclaim a slot released by a quest filter.
         let started = slot.started;
         let completed = (active.completed && !slot.completed).then(|| active.id.clone());
         let failed = (active.done && !active.completed && !slot.done)
            .then(|| format!("{} failed: {}", active.name, active.note));
         *slot = active;
         slot.started = started;
         return (completed, failed);
      }
      (None, None)
   });
   if let Some(id) = completed { sessions::completed(&id); }
   if let Some(reason) = failed {
      // The panel only counts failures, so the log is where the reason lives.
      log(Level::Warn, &reason);
      sessions::failed();
   }
}

pub(crate) fn done(id: &str, note: &str, completed: bool) {
   if !tick_active() { return; }
   let mut newly_failed = false;
   let mut failed_name = String::new();
   let newly_completed = run_state().queue_mut(|active_list| {
      if let Some(active) = active_list.iter_mut().find(|item| item.id == id) {
         let newly_completed = completed && !active.completed;
         newly_failed = !completed && !active.done;
         active.done = true;
         active.completed |= completed;
         active.note = note.to_owned();
         if newly_failed { failed_name = active.name.clone(); }
         return newly_completed;
      }
      false
   });
   if newly_completed { sessions::completed(id); }
   if newly_failed {
      log(Level::Warn, &format!("{failed_name} failed: {note}"));
      if note.contains("turn off achievement bypass") {
         run_state().bypass_hint_until.set(now().saturating_add(BYPASS_HINT_MS));
      }
      sessions::failed();
   }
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

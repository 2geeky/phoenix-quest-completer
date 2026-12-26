use crate::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Engine {
   Stopped,
   Running,
   Finished,
   Paused(u64),
}

#[derive(Clone, Copy)]
pub(crate) enum Scan {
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

thread_local! {
   pub(crate) static ACCOUNT: Cell<Option<u64>> = const { Cell::new(None) };
   pub(crate) static ENGINE: Cell<Engine> = const { Cell::new(Engine::Stopped) };
   // Only the deferred engine loop can begin a tick. A quick resume must
   // never reactivate a request left over from the previous tick.
   pub(crate) static CANCELLED: Cell<bool> = const { Cell::new(false) };
   pub(crate) static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
   pub(crate) static PAUSED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   pub(crate) static SKIPPED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   pub(crate) static STREAM_KEY: RefCell<Option<String>> = const { RefCell::new(None) };
   pub(crate) static DETAILS: Cell<bool> = const { Cell::new(false) };
   pub(crate) static SCAN: Cell<Scan> = const { Cell::new(Scan::Idle) };
   pub(crate) static LAST_SCAN: Cell<u64> = const { Cell::new(0) };
   pub(crate) static INITIAL_STARTS: Cell<[(usize, u64); 2]> = const { Cell::new([(0, 0); 2]) };
   pub(crate) static RANDOM_STATE: Cell<u64> = const { Cell::new(0) };
   /// Expiry for the short achievement-bypass hint in the progress bar.
   pub(crate) static BYPASS_HINT_UNTIL: Cell<u64> = const { Cell::new(0) };
   pub(crate) static COMMAND: RefCell<Option<Vec<Command>>> = const { RefCell::new(None) };
   /// The status card next to the account controls, present for the plugin's lifetime.
   pub(crate) static PANEL: RefCell<Option<UserPanel>> = const { RefCell::new(None) };
   /// Until when the debug preview keeps the card up, in epoch milliseconds.
   pub(crate) static PREVIEW_UNTIL: Cell<u64> = const { Cell::new(0) };
   /// Whether the card is currently on screen, so idle ticks skip the host.
   pub(crate) static PANEL_SHOWN: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn paused(id: &str, name: &str) -> bool {
   PAUSED.with_borrow(|paused| {
      paused.iter().any(|item| {
         item == id || name.to_lowercase().contains(&item.to_lowercase())
      })
   })
}

pub(crate) fn pause_slot_stamp() -> u64 {
   match ENGINE.get() { Engine::Paused(since) => since, _ => now() }
}

pub(crate) fn skipped(id: &str) -> bool {
   SKIPPED.with_borrow(|skipped| skipped.iter().any(|item| item == id))
}

pub(crate) fn store(active: Active) {
   if !tick_active() { return; }
   let (completed, failed) = ACTIVE.with_borrow_mut(|active_list| {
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
   let newly_completed = ACTIVE.with_borrow_mut(|active_list| {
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
         BYPASS_HINT_UNTIL.set(now().saturating_add(BYPASS_HINT_MS));
      }
      sessions::failed();
   }
}

pub(crate) fn running() -> bool {
   ENGINE.get() == Engine::Running
}

pub(crate) fn tick_active() -> bool {
   running() && !CANCELLED.get()
}

pub(crate) fn is_unsupported(kind: quest::Kind) -> bool {
   matches!(kind, quest::Kind::Stream | quest::Kind::Unsupported)
}

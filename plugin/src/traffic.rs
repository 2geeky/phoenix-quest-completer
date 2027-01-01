//! Paced Discord writes with one attempt per operation.

use std::{
   cell::{Cell, RefCell},
   collections::BTreeMap,
   fmt,
};

use crate::host::{
   discord::{self, Response},
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   runtime::{
      now,
      sleep,
   },
   json::Value,
};
use crate::{cooldown, host::log::Level, log, run_state};

const PACE_MS: u64 = 1_200;
/// Badge batches are spaced closer than the quest writes.
pub const SCIENCE_PACE_MS: u64 = 300;
const PACE_JITTER_MS: u64 = 600;
/// A malformed rate-limit body still gets a conservative pause.
const DEFAULT_COOLDOWN_MS: u64 = 60_000;
/// Told wherever a limit on every route that never ends is the reason.
pub const ENDLESS: &str = "Discord sent a rate limit with no reachable end.";
/// Why a request has no answer to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
   /// Its lease or its caller's check ended: nothing was sent, or the answer
   /// to a read came after its run and was dropped.
   Cancelled,
   /// Not sent: Discord has suspended quests on the account.
   Restricted,
   /// Discord answered 401.
   SignedOut,
   /// A rate limit, until this epoch millisecond.
   Limited(u64),
   /// The transport failed. A write may or may not have been accepted.
   Lost,
}

impl fmt::Display for Error {
   fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
      match *self {
         Self::Cancelled => out.write_str("the request was cancelled before its result could be used"),
         Self::Restricted => out.write_str("Discord has suspended quests on this account"),
         Self::SignedOut => out.write_str("Discord rejected the session (HTTP 401)"),
         Self::Limited(u64::MAX) => out.write_str(ENDLESS),
         Self::Limited(until) => write!(
            out,
            "Discord rate limit: try again in {}s",
            until.saturating_sub(now()).div_ceil(1_000)
         ),
         Self::Lost => out.write_str("the request got no answer from Discord"),
      }
   }
}

/// The account and run a request belongs to. A pause keeps the run; a stop or a
/// new run ends it, and what a late response would change is then left alone.
#[derive(Clone, Copy)]
pub struct Lease {
   account: u64,
   run:     u64,
}

impl Lease {
   pub fn current() -> Option<Self> {
      let account = crate::host::runtime::current_user()?;
      Some(Self { account, run: run_state().run() })
   }

   pub fn account(self) -> u64 {
      self.account
   }

   /// Whether a request may be sent under this lease.
   pub fn valid(self) -> bool {
      crate::host::runtime::current_user() == Some(self.account) && self.holds()
   }

   /// Whether the answer to a sent request still belongs here. An account that
   /// is missing for a moment keeps the run, so only a new run or another
   /// account ends it.
   pub fn holds(self) -> bool {
      crate::host::runtime::current_user().is_none_or(|user| user == self.account)
         && run_state().run() == self.run
   }
}

thread_local! {
   /// The earliest epoch millisecond the next request may start. A caller
   /// reserves a slot before sleeping, so concurrent quests stay spaced
   /// instead of waking together and bursting.
   static NEXT: Cell<u64> = const { Cell::new(0) };
   /// A 429 pauses requests that already reserved a slot as well as new ones.
   static BLOCKED_UNTIL: Cell<u64> = const { Cell::new(0) };
   /// What is known of each account's quest restrictions, read from storage once.
   static RESTRICTIONS: RefCell<BTreeMap<u64, Restriction>> = const { RefCell::new(BTreeMap::new()) };
}

#[derive(Clone, Copy, Default)]
struct Restriction {
   until: u64,
   /// Discord restricted this account at some point. This never clears.
   seen:  bool,
}

fn restriction_key(account: u64) -> String {
   format!("quests-suspended-until:{account}")
}

fn restriction(account: u64) -> Restriction {
   RESTRICTIONS.with_borrow_mut(|accounts| *accounts.entry(account).or_insert_with(|| {
      crate::host::storage::get(&restriction_key(account)).map_or_else(Restriction::default, |stored| {
         // An end that was never readable is asked for again after a reload.
         let until = stored.parse().ok().filter(|until| *until != u64::MAX).unwrap_or(0);
         Restriction { until, seen: true }
      })
   }))
}

/// Ends quest traffic for `account` until the `until` epoch millisecond.
pub fn suspend(account: u64, until: u64) {
   // A late or shorter answer never lifts a restriction.
   let until = until.max(restriction(account).until);
   RESTRICTIONS.with_borrow_mut(|accounts| accounts.insert(account, Restriction { until, seen: true }));
   if crate::host::storage::set(&restriction_key(account), &until.to_string()).is_err() {
      crate::log_info("could not save the quest suspension; it holds until the plugin reloads");
   }
}

/// Whether the signed-in account is still restricted from quests.
pub fn suspended() -> bool {
   let current = crate::host::runtime::current_user();
   current.is_some_and(|account| now() < restriction(account).until)
}

/// Whether Discord ever restricted the signed-in account from quests. Nothing
/// starts or enrolls on its own for it again, also after the restriction ends.
pub fn manual_only() -> bool {
   crate::host::runtime::current_user().is_some_and(|account| restriction(account).seen)
}

/// Checked after pacing, so a write queued before the restriction, or before view
/// only was turned on, never leaves.
fn permit(path: &str) -> Result<(), Error> {
   if path.starts_with("/quests/") && crate::watch::view_only() {
      return Err(Error::Cancelled);
   }
   if path.starts_with("/quests/") && suspended() {
      return Err(Error::Restricted);
   }
   Ok(())
}

/// `base` plus 0 to `span` milliseconds, derived from the clock so pacing never
/// needs a random source.
fn wobble(base: u64, span: u64, divisor: u64) -> u64 {
   base + now() / divisor % (span + 1)
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "positive, and the cast saturates"
)]
fn cooldown_ms(seconds: f64) -> u64 {
   if seconds > 0.0 { (seconds * 1_000.0).ceil() as u64 } else { DEFAULT_COOLDOWN_MS }
}

/// Waits for this caller's reserved slot and reserves the next one, so
/// concurrent tasks are spaced instead of waking together and bursting. Only
/// these short slots are slept; a rate limit returns at once.
async fn pace(path: &str) -> Result<(), Error> {
   ready()?;
   let scheduled = NEXT.get().max(now());
   let interval = if path == "/science" {
      SCIENCE_PACE_MS
   } else {
      wobble(PACE_MS, PACE_JITTER_MS, 7)
   };
   NEXT.set(scheduled + interval);
   let delay = scheduled.saturating_sub(now());
   if delay > 0 {
      sleep(u32::try_from(delay).unwrap_or(u32::MAX)).await;
   }
   // A 429 also holds requests that had already reserved a slot.
   ready()
}

/// How long a 429 cooldown still holds requests, in milliseconds.
pub fn blocked_ms() -> u64 {
   BLOCKED_UNTIL.get().saturating_sub(now())
}

/// Whether a limit on every route holds that has no reachable end.
pub fn endless() -> bool {
   BLOCKED_UNTIL.get() == u64::MAX
}

/// An error while a rate limit holds. Nothing waits one out inside a request.
pub fn ready() -> Result<(), Error> {
   match blocked_ms() {
      0 => Ok(()),
      ms => Err(Error::Limited(now().saturating_add(ms))),
   }
}

/// A 401 under a live lease means the session itself is over.
fn signed_in(lease: Lease, response: &Response) -> Result<(), Error> {
   if response.status != 401 {
      return Ok(());
   }
   if lease.holds() {
      crate::halt("Discord rejected the session (HTTP 401). Sign in again, then start the queue.");
   }
   Err(Error::SignedOut)
}

/// A read. It takes no pacing slot and is not sent while a rate limit holds.
pub async fn get(lease: Lease, path: String, active: impl Fn() -> bool) -> Result<Response, Error> {
   if !lease.valid() || !active() {
      return Err(Error::Cancelled);
   }
   ready()?;
   let response = discord::get(path.clone()).await;
   // An answer for an ended run reports nothing. A limit it carries still holds.
   let stale = !lease.holds();
   let response = response.map_err(|_| if stale { Error::Cancelled } else { Error::Lost })?;
   if response.status == 429 {
      let limited = limit(lease, &path, &response);
      return Err(if stale { Error::Cancelled } else { limited });
   }
   if stale && response.status == 401 {
      return Err(Error::Cancelled);
   }
   signed_in(lease, &response)?;
   Ok(response)
}

/// Writes `path` with `body` once, after pacing, and checks for cancellation
/// after the wait. HTTP statuses other than 401 and 429 come back in the
/// `Response`. Nothing is retried here, because the server may have accepted a
/// request before the response failed.
pub async fn send_once(
   lease: Lease,
   method: WriteMethod,
   path: &str,
   body: Option<String>,
   active: impl Fn() -> bool,
) -> Result<Response, Error> {
   pace(path).await?;
   if !lease.valid() || !active() {
      return Err(Error::Cancelled);
   }
   permit(path)?;
   let response = send(Write {
      method,
      path:   path.to_owned(),
      body,
   })
   .await
   .map_err(|_| Error::Lost)?;
   if response.status == 429 {
      return Err(limit(lease, path, &response));
   }
   signed_in(lease, &response)?;
   Ok(response)
}

/// Records the deadline of a 429. Enrollment has its own bucket, kept per
/// account: unless Discord calls the limit global, it must not hold claims or
/// progress for the quests already enrolled. The longest deadline wins.
fn limit(lease: Lease, path: &str, response: &Response) -> Error {
   let mut wait = Value::parse(&response.body)
      .and_then(|body| body.get("retry_after"))
      .and_then(|value| value.number())
      .map_or(DEFAULT_COOLDOWN_MS, cooldown_ms);
   // Badge batches never come back within a second of a refusal.
   if path == "/science" {
      wait = wait.max(1_000);
   }
   let until = now().saturating_add(wait);
   let enroll = path.ends_with("/enroll");
   // A deadline the clock cannot hold is not saved: it would outlast every run.
   if enroll && until < u64::MAX && let Err(error) = cooldown::record(lease.account(), until) {
      log(Level::Warn, &error);
   }
   let every_route = !enroll || global(response);
   if every_route {
      BLOCKED_UNTIL.set(BLOCKED_UNTIL.get().max(until));
   }
   // A limit with no end on every route ends the run, whichever run's answer
   // carried it. On signups alone, the scan stops them and the rest goes on.
   if every_route && until == u64::MAX {
      crate::halt(ENDLESS);
   }
   Error::Limited(until)
}

/// Whether a 429 covers every route and not only the one that was written.
fn global(response: &Response) -> bool {
   Value::parse(&response.body)
      .and_then(|body| body.get("global"))
      .and_then(|value| value.boolean())
      == Some(true)
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::host;

   /// Milliseconds a write to `next` is held after `first` is rejected for an hour.
   fn waited(first: &str, next: &str, global: bool) -> u64 {
      host::with(|host| {
         host.user = Some(7);
         host.replies = [
            (429, format!(r#"{{"retry_after":3600,"global":{global}}}"#)),
            (200, String::new()),
         ]
         .into();
      });
      let lease = Lease::current().unwrap();
      let limited = host::run(send_once(lease, WriteMethod::Post, first, None, || true));
      assert!(matches!(limited, Err(Error::Limited(_))));
      match host::run(send_once(lease, WriteMethod::Post, next, None, || true)) {
         Err(Error::Limited(until)) => until - now(),
         sent => {
            sent.unwrap();
            0
         },
      }
   }

   #[test]
   fn enrollment_limit_does_not_hold_claims_or_progress() {
      for next in ["/quests/b/claim-reward", "/quests/b/heartbeat", "/quests/b/video-progress"] {
         let wait = waited("/quests/a/enroll", next, false);
         assert!(wait < 3_000, "{next} waited {wait} ms");
      }
   }

   #[test]
   fn global_limit_on_enrollment_holds_every_write() {
      assert!(waited("/quests/a/enroll", "/quests/b/heartbeat", true) >= 3_500_000);
   }

   fn rejected(path: &str, body: &str) -> Error {
      host::with(|host| host.user = Some(7));
      limit(Lease::current().unwrap(), path, &Response { status: 429, body: body.to_owned() })
   }

   #[test]
   fn an_unusable_retry_after_waits_the_default_and_a_fraction_rounds_up() {
      for (body, wait) in [
         (r#"{"retry_after":-5}"#, DEFAULT_COOLDOWN_MS),
         (r#"{"retry_after":0}"#, DEFAULT_COOLDOWN_MS),
         (r#"{"retry_after":"soon"}"#, DEFAULT_COOLDOWN_MS),
         ("{}", DEFAULT_COOLDOWN_MS),
         ("not json", DEFAULT_COOLDOWN_MS),
         (r#"{"retry_after":1.5}"#, 1_500),
         (r#"{"retry_after":0.0001}"#, 1),
      ] {
         assert_eq!(rejected("/quests/a/heartbeat", body), Error::Limited(now() + wait), "{body}");
         BLOCKED_UNTIL.set(0);
      }
   }

   #[test]
   fn the_longer_of_two_overlapping_limits_wins() {
      for (first, second) in [(600, 5), (5, 600)] {
         BLOCKED_UNTIL.set(0);
         rejected("/quests/a/heartbeat", &format!(r#"{{"retry_after":{first}}}"#));
         rejected("/quests/b/heartbeat", &format!(r#"{{"retry_after":{second}}}"#));
         assert_eq!(blocked_ms(), 600_000);
      }
   }

   #[test]
   fn progress_limit_still_holds_the_next_write() {
      assert!(waited("/quests/a/heartbeat", "/quests/b/heartbeat", false) >= 3_500_000);
   }
}

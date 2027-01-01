//! Paced Discord writes with one attempt per operation.

use std::{cell::Cell, fmt};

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
use crate::run_state;

/// Every request reserves a globally spaced slot by 1200 to 1800 ms.
const PACE_MS: u64 = 1_200;
const PACE_JITTER_MS: u64 = 600;
/// Discord's cooldowns are short, but a body can claim any length.
const MAX_COOLDOWN_MS: u64 = 86_400_000;
/// A malformed rate-limit body still gets a conservative pause.
const DEFAULT_COOLDOWN_MS: u64 = 60_000;
/// The host caps one `sleep` call at an hour.
const MAX_SLEEP_MS: u64 = 3_600_000;
/// Why a request has no answer to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
   /// Not sent: its lease or its caller's check ended while it waited.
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
         Self::Cancelled => out.write_str("the request was cancelled before it was sent"),
         Self::Restricted => out.write_str("Discord has suspended quests on this account"),
         Self::SignedOut => out.write_str("Discord rejected the session (HTTP 401)"),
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

   pub fn valid(self) -> bool {
      crate::host::runtime::current_user() == Some(self.account) && run_state().run() == self.run
   }
}

thread_local! {
   /// The earliest epoch millisecond the next request may start. A caller
   /// reserves a slot before sleeping, so concurrent quests stay spaced
   /// instead of waking together and bursting.
   static NEXT: Cell<u64> = const { Cell::new(0) };
   /// A 429 pauses requests that already reserved a slot as well as new ones.
   static BLOCKED_UNTIL: Cell<u64> = const { Cell::new(0) };
   /// The account Discord restricted from quests, and until when.
   static SUSPENDED: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

/// Ends quest traffic for `account` until the `until` epoch millisecond.
pub fn suspend(account: u64, until: u64) {
   SUSPENDED.set(Some((account, until)));
}

/// Whether the signed-in account is still restricted from quests.
pub fn suspended() -> bool {
   let current = crate::host::runtime::current_user();
   SUSPENDED.get().is_some_and(|(account, until)| current == Some(account) && now() < until)
}

/// Checked after pacing, so a write queued before the restriction never leaves.
fn permit(path: &str) -> Result<(), Error> {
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
   reason = "finite, non-negative, and clamped to MAX_COOLDOWN_MS"
)]
fn cooldown_ms(seconds: f64) -> Option<u64> {
   if !seconds.is_finite() || seconds < 0.0 {
      return None;
   }
   Some((seconds * 1_000.0).ceil().min(MAX_COOLDOWN_MS as f64) as u64)
}

/// Host `sleep` takes at most an hour per call, so long waits are chunked.
async fn wait(mut ms: u64) {
   while ms > 0 {
      let step = ms.min(MAX_SLEEP_MS);
      sleep(step as u32).await;
      ms -= step;
   }
}

/// Waits for this caller's reserved slot and reserves the next one, so
/// concurrent tasks are spaced instead of waking together and bursting.
async fn pace() {
   loop {
      let scheduled = NEXT.get().max(now()).max(BLOCKED_UNTIL.get());
      NEXT.set(scheduled + wobble(PACE_MS, PACE_JITTER_MS, 7));
      let delay = scheduled.saturating_sub(now());
      if delay > 0 {
         wait(delay).await;
      }
      let blocked = BLOCKED_UNTIL.get().saturating_sub(now());
      if blocked == 0 {
         return;
      }
   }
}

/// How long a 429 cooldown still holds requests, in milliseconds.
pub fn blocked_ms() -> u64 {
   BLOCKED_UNTIL.get().saturating_sub(now())
}

/// For a command that answers now: an error instead of a wait.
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
   if lease.valid() {
      crate::halt("Discord rejected the session (HTTP 401). Sign in again, then start the queue.");
   }
   Err(Error::SignedOut)
}

/// A read that sits out a 429 cooldown, its own or a write's, and checks for
/// cancellation after the wait. Reads do not take a pacing slot.
pub async fn get(lease: Lease, path: String, active: impl Fn() -> bool) -> Result<Response, Error> {
   while blocked_ms() > 0 {
      wait(blocked_ms()).await;
   }
   if !lease.valid() || !active() {
      return Err(Error::Cancelled);
   }
   let response = discord::get(path.clone()).await.map_err(|_| Error::Lost)?;
   remember_cooldown(&path, &response);
   signed_in(lease, &response)?;
   Ok(response)
}

/// Writes `path` with `body` once, after pacing, and checks for cancellation
/// after the wait. HTTP statuses other than 401 come back in the `Response`, so
/// a 429 on enrollment returns to the scan instead of sleeping out
/// `retry_after`. Nothing is retried here, because the server may have accepted
/// a request before the response failed.
pub async fn send_once(
   lease: Lease,
   method: WriteMethod,
   path: &str,
   body: Option<String>,
   active: impl Fn() -> bool,
) -> Result<Response, Error> {
   pace().await;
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
   remember_cooldown(path, &response);
   signed_in(lease, &response)?;
   Ok(response)
}

/// Discord's own `retry_after` in milliseconds, when a 429 names one.
pub fn cooldown(response: &Response) -> Option<u64> {
   Value::parse(&response.body)
      .and_then(|body| body.get("retry_after"))
      .and_then(|value| value.number())
      .and_then(cooldown_ms)
}

/// Hold the next slot until Discord's deadline so another task does not
/// immediately repeat a rejected write. Enrollment has its own bucket, and the
/// scan keeps that deadline per account: unless Discord calls the limit global,
/// it must not hold claims or progress for the quests already enrolled.
fn remember_cooldown(path: &str, response: &Response) {
   if response.status != 429 || (path.ends_with("/enroll") && !global(response)) {
      return;
   }
   let wait_ms = cooldown(response).unwrap_or(DEFAULT_COOLDOWN_MS);
   BLOCKED_UNTIL.set(BLOCKED_UNTIL.get().max(now().saturating_add(wait_ms)));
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

   /// Milliseconds a write to `next` waits after `first` is rejected for an hour.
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
      host::run(send_once(lease, WriteMethod::Post, first, None, || true)).unwrap();
      let before = now();
      host::run(send_once(lease, WriteMethod::Post, next, None, || true)).unwrap();
      now() - before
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

   #[test]
   fn progress_limit_still_holds_the_next_write() {
      assert!(waited("/quests/a/heartbeat", "/quests/b/heartbeat", false) >= 3_500_000);
   }
}

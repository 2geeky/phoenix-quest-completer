//! `/quests/@me` parsing and the quest REST calls, shaped after
//! docs.discord.food/resources/quests and the upstream OrionQuests engine.


use crate::host::{
   discord::{
      Response,
   },
   discord_write::WriteMethod,
   json::{
      Kind as JsonKind,
      Value,
   },
};
use std::fmt;

use crate::traffic::{
   Lease,
   self,
   send_once,
};

/// One task a quest asks for.
#[derive(Clone, Debug)]
pub struct Task {
   pub key:    String,
   pub target: i64,
   pub app_id: Option<String>,
   pub kind:   Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
   Video,
   Activity,
   Achievement,
   Game,
   Stream,
   Unsupported,
}

/// Discord quotes two alternative payouts for each reward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orbs {
   pub base: i64,
   pub boosted: i64,
}

impl Orbs {
   pub fn add(&mut self, base: i64, boosted: i64) {
      let base = base.max(0);
      self.base = self.base.saturating_add(base);
      self.boosted = self.boosted.saturating_add(if boosted > 0 { boosted } else { base });
   }

   pub fn any(self) -> bool {
      self.base > 0 || self.boosted > 0
   }
}

/// A quest from `GET /quests/@me`, flattened to what the engine needs.
#[derive(Clone, Debug)]
pub struct Quest {
   pub id:         String,
   pub name:       String,
   pub enrolled:   bool,
   pub completed:  bool,
   pub claimed:    bool,
   pub orbs:       Orbs,
   /// What Discord calls the first reward.
   pub reward:     Option<String>,
   /// Task targets and their application ids from `config.task_config_v2.tasks`.
   pub tasks:      Vec<Task>,
   /// `user_status.progress[key].value` for every task the server reports.
   pub progress:   Vec<(String, i64)>,
   /// `traffic_metadata_sealed`, echoed back on enroll and claim.
   pub sealed:     Option<String>,
   /// Epoch millisecond after which Discord accepts no more progress.
   pub expires:    Option<u64>,
}

/// What a task write credited.
#[derive(Clone, Debug)]
pub struct Progress {
   pub value:     Option<i64>,
   pub completed: bool,
   pub status:    u16,
}

#[derive(Clone, Debug)]
pub struct Claim {
   pub claimed: bool,
   pub captcha: bool,
   pub status:  u16,
}

/// Keys upstream refuses to automate: consoles, and the in-game achievement
/// tracker. They have to be filtered before the generic `PLAY` rule, since
/// `PLAY_ON_XBOX` and `PLAY_ON_PLAYSTATION` also start with `PLAY`.
const BLOCKED: [&str; 3] = [
   "PLAY_ON_XBOX",
   "PLAY_ON_PLAYSTATION",
   "ACHIEVEMENT_IN_GAME",
];

fn non_null(value: &Value) -> bool {
   !matches!(value.kind(), JsonKind::Null)
}

/// The snake_case field, else Discord's occasional camelCase spelling. A null
/// snake_case value counts as absent so the camelCase copy can still be read.
fn either(value: &Value, snake: &str, camel: &str) -> Option<Value> {
   match value.get(snake) {
      Some(found) if non_null(&found) => Some(found),
      _ => value.get(camel),
   }
}

/// A snowflake that arrives as either a JSON string or an unsigned number. It
/// goes into request paths, so a string may hold only ASCII letters and digits.
fn id_text(value: &Value) -> Option<String> {
   match value.text() {
      Some(text) => (!text.is_empty() && text.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(text),
      None => value.unsigned().map(|id| id.to_string()),
   }
}

/// Only a readable timestamp records that something happened.
fn timestamp(value: &Value) -> bool {
   value.text().and_then(|at| expiry_ms(&at)).is_some()
}

fn quantity(value: &Value, snake: &str, camel: &str) -> i64 {
   either(value, snake, camel)
      .and_then(|quantity| quantity.integer())
      .unwrap_or(0)
}

/// Splits an RFC3339 time into its local part and its offset from UTC.
fn zone(text: &str) -> Option<(&str, i64)> {
   if let Some(local) = text.strip_suffix('Z') { return Some((local, 0)); }
   let at = text.len().checked_sub(6)?;
   let (local, zone) = (text.get(..at)?, text.get(at..)?.as_bytes());
   let &[sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] = zone else { return None; };
   if ![h1, h2, m1, m2].iter().all(u8::is_ascii_digit) { return None; }
   let pair = |tens: u8, ones: u8| i64::from(tens - b'0') * 10 + i64::from(ones - b'0');
   let (hours, minutes) = (pair(h1, h2), pair(m1, m2));
   if hours > 23 || minutes > 59 { return None; }
   let offset = (hours * 60 + minutes) * 60_000;
   Some((local, if sign == b'-' { -offset } else { offset }))
}

/// Epoch milliseconds of an RFC3339 time with `Z` or a numeric offset.
pub(crate) fn expiry_ms(text: &str) -> Option<u64> {
   let (text, offset) = zone(text)?;
   let (date, time) = text.split_once('T')?;
   let mut date = date.split('-');
   let year = date.next()?.parse::<u64>().ok()?;
   let month = date.next()?.parse::<usize>().ok()?;
   let day = date.next()?.parse::<u64>().ok()?;
   if date.next().is_some() || !(1970..=9999).contains(&year) || !(1..=12).contains(&month) {
      return None;
   }
   let leap = |year: u64| year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
   let months = [31, if leap(year) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
   if day == 0 || day > months[month - 1] {
      return None;
   }
   let mut clock = time.split(':');
   let hour = clock.next()?.parse::<u64>().ok()?;
   let minute = clock.next()?.parse::<u64>().ok()?;
   let (second, fraction) = clock.next()?.split_once('.').unwrap_or((time.get(6..)?, ""));
   let second = second.parse::<u64>().ok()?;
   if clock.next().is_some() || hour > 23 || minute > 59 || second > 59 || !fraction.bytes().all(|c| c.is_ascii_digit()) {
      return None;
   }
   let millis = fraction.chars().take(3).zip([100, 10, 1]).try_fold(0u64, |sum, (c, scale)| Some(sum + u64::from(c.to_digit(10)?) * scale))?;
   let days = (1970..year).map(|year| if leap(year) { 366 } else { 365 }).sum::<u64>()
      + months[..month - 1].iter().sum::<u64>() + day - 1;
   (((days * 24 + hour) * 60 * 60 + minute * 60 + second) * 1_000 + millis).checked_add_signed(-offset)
}

/// The tasks under `config`, or `None` when the task list, or the target of a
/// task the engine runs, cannot be read. Another task without a readable target,
/// or one with a target of zero or less, asks for nothing and is left out.
fn tasks_of(config: Option<&Value>, app_id: Option<&str>) -> Option<Vec<Task>> {
   let Some(config) = config.filter(|config| non_null(config)) else { return Some(Vec::new()); };
   if !matches!(config.kind(), JsonKind::Object) { return None; }
   let Some(task_config) = either(config, "task_config_v2", "taskConfigV2").filter(non_null) else {
      return Some(Vec::new());
   };
   let tasks = task_config.get("tasks")?;
   if !matches!(tasks.kind(), JsonKind::Object) { return None; }
   let mut found = Vec::new();
   for (key, task) in tasks.entries() {
      let target = match task.get("target").and_then(|target| target.integer()) {
         Some(target) => target,
         None if runs(&key) => return None,
         None => continue,
      };
      let task_app = task
         .get("applications")
         .and_then(|apps| apps.items().first().and_then(|app| app.get("id")))
         .and_then(|id| id_text(&id));
      if target > 0 {
         found.push(Task {
            key,
            target,
            app_id: task_app.or_else(|| app_id.map(str::to_owned)),
            kind: Kind::Unsupported,
         });
      }
   }
   Some(found)
}

fn parse_quest(value: &Value) -> Option<Quest> {
   let id = value.get("id").and_then(|id| id_text(&id))?;
   let config = value.get("config");
   let messages = config.as_ref().and_then(|config| config.get("messages"));
   let name = messages
      .as_ref()
      .and_then(|messages| either(messages, "quest_name", "questName"))
      .and_then(|name| name.text())
      .filter(|name| !name.is_empty())
      .or_else(|| {
         config
            .as_ref()
            .and_then(|config| config.get("application"))
            .and_then(|application| application.get("name"))
            .and_then(|name| name.text())
            .filter(|name| !name.is_empty())
      })
      .unwrap_or_else(|| id.clone());
   let app_id = config
      .as_ref()
      .and_then(|config| config.get("application"))
      .and_then(|application| application.get("id"))
      .and_then(|id| id_text(&id));
   let status = either(value, "user_status", "userStatus");
   let enrolled = status.as_ref().is_some_and(|status| {
      either(status, "enrolled_at", "enrolledAt").is_some_and(|at| non_null(&at))
   });
   // A mark that cannot be read might be real, so nothing is written for it.
   let marked = |snake, camel| match status.as_ref()
      .and_then(|status| either(status, snake, camel))
      .filter(non_null)
   {
      Some(at) => timestamp(&at).then_some(true),
      None => Some(false),
   };
   let completed = marked("completed_at", "completedAt")?;
   let claimed = marked("claimed_at", "claimedAt")?;
   let expires = match config.as_ref()
      .and_then(|config| either(config, "expires_at", "expiresAt"))
      .filter(non_null)
   {
      // An end that cannot be read might have passed, so nothing is written.
      Some(at) => Some(at.text().and_then(|at| expiry_ms(&at))?),
      None => None,
   };
   let mut orbs = Orbs::default();
   let mut reward = None;
   if let Some(rewards) = config
      .as_ref()
      .and_then(|config| either(config, "rewards_config", "rewardsConfig"))
      .and_then(|rewards| rewards.get("rewards"))
   {
      for entry in rewards.items() {
         orbs.add(
            quantity(&entry, "orb_quantity", "orbQuantity"),
            quantity(&entry, "premium_orb_quantity", "premiumOrbQuantity"),
         );
         reward = reward.or_else(|| {
            entry.get("messages")?.get("name")?.text().filter(|name| !name.is_empty())
         });
      }
   }
   let tasks = tasks_of(config.as_ref(), app_id.as_deref())?;
   let progress: Vec<(String, i64)> = status
      .as_ref()
      .and_then(|status| status.get("progress"))
      .map(|progress| {
         progress
            .entries()
            .into_iter()
            .filter_map(|(key, task)| {
               task.get("value")
                  .and_then(|value| value.integer())
                  .map(|value| (key, value))
            })
            .collect()
      })
      .unwrap_or_default();
   let sealed = either(value, "traffic_metadata_sealed", "trafficMetadataSealed")
      .and_then(|sealed| sealed.text());
   Some(Quest {
      id,
      name,
      enrolled,
      completed,
      claimed,
      orbs,
      reward,
      tasks,
      progress,
      sealed,
      expires,
   })
}

/// What one read-only pass over `/quests/@me` saw, without enrolling anything.
pub struct Snapshot {
   pub scanned:    usize,
   pub with_tasks: usize,
   pub runnable:   usize,
   pub enrolled:   usize,
   pub claimed:    usize,
   pub orb_quests: usize,
}

/// One accepted quest list.
pub struct Listing {
   pub quests:     Vec<Quest>,
   /// The id, where one can be read, of each entry that cannot be: a broken id,
   /// completion, claim or end time. Such an entry is not a removed quest.
   pub unreadable: Vec<Option<String>>,
   /// The ids that more than one entry carries, before any entry is dropped.
   pub repeated:   Vec<String>,
}

/// A broken entry is set aside and leaves the others alone. An expired quest
/// that was never completed has nothing left to do, so it is not listed.
fn listing(items: &[Value]) -> Listing {
   let now = crate::host::runtime::now();
   let mut ids: Vec<String> = items.iter().filter_map(|item| item.get("id").and_then(|id| id_text(&id))).collect();
   ids.sort_unstable();
   let repeated = ids.windows(2).filter(|pair| pair[0] == pair[1]).map(|pair| pair[0].clone()).collect();
   let mut list = Listing { quests: Vec::new(), unreadable: Vec::new(), repeated };
   for item in items {
      match parse_quest(item) {
         Some(quest) if quest.expires.is_some_and(|expires| expires <= now) && !quest.completed => {},
         Some(quest) => list.quests.push(quest),
         None => list.unreadable.push(item.get("id").and_then(|id| id_text(&id))),
      }
   }
   list
}

/// When the quest list says this account is restricted, the time it ends. An
/// end Discord names in an unknown format never passes.
fn restricted_until(root: &Value) -> Option<u64> {
   // Only the enrollment field is documented. The suspension field follows the
   // name Discord's own client store uses.
   ["quest_access_suspended_until", "quest_enrollment_blocked_until"]
      .into_iter()
      .filter_map(|key| root.get(key).filter(non_null))
      .map(|at| at.text().and_then(|at| expiry_ms(&at)).unwrap_or(u64::MAX))
      .max()
      .filter(|until| *until > crate::host::runtime::now())
}

/// Why a read gave nothing to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
   Traffic(traffic::Error),
   Status(&'static str, u16),
   NotJson(&'static str),
   /// The quest list holds no array of quests.
   NotAList,
   /// The one stream key failure that another walk would repeat.
   NoChannel,
}

impl From<traffic::Error> for ReadError {
   fn from(err: traffic::Error) -> Self {
      Self::Traffic(err)
   }
}

impl fmt::Display for ReadError {
   fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
      match self {
         Self::Traffic(err) => err.fmt(out),
         Self::Status(route, status) => write!(out, "GET {route} returned HTTP {status}"),
         Self::NotJson(route) => write!(out, "GET {route} returned a body that is not JSON"),
         Self::NotAList => out.write_str("GET /quests/@me returned no list of quests"),
         Self::NoChannel => out.write_str("no DM or voice channel to build a stream key from"),
      }
   }
}

/// The body of a successful read of `route`.
fn accepted(route: &'static str, response: &Response) -> Result<Value, ReadError> {
   if !(200..300).contains(&response.status) {
      return Err(ReadError::Status(route, response.status));
   }
   Value::parse(&response.body).ok_or(ReadError::NotJson(route))
}

/// Discord restricted this account's quests: end the queue instead of rescanning.
fn halt() -> ReadError {
   crate::halt("Discord has suspended quests on this account.");
   traffic::Error::Restricted.into()
}

async fn list(lease: Lease, active: impl Fn() -> bool) -> Result<Listing, ReadError> {
   if crate::traffic::suspended() {
      return Err(halt());
   }
   let response = traffic::get(lease, "/quests/@me".to_owned(), active).await?;
   let root = accepted("/quests/@me", &response);
   if let Ok(root) = &root && let Some(until) = restricted_until(root) {
      // The restriction is the account's, so a late answer still records it.
      crate::traffic::suspend(lease.account(), until);
      return Err(if lease.valid() { halt() } else { traffic::Error::Cancelled.into() });
   }
   // The run or the account that asked may be gone.
   if !lease.valid() {
      return Err(traffic::Error::Cancelled.into());
   }
   let root = root?;
   // `{ "quests": [...] }` is the documented shape; a bare array is accepted
   // in case the endpoint is ever served that way. Anything else must not pass
   // for an empty list, which would let work go on from a stale queue.
   let items = root.get("quests").unwrap_or(root);
   if !matches!(items.kind(), JsonKind::Array) {
      return Err(ReadError::NotAList);
   }
   Ok(listing(&items.items()))
}

/// Reads the signed-in user's quests.
pub async fn fetch(lease: Lease, active: impl Fn() -> bool) -> Result<Listing, ReadError> {
   list(lease, active).await
}

/// The account's Orb balance, for the status command. One read, never repeated.
pub async fn orb_balance() -> Result<i64, String> {
   const ROUTE: &str = "/users/@me/virtual-currency/balance";
   crate::notice_account();
   let lease = Lease::current().ok_or("no signed-in account")?;
   let response = traffic::get(lease, ROUTE.to_owned(), || true).await.map_err(|err| err.to_string())?;
   if !lease.valid() { return Err(traffic::Error::Cancelled.to_string()); }
   accepted(ROUTE, &response).map_err(|err| err.to_string())?
      .get("balance")
      .and_then(|balance| balance.integer())
      .filter(|balance| *balance >= 0)
      .ok_or_else(|| "Discord sent no readable number".to_owned())
}

/// A read-only summary of the current quest list, for `/orion debug`.
pub async fn snapshot() -> Result<Snapshot, String> {
   crate::notice_account();
   traffic::ready().map_err(|err| err.to_string())?;
   let lease = Lease::current().ok_or("no confirmed account for the quest scan")?;
   let quests = list(lease, || true).await.map_err(|err| err.to_string())?.quests;
   Ok(Snapshot {
      scanned:    quests.len(),
      with_tasks: quests.iter().filter(|quest| !quest.tasks.is_empty()).count(),
      runnable:   quests.iter().filter_map(pick).filter(|task| !crate::is_unsupported(task.kind)).count(),
      enrolled:   quests.iter().filter(|quest| quest.enrolled).count(),
      claimed:    quests.iter().filter(|quest| quest.claimed).count(),
      orb_quests: quests.iter().filter(|quest| quest.orbs.any()).count(),
   })
}

fn blocked(key: &str) -> bool {
   BLOCKED.contains(&key)
}

fn candidate(
   tasks: &[Task],
   accepts: impl Fn(&str) -> bool,
   kind: Kind,
) -> Option<Task> {
   tasks
      .iter()
      .find(|task| accepts(&task.key))
      .map(|task| Task { kind, ..task.clone() })
}

/// The task the engine should run, in upstream's priority order.
pub fn pick(quest: &Quest) -> Option<Task> {
   let tasks = quest
      .tasks
      .iter()
      .filter(|task| !blocked(&task.key) && task.target > 0)
      .cloned()
      .collect::<Vec<_>>();
   preferred(&tasks).or_else(|| {
      quest
         .tasks
         .iter()
         .find(|task| blocked(&task.key))
         .cloned()
   })
}

/// Whether the engine has a way to run a task with this key.
fn runs(key: &str) -> bool {
   let task = Task { key: key.to_owned(), target: 1, app_id: None, kind: Kind::Unsupported };
   !blocked(key) && preferred(&[task]).is_some_and(|task| !crate::is_unsupported(task.kind))
}

fn preferred(tasks: &[Task]) -> Option<Task> {
   candidate(
      tasks,
      |key| key == "ACHIEVEMENT_IN_ACTIVITY",
      Kind::Achievement,
   )
   .or_else(|| candidate(tasks, |key| key == "PLAY_ACTIVITY", Kind::Activity))
   .or_else(|| candidate(tasks, |key| key == "WATCH_VIDEO", Kind::Video))
   .or_else(|| {
      candidate(
         tasks,
         |key| key == "WATCH_VIDEO_ON_MOBILE",
         Kind::Video,
      )
   })
   .or_else(|| candidate(tasks, |key| key.contains("VIDEO"), Kind::Video))
   .or_else(|| {
      candidate(tasks, |key| key == "PLAY_ON_DESKTOP", Kind::Game)
   })
   .or_else(|| candidate(tasks, |key| key.starts_with("PLAY"), Kind::Unsupported))
   .or_else(|| {
      candidate(tasks, |key| key.starts_with("STREAM"), Kind::Stream)
   })
   .or_else(|| {
      candidate(tasks, |key| key.contains("ACTIVITY"), Kind::Activity)
   })
}

/// A JSON string for `sealed`, or `null` when there is none.
fn sealed_json(sealed: Option<&str>) -> String {
   sealed.map_or_else(|| "null".to_owned(), quoted)
}

/// JSON-escapes `"`, `\` and control characters, then wraps the text in quotes.
pub(crate) fn quoted(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\u{08}' => out.push_str("\\b"),
         '\u{0c}' => out.push_str("\\f"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         ch if (ch as u32) < 0x20 => {
            out.push_str(&format!("\\u{:04x}", ch as u32));
         },
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

/// Accepts `quest`; the response is what the caller classifies. Enrollment
/// uses one try so a rate limit never stalls the scan; `traffic` records the
/// cooldown from Discord's `retry_after`. With `verbose`, each phase is logged.
pub async fn enroll(lease: Lease, quest: &Quest, verbose: bool) -> Result<Response, traffic::Error> {
   let body = format!(
      "{{\"location\":11,\"is_targeted\":false,\"metadata_sealed\":null,\"traffic_metadata_sealed\":{}}}",
      sealed_json(quest.sealed.as_deref())
   );
   if verbose {
      crate::log_info(&format!("enroll: sending {} bytes", body.len()));
   }
   let response = send_once(
      lease,
      WriteMethod::Post,
      &format!("/quests/{}/enroll", quest.id),
      Some(body),
      || {
         let options = crate::Options::load();
         crate::tick_active()
            && !crate::paused(&quest.id, &quest.name)
            && options.enrolls()
            && !(options.orb_quests_only && !quest.orbs.any())
      },
   )
   .await?;
   if verbose {
      crate::log_info(&format!("enroll: HTTP {}", response.status));
   }
   Ok(response)
}

fn progress_value(body: &Value, key: &str, fallbacks: &[&str]) -> Option<i64> {
   let progress = body.get("progress")?;
   std::iter::once(key)
      .chain(fallbacks.iter().copied())
      .find_map(|name| {
         progress
            .get(name)
            .and_then(|task| task.get("value"))
            .and_then(|value| value.integer())
      })
}

fn completed_at(body: &Value) -> bool {
   either(body, "completed_at", "completedAt").is_some_and(|at| timestamp(&at))
}

fn parse_progress(response: &Response, key: &str, fallbacks: &[&str]) -> Progress {
   let body = Value::parse(&response.body);
   let value = body
      .as_ref()
      .and_then(|body| progress_value(body, key, fallbacks));
   // A captcha outranks whatever completion fields come with it.
   let completed = (200..300).contains(&response.status)
      && body.as_ref().is_some_and(|body| !captcha(body) && completed_at(body));
   Progress {
      value,
      completed,
      status: response.status,
   }
}

/// Posts video progress. `timestamp` is seconds into the video.
pub async fn video(lease: Lease, id: &str, key: &str, timestamp: f64) -> Result<Progress, traffic::Error> {
   let body = format!("{{\"timestamp\":{timestamp:.6}}}");
   let response = send_once(
      lease,
      WriteMethod::Post,
      &format!("/quests/{id}/video-progress"),
      Some(body),
      || crate::game_active(id, lease.account()),
   )
   .await?;
   Ok(parse_progress(
      &response,
      key,
      &["WATCH_VIDEO", "WATCH_VIDEO_ON_MOBILE"],
   ))
}

/// Posts one activity or achievement heartbeat.
pub async fn heartbeat(
   lease: Lease,
   id: &str,
   key: &str,
   stream_key: &str,
   app_id: Option<&str>,
   terminal: bool,
) -> Result<Progress, traffic::Error> {
   let body = format!(
      "{{\"stream_key\":{},\"application_id\":{},\"terminal\":{terminal}}}",
      quoted(stream_key),
      quoted(app_id.unwrap_or(""))
   );
   let response = send_once(
      lease,
      WriteMethod::Post,
      &format!("/quests/{id}/heartbeat"),
      Some(body),
      || crate::game_active(id, lease.account()),
   )
   .await?;
   Ok(parse_progress(
      &response,
      key,
      &["PLAY_ACTIVITY", "ACHIEVEMENT_IN_ACTIVITY"],
   ))
}

/// Reports desktop play through the client's authenticated REST transport.
/// Unlike an embedded activity, desktop play needs no voice channel key.
pub async fn play(
   lease: Lease,
   id: &str,
   key: &str,
   app_id: &str,
   terminal: bool,
) -> Result<Progress, traffic::Error> {
   let body = format!(
      "{{\"application_id\":{},\"terminal\":{terminal}}}",
      quoted(app_id)
   );
   let response = send_once(
      lease,
      WriteMethod::Post,
      &format!("/quests/{id}/heartbeat"),
      Some(body),
      || crate::game_active(id, lease.account()),
   )
   .await?;
   Ok(parse_progress(&response, key, &[]))
}

fn captcha(body: &Value) -> bool {
   ["captcha_key", "captcha_sitekey", "captchaKey", "captchaSitekey"]
      .iter()
      .any(|key| body.get(key).is_some_and(|value| non_null(&value)))
}

fn parse_claim(response: &Response) -> Claim {
   let status = response.status;
   let Some(body) = Value::parse(&response.body) else {
      return Claim { claimed: false, captcha: false, status };
   };
   let captcha = captcha(&body);
   // A denial or a captcha outranks whatever claim fields come with it.
   let claimed = (200..300).contains(&status)
      && !captcha
      && either(&body, "claimed_at", "claimedAt").is_some_and(|at| timestamp(&at));
   Claim { claimed, captcha, status }
}

/// Claims the reward.
pub async fn claim(lease: Lease, quest: &Quest) -> Result<Claim, traffic::Error> {
   let body = format!(
      "{{\"platform\":0,\"location\":11,\"is_targeted\":false,\"metadata_sealed\":null,\"traffic_metadata_sealed\":{}}}",
      sealed_json(quest.sealed.as_deref())
   );
   let response = send_once(
      lease,
      WriteMethod::Post,
      &format!("/quests/{}/claim-reward", quest.id),
      Some(body),
      || {
         let options = crate::Options::load();
         crate::tick_active()
            && !crate::paused(&quest.id, &quest.name)
            && options.try_to_claim_reward
            && !(options.orb_quests_only && !quest.orbs.any())
      },
   )
   .await?;
   Ok(parse_claim(&response))
}

fn channel_id(channels: &[Value], wanted: i64) -> Option<String> {
   channels
      .iter()
      .find(|channel| {
         channel.get("type").and_then(|kind| kind.integer()) == Some(wanted)
      })
      .and_then(|channel| channel.get("id").and_then(|id| id_text(&id)))
}

/// A stream key for heartbeats: the first DM channel, else the first voice
/// channel of the first guild. Asks `active` before each read.
pub async fn stream_key(lease: Lease, active: impl Fn() -> bool) -> Result<String, ReadError> {
   let me = lease.account();
   let response = traffic::get(lease, "/users/@me/channels".to_owned(), &active).await?;
   let channels = accepted("/users/@me/channels", &response)?;
   if let Some(id) = channel_id(&channels.items(), 1) {
      return Ok(format!("call:{id}:{me}"));
   }
   let response = traffic::get(lease, "/users/@me/guilds".to_owned(), &active).await?;
   let guilds = accepted("/users/@me/guilds", &response)?;
   for guild in guilds
      .items()
      .into_iter()
      .filter_map(|guild| guild.get("id").and_then(|id| id_text(&id)))
      .take(20)
   {
      let response = traffic::get(lease, format!("/guilds/{guild}/channels"), &active).await?;
      let channels = accepted("guild channels", &response)?;
      if let Some(id) = channel_id(&channels.items(), 2) {
         return Ok(format!("guild:{guild}:{id}:{me}"));
      }
   }
   Err(ReadError::NoChannel)
}

#[cfg(test)]
mod tests {
   use crate::{Engine, run_state, fixtures::item, host::{self, run}, quest, traffic::{self, Lease}};
   use std::pin::pin;

   const CLEAR: &str = r#"{"quests":[],"quest_enrollment_blocked_until":null}"#;
   const SUSPENDED: &str = r#"{"quests":[],"quest_access_suspended_until":"2099-01-01T00:00:00+00:00"}"#;
   const BLOCKED: &str = r#"{"quests":[],"quest_enrollment_blocked_until":"2099-01-01T00:00:00.123000+00:00"}"#;
   const UNREADABLE: &str = r#"{"quests":[],"quest_access_suspended_until":"later"}"#;
   const BRIEF: &str = r#"{"quests":[],"quest_access_suspended_until":"1970-01-01T00:01:00+00:00"}"#;

   fn lease() -> Lease { Lease::current().unwrap() }

   fn account(id: u64) { host::with(|h| h.user = Some(id)); }

   /// Answers every later call with `body`.
   fn answer(body: &str) {
      host::with(|h| h.replies = std::iter::repeat_n((200, body.to_owned()), 16).collect());
   }

   fn sent() -> Vec<String> {
      host::with(|h| h.events.iter()
         .filter(|e| e.starts_with("GET ") || e.starts_with("WriteMethod::"))
         .cloned()
         .collect())
   }

   /// Task posts leave only for a started quest while the queue runs.
   fn running_quest() {
      let mut active = item("q", quest::Kind::Game);
      active.started = true;
      run_state().set_queue(vec![active]);
      run_state().account.set(crate::current_user());
      run_state().engine.set(Engine::Running);
      run_state().begin_tick();
   }

   /// Every entry point that can reach a quest route.
   fn drive_every_quest_call() {
      running_quest();
      // Enroll and claim leave only while their settings are on.
      host::with(|h| for key in ["autoEnroll", "tryToClaimReward"] {
         h.settings.insert(key.into(), crate::sunbird::plugin::settings::Value::Switch(true));
      });
      let quest = quest::Quest { id: "q".into(), name: "Quest".into(), enrolled: true, completed: true,
         claimed: false, orbs: quest::Orbs::default(), reward: None, tasks: Vec::new(), progress: Vec::new(), sealed: None, expires: None };
      let lease = Lease::current().unwrap();
      let _ = run(quest::fetch(lease, || true));
      let _ = run(quest::snapshot());
      let _ = run(quest::enroll(lease, &quest, false));
      let _ = run(quest::video(lease, "q", "WATCH_VIDEO", 1.0));
      let _ = run(quest::heartbeat(lease, "q", "PLAY_ACTIVITY", "call:1:7", None, false));
      let _ = run(quest::play(lease, "q", "PLAY_ON_DESKTOP", "1", false));
      let _ = run(quest::claim(lease, &quest));
   }

   #[test]
   fn a_suspension_response_is_followed_by_no_quest_requests() {
      for (id, body) in [(8, SUSPENDED), (9, BLOCKED), (10, UNREADABLE)] {
         account(id);
         answer(body);
         host::with(|h| { h.events.clear(); h.banners.clear(); });
         run_state().engine.set(Engine::Running);
         assert!(run(quest::fetch(lease(), || true)).is_err(), "{body}: the scan must report the restriction");
         assert!(run_state().engine.get() == Engine::Stopped, "{body}: the queue must stop");
         assert!(host::with(|h| h.banners.iter().any(|t| t.contains("suspended"))), "{body}");
         host::with(|h| h.clock += 3_600_000);
         run_state().engine.set(Engine::Running);
         drive_every_quest_call();
         assert_eq!(sent(), ["GET /quests/@me"], "{body}");
      }
   }

   #[test]
   fn a_write_queued_before_the_suspension_response_is_dropped() {
      account(7);
      answer(CLEAR);
      running_quest();
      run(quest::video(lease(), "q", "WATCH_VIDEO", 1.0)).unwrap();
      host::with(|h| { h.events.clear(); h.sleep_held = true; });
      let mut queued = pin!(quest::video(lease(), "q", "WATCH_VIDEO", 2.0));
      assert!(host::poll(queued.as_mut()).is_pending());
      answer(SUSPENDED);
      assert!(run(quest::fetch(lease(), || true)).is_err());
      host::with(|h| h.sleep_held = false);
      assert!(matches!(host::poll(queued.as_mut()), std::task::Poll::Ready(Err(_))));
      assert_eq!(sent(), ["GET /quests/@me"]);
   }

   #[test]
   fn requests_resume_after_the_suspension_ends_and_other_accounts_are_unaffected() {
      account(7);
      answer(BRIEF);
      assert!(run(quest::fetch(lease(), || true)).is_err());
      account(8);
      answer(CLEAR);
      assert!(run(quest::fetch(lease(), || true)).is_ok());
      account(7);
      assert!(run(quest::fetch(lease(), || true)).is_err());
      host::with(|h| h.clock = 61_000);
      assert!(run(quest::fetch(lease(), || true)).is_ok());
      assert!(!traffic::suspended());
   }

   #[test]
   fn a_null_restriction_changes_nothing() {
      account(7);
      answer(CLEAR);
      run_state().engine.set(Engine::Running);
      assert!(run(quest::fetch(lease(), || true)).is_ok());
      drive_every_quest_call();
      assert!(sent().len() > 7, "sent: {:?}", sent());
      assert!(run_state().engine.get() == Engine::Running);
   }

   const AT: &str = "2026-01-01T00:00:00.000000+00:00";

   fn claim_of(status: u16, body: &str) -> (bool, bool) {
      let claim = super::parse_claim(&super::Response { status, body: body.to_owned() });
      (claim.claimed, claim.captcha)
   }

   #[test]
   fn a_claim_needs_a_success_status_no_captcha_and_a_real_timestamp() {
      let claimed = format!(r#"{{"claimed_at":"{AT}"}}"#);
      assert_eq!(claim_of(200, &claimed), (true, false));
      assert_eq!(claim_of(200, &format!(r#"{{"claimed_at":null,"claimedAt":"{AT}"}}"#)), (true, false));
      assert_eq!(claim_of(403, &claimed), (false, false));
      assert_eq!(claim_of(500, &claimed), (false, false));
      assert_eq!(claim_of(200, &format!(r#"{{"claimed_at":"{AT}","captcha_key":["x"]}}"#)), (false, true));
      assert_eq!(claim_of(400, r#"{"captcha_sitekey":"x"}"#), (false, true));
      for at in ["null", "true", "0", r#""""#, r#""soon""#, "{}"] {
         assert_eq!(claim_of(200, &format!(r#"{{"claimed_at":{at}}}"#)), (false, false), "{at}");
      }
   }

   fn completed(status: u16, body: &str) -> bool {
      let response = super::Response { status, body: body.to_owned() };
      super::parse_progress(&response, "WATCH_VIDEO", &[]).completed
   }

   #[test]
   fn progress_completes_only_on_success_with_a_real_timestamp() {
      assert!(completed(200, &format!(r#"{{"completed_at":"{AT}"}}"#)));
      assert!(completed(200, &format!(r#"{{"completed_at":null,"completedAt":"{AT}"}}"#)));
      assert!(!completed(403, &format!(r#"{{"completed_at":"{AT}"}}"#)));
      for at in ["null", "false", "1", r#""""#, r#""soon""#] {
         assert!(!completed(200, &format!(r#"{{"completed_at":{at}}}"#)), "{at}");
      }
   }

   fn listed(id: &str, extra: &str, status: &str) -> Option<quest::Quest> {
      super::parse_quest(&super::Value::parse(&format!(
         r#"{{"id":{id},"config":{{{extra}}},"user_status":{status}}}"#
      )).unwrap())
   }

   #[test]
   fn a_listed_quest_needs_real_timestamps_to_count_as_completed_or_claimed() {
      for status in [r#"{"completed_at":"soon"}"#, r#"{"claimed_at":true}"#] {
         assert!(listed(r#""1""#, "", status).is_none(), "{status}");
      }
      let quest = listed(r#""1""#, "", r#"{"completed_at":null,"claimed_at":null}"#).unwrap();
      assert!(!quest.completed && !quest.claimed);
      let quest = listed(r#""1""#, "", &format!(r#"{{"completedAt":"{AT}","claimed_at":"{AT}"}}"#)).unwrap();
      assert!(quest.completed && quest.claimed);
   }

   #[test]
   fn an_id_cannot_change_the_request_path() {
      for id in [r#""1""#, r#""v""#, "7"] {
         assert!(listed(id, "", "null").is_some(), "{id}");
      }
      for id in [r#""""#, r#""1/claim-reward""#, r#""..""#, r#""1?x""#, r#""a%2F""#, r#""-5""#, "-5", "1.5", "true"] {
         assert!(listed(id, "", "null").is_none(), "{id}");
      }
      let quest = listed(r#""1""#, r#""application":{"id":"../x"}"#, "null").unwrap();
      assert_eq!(quest.tasks.len(), 0);
      let quest = listed(r#""1""#,
         r#""application":{"id":"../x"},"task_config_v2":{"tasks":{"PLAY_ON_DESKTOP":{"target":1}}}"#, "null").unwrap();
      assert_eq!(quest.tasks[0].app_id, None);
   }

   #[test]
   fn expiry_reads_numeric_offsets() {
      let utc = quest::expiry_ms("2026-12-17T00:00:00Z").unwrap();
      assert_eq!(quest::expiry_ms("2026-12-17T02:00:00+02:00"), Some(utc));
      assert_eq!(quest::expiry_ms("2026-12-16T18:30:00.000-05:30"), Some(utc));
      for bad in ["2026-12-17T00:00:00", "2026-12-17T00:00:00+2:00", "2026-12-17T00:00:00+24:00", "2026-12-17T00:00:00+00:60"] {
         assert_eq!(quest::expiry_ms(bad), None, "{bad}");
      }
   }

   #[test]
   fn an_unreadable_expiry_lists_no_writable_quest() {
      for status in ["null", r#"{"completed_at":"2026-01-01T00:00:00Z"}"#] {
         for expiry in [r#""later""#, r#""""#, "5"] {
            assert!(listed(r#""1""#, &format!(r#""expires_at":{expiry}"#), status).is_none(), "{expiry} {status}");
         }
      }
      assert!(listed(r#""1""#, r#""expires_at":null"#, "null").is_some());
      assert!(listed(r#""1""#, r#""expires_at":"2099-01-01T00:00:00+02:00""#, "null").is_some());
   }
}

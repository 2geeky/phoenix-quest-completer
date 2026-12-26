//! `/quests/@me` parsing and the quest REST calls, shaped after
//! docs.discord.food/resources/quests and the upstream OrionQuests engine.

use std::cell::RefCell;

use crate::host::{
   discord::{
      Response,
   },
   discord_write::WriteMethod,
   runtime::current_user,
   json::{
      Kind as JsonKind,
      Value,
   },
};
use crate::traffic::{
   self,
   send_once,
};

thread_local! {
   /// The first quest's config shape from the last fetch. A scan that queues
   /// nothing logs it, so the live payload can be compared with the parser.
   static FIRST_CONFIG: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// One line describing a config's keys and task map, using the same host JSON
/// calls the parser does.
fn sample_config(name: &str, config: Option<&Value>) -> String {
   let Some(config) = config else {
      return format!("{name}: no config");
   };
   let keys = config
      .entries()
      .into_iter()
      .map(|(key, _)| key)
      .collect::<Vec<_>>()
      .join(",");
   let tasks = either(config, "task_config_v2", "taskConfigV2")
      .and_then(|task_config| task_config.get("tasks"))
      .map(|tasks| {
         tasks
            .entries()
            .into_iter()
            .map(|(key, task)| {
               format!(
                  "{key}:{}",
                  task.get("target")
                     .and_then(|target| target.integer())
                     .unwrap_or(-1)
               )
            })
            .collect::<Vec<_>>()
            .join(",")
      })
      .unwrap_or_else(|| "missing".to_owned());
   format!("{name} | config keys=[{keys}] | tasks=[{tasks}]")
}

/// The first quest's config shape from the last fetch, for diagnostics.
#[must_use]
pub fn first_config() -> Option<String> {
   FIRST_CONFIG.with_borrow(Clone::clone)
}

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
   pub message: Option<String>,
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

/// A snowflake that arrives as either a JSON string or a number.
fn id_text(value: &Value) -> Option<String> {
   value
      .text()
      .or_else(|| value.integer().map(|id| id.to_string()))
}

fn quantity(value: &Value, snake: &str, camel: &str) -> i64 {
   either(value, snake, camel)
      .and_then(|quantity| quantity.integer())
      .unwrap_or(0)
}

/// Discord sends UTC RFC3339 expirations. Unknown formats stay eligible.
pub(crate) fn expiry_ms(text: &str) -> Option<u64> {
   let text = text.strip_suffix('Z').or_else(|| text.strip_suffix("+00:00"))?;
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
   Some(((days * 24 + hour) * 60 * 60 + minute * 60 + second) * 1_000 + millis)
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
   FIRST_CONFIG.with_borrow_mut(|sample| {
      if sample.is_none() {
         *sample = Some(sample_config(&name, config.as_ref()));
      }
   });
   let app_id = config
      .as_ref()
      .and_then(|config| config.get("application"))
      .and_then(|application| application.get("id"))
      .and_then(|id| id_text(&id));
   let status = either(value, "user_status", "userStatus");
   let enrolled = status.as_ref().is_some_and(|status| {
      either(status, "enrolled_at", "enrolledAt").is_some_and(|at| non_null(&at))
   });
   let completed = status.as_ref().is_some_and(|status| {
      either(status, "completed_at", "completedAt").is_some_and(|at| non_null(&at))
   });
   let claimed = status.as_ref().is_some_and(|status| {
      either(status, "claimed_at", "claimedAt").is_some_and(|at| non_null(&at))
   });
   let expires = config.as_ref()
      .and_then(|config| either(config, "expires_at", "expiresAt"))
      .and_then(|expires| expires.text())
      .and_then(|expires| expiry_ms(&expires));
   let expired = expires.is_some_and(|expires| expires <= crate::host::runtime::now());
   if expired && !completed {
      return None;
   }
   let mut orbs = Orbs::default();
   if let Some(rewards) = config
      .as_ref()
      .and_then(|config| either(config, "rewards_config", "rewardsConfig"))
      .and_then(|rewards| rewards.get("rewards"))
   {
      for reward in rewards.items() {
         orbs.add(
            quantity(&reward, "orb_quantity", "orbQuantity"),
            quantity(&reward, "premium_orb_quantity", "premiumOrbQuantity"),
         );
      }
   }
   let tasks = config
      .as_ref()
      .and_then(|config| either(config, "task_config_v2", "taskConfigV2"))
      .and_then(|task_config| task_config.get("tasks"))
      .map(|tasks| {
         tasks
            .entries()
            .into_iter()
            .filter_map(|(key, task)| {
               let target = task
                  .get("target")
                  .and_then(|target| target.integer())
                  .unwrap_or(0);
               let task_app = task
                  .get("applications")
                  .and_then(|apps| apps.items().first().and_then(|app| app.get("id")))
                  .and_then(|id| id_text(&id));
               (target > 0).then_some(Task {
                  key,
                  target,
                  app_id: task_app.or_else(|| app_id.clone()),
                  kind: Kind::Unsupported,
               })
            })
            .collect()
      })
      .unwrap_or_default();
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
   pub sample:     Option<String>,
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

fn halt() -> String {
   crate::halt_suspended();
   "Discord has suspended quests on this account".to_owned()
}

async fn list(active: impl Fn() -> bool) -> Result<Vec<Quest>, String> {
   if crate::traffic::suspended() {
      return Err(halt());
   }
   let account = current_user();
   let response = traffic::get("/quests/@me".to_owned(), active).await?;
   if !(200..300).contains(&response.status) {
      return Err(format!("GET /quests/@me returned HTTP {}", response.status));
   }
   let root = Value::parse(&response.body)
      .ok_or_else(|| "GET /quests/@me returned a body that is not JSON".to_owned())?;
   if let Some(account) = account && let Some(until) = restricted_until(&root) {
      crate::traffic::suspend(account, until);
      return Err(halt());
   }
   FIRST_CONFIG.with_borrow_mut(|sample| *sample = None);
   // `{ "quests": [...] }` is the documented shape; a bare array is accepted
   // in case the endpoint is ever served that way.
   let items = root
      .get("quests")
      .map(|quests| quests.items())
      .unwrap_or_else(|| root.items());
   Ok(items.iter().filter_map(parse_quest).collect())
}

/// Reads the signed-in user's quests.
pub async fn fetch(active: impl Fn() -> bool) -> Result<Vec<Quest>, String> {
   list(active).await
}

/// A read-only summary of the current quest list, for `/orion debug`.
pub async fn snapshot() -> Result<Snapshot, String> {
   traffic::ready()?;
   let quests = list(|| true).await?;
   Ok(Snapshot {
      scanned:    quests.len(),
      with_tasks: quests.iter().filter(|quest| !quest.tasks.is_empty()).count(),
      runnable:   quests.iter().filter_map(pick).filter(|task| !crate::is_unsupported(task.kind)).count(),
      enrolled:   quests.iter().filter(|quest| quest.enrolled).count(),
      claimed:    quests.iter().filter(|quest| quest.claimed).count(),
      orb_quests: quests.iter().filter(|quest| quest.orbs.any()).count(),
      sample:     first_config(),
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
   candidate(
      &tasks,
      |key| key == "ACHIEVEMENT_IN_ACTIVITY",
      Kind::Achievement,
   )
   .or_else(|| candidate(&tasks, |key| key == "PLAY_ACTIVITY", Kind::Activity))
   .or_else(|| candidate(&tasks, |key| key == "WATCH_VIDEO", Kind::Video))
   .or_else(|| {
      candidate(
         &tasks,
         |key| key == "WATCH_VIDEO_ON_MOBILE",
         Kind::Video,
      )
   })
   .or_else(|| candidate(&tasks, |key| key.contains("VIDEO"), Kind::Video))
   .or_else(|| {
      candidate(&tasks, |key| key == "PLAY_ON_DESKTOP", Kind::Game)
   })
   .or_else(|| candidate(&tasks, |key| key.starts_with("PLAY"), Kind::Unsupported))
   .or_else(|| {
      candidate(&tasks, |key| key.starts_with("STREAM"), Kind::Stream)
   })
   .or_else(|| {
      candidate(&tasks, |key| key.contains("ACTIVITY"), Kind::Activity)
   })
   .or_else(|| {
      quest
         .tasks
         .iter()
         .find(|task| blocked(&task.key))
         .cloned()
   })
}

/// A JSON string for `sealed`, or `null` when there is none.
fn sealed_json(sealed: Option<&str>) -> String {
   sealed.map_or_else(|| "null".to_owned(), quoted)
}

/// JSON-escapes `"`, `\` and control characters, then wraps the text in quotes.
fn quoted(text: &str) -> String {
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
/// uses one try so a rate limit never stalls the scan, and the caller sets a
/// cooldown from Discord's `retry_after`. With `verbose`, each phase is logged.
pub async fn enroll(quest: &Quest, verbose: bool, account: u64) -> Result<Response, String> {
   let body = format!(
      "{{\"location\":11,\"is_targeted\":false,\"metadata_sealed\":null,\"traffic_metadata_sealed\":{}}}",
      sealed_json(quest.sealed.as_deref())
   );
   if verbose {
      crate::log_info(&format!(
         "enroll {}: sending {} bytes",
         quest.name,
         body.len()
      ));
   }
   let response = send_once(
      account,
      WriteMethod::Post,
      &format!("/quests/{}/enroll", quest.id),
      Some(body),
      || {
         crate::tick_active()
            && !crate::paused(&quest.id, &quest.name)
            && crate::Options::load().auto_enroll
      },
   )
   .await?;
   if verbose {
      crate::log_info(&format!("enroll {}: HTTP {}", quest.name, response.status));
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
   body
      .get("completed_at")
      .or_else(|| body.get("completedAt"))
      .is_some_and(|at| non_null(&at))
}

fn parse_progress(response: &Response, key: &str, fallbacks: &[&str]) -> Progress {
   let body = Value::parse(&response.body);
   let value = body
      .as_ref()
      .and_then(|body| progress_value(body, key, fallbacks));
   let completed = body.as_ref().is_some_and(completed_at);
   Progress {
      value,
      completed,
      status: response.status,
   }
}

/// Posts video progress. `timestamp` is seconds into the video.
pub async fn video(id: &str, key: &str, timestamp: f64) -> Result<Progress, String> {
   let body = format!("{{\"timestamp\":{timestamp:.6}}}");
   let account = current_user().ok_or("no confirmed account for the video-progress post")?;
   let response = send_once(
      account,
      WriteMethod::Post,
      &format!("/quests/{id}/video-progress"),
      Some(body),
      || crate::game_active(id, account),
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
   id: &str,
   key: &str,
   stream_key: &str,
   app_id: Option<&str>,
   terminal: bool,
) -> Result<Progress, String> {
   let body = format!(
      "{{\"stream_key\":{},\"application_id\":{},\"terminal\":{terminal}}}",
      quoted(stream_key),
      quoted(app_id.unwrap_or(""))
   );
   let account = current_user().ok_or("no confirmed account for the heartbeat post")?;
   let response = send_once(
      account,
      WriteMethod::Post,
      &format!("/quests/{id}/heartbeat"),
      Some(body),
      || crate::game_active(id, account),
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
   id: &str,
   key: &str,
   app_id: &str,
   account: u64,
   terminal: bool,
) -> Result<Progress, String> {
   let body = format!(
      "{{\"application_id\":{},\"terminal\":{terminal}}}",
      quoted(app_id)
   );
   let response = send_once(
      account,
      WriteMethod::Post,
      &format!("/quests/{id}/heartbeat"),
      Some(body),
      || crate::game_active(id, account),
   )
   .await?;
   Ok(parse_progress(&response, key, &[]))
}

fn parse_claim(response: &Response) -> Claim {
   let Some(body) = Value::parse(&response.body) else {
      return Claim {
         claimed: false,
         captcha: false,
         message: None,
      };
   };
   let claimed = body
      .get("claimed_at")
      .or_else(|| body.get("claimedAt"))
      .is_some_and(|at| non_null(&at));
   let captcha = [
      "captcha_key",
      "captcha_sitekey",
      "captchaKey",
      "captchaSitekey",
   ]
   .iter()
   .any(|key| body.get(key).is_some_and(|value| non_null(&value)));
   let message = body.get("message").and_then(|message| message.text());
   Claim {
      claimed,
      captcha,
      message,
   }
}

/// Claims the reward.
pub async fn claim(quest: &Quest) -> Result<Claim, String> {
   let body = format!(
      "{{\"platform\":0,\"location\":11,\"is_targeted\":false,\"metadata_sealed\":null,\"traffic_metadata_sealed\":{}}}",
      sealed_json(quest.sealed.as_deref())
   );
   let account = current_user().ok_or("no confirmed account for the claim")?;
   let response = send_once(
      account,
      WriteMethod::Post,
      &format!("/quests/{}/claim-reward", quest.id),
      Some(body),
      || {
         crate::tick_active()
            && !crate::paused(&quest.id, &quest.name)
            && crate::Options::load().try_to_claim_reward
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
/// channel of the first guild.
/// The one stream key failure that another walk would repeat.
pub const NO_CHANNEL: &str = "no DM or voice channel to build a stream key from";

/// Builds a key from a DM or a voice channel, asking `active` before each read.
pub async fn stream_key(active: impl Fn(u64) -> bool) -> Result<String, String> {
   let Some(me) = current_user() else {
      return Err("no signed-in user to build a stream key for".to_owned());
   };
   let response = traffic::get("/users/@me/channels".to_owned(), || active(me)).await?;
   if !(200..300).contains(&response.status) {
      return Err(format!(
         "GET /users/@me/channels returned HTTP {}",
         response.status
      ));
   }
   let channels = Value::parse(&response.body)
      .ok_or_else(|| "GET /users/@me/channels returned a body that is not JSON".to_owned())?;
   if let Some(id) = channel_id(&channels.items(), 1) {
      return Ok(format!("call:{id}:{me}"));
   }
   let response = traffic::get("/users/@me/guilds".to_owned(), || active(me)).await?;
   if !(200..300).contains(&response.status) {
      return Err(format!(
         "GET /users/@me/guilds returned HTTP {}",
         response.status
      ));
   }
   let guilds = Value::parse(&response.body)
      .ok_or_else(|| "GET /users/@me/guilds returned a body that is not JSON".to_owned())?;
   let mut unread = false;
   for guild in guilds
      .items()
      .into_iter()
      .filter_map(|guild| guild.get("id").and_then(|id| id_text(&id)))
      .take(20)
   {
      let response = traffic::get(format!("/guilds/{guild}/channels"), || active(me)).await?;
      if response.status == 429 {
         return Err("GET guild channels returned HTTP 429".to_owned());
      }
      let channels = Value::parse(&response.body).filter(|_| (200..300).contains(&response.status));
      let Some(channels) = channels else {
         unread = true;
         continue;
      };
      if let Some(id) = channel_id(&channels.items(), 2) {
         return Ok(format!("guild:{guild}:{id}:{me}"));
      }
   }
   if unread {
      return Err("no voice channel found, and some guilds could not be read".to_owned());
   }
   Err(NO_CHANNEL.to_owned())
}

#[cfg(test)]
mod tests {
   use crate::{Engine, run_state, fixtures::item, host::{self, run}, quest, traffic};
   use std::pin::pin;

   const CLEAR: &str = r#"{"quests":[],"quest_enrollment_blocked_until":null}"#;
   const SUSPENDED: &str = r#"{"quests":[],"quest_access_suspended_until":"2099-01-01T00:00:00+00:00"}"#;
   const BLOCKED: &str = r#"{"quests":[],"quest_enrollment_blocked_until":"2099-01-01T00:00:00.123000+00:00"}"#;
   const UNREADABLE: &str = r#"{"quests":[],"quest_access_suspended_until":"later"}"#;
   const BRIEF: &str = r#"{"quests":[],"quest_access_suspended_until":"1970-01-01T00:01:00+00:00"}"#;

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
      run_state().engine.set(Engine::Running);
      run_state().begin_tick();
   }

   /// Every entry point that can reach a quest route.
   fn drive_every_quest_call(id: u64) {
      running_quest();
      // Enroll and claim leave only while their settings are on.
      host::with(|h| for key in ["autoEnroll", "tryToClaimReward"] {
         h.settings.insert(key.into(), crate::sunbird::plugin::settings::Value::Switch(true));
      });
      let quest = quest::Quest { id: "q".into(), name: "Quest".into(), enrolled: true, completed: true,
         claimed: false, orbs: quest::Orbs::default(), tasks: Vec::new(), progress: Vec::new(), sealed: None, expires: None };
      let _ = run(quest::fetch(|| true));
      let _ = run(quest::snapshot());
      let _ = run(quest::enroll(&quest, false, id));
      let _ = run(quest::video("q", "WATCH_VIDEO", 1.0));
      let _ = run(quest::heartbeat("q", "PLAY_ACTIVITY", "call:1:7", None, false));
      let _ = run(quest::play("q", "PLAY_ON_DESKTOP", "1", id, false));
      let _ = run(quest::claim(&quest));
   }

   #[test]
   fn a_suspension_response_is_followed_by_no_quest_requests() {
      for (id, body) in [(8, SUSPENDED), (9, BLOCKED), (10, UNREADABLE)] {
         account(id);
         answer(body);
         host::with(|h| { h.events.clear(); h.banners.clear(); });
         run_state().engine.set(Engine::Running);
         assert!(run(quest::fetch(|| true)).is_err(), "{body}: the scan must report the restriction");
         assert!(run_state().engine.get() == Engine::Stopped, "{body}: the queue must stop");
         assert!(host::with(|h| h.banners.iter().any(|t| t.contains("suspended"))), "{body}");
         host::with(|h| h.clock += 3_600_000);
         run_state().engine.set(Engine::Running);
         drive_every_quest_call(id);
         assert_eq!(sent(), ["GET /quests/@me"], "{body}");
      }
   }

   #[test]
   fn a_write_queued_before_the_suspension_response_is_dropped() {
      account(7);
      answer(CLEAR);
      running_quest();
      run(quest::video("q", "WATCH_VIDEO", 1.0)).unwrap();
      host::with(|h| { h.events.clear(); h.sleep_held = true; });
      let mut queued = pin!(quest::video("q", "WATCH_VIDEO", 2.0));
      assert!(host::poll(queued.as_mut()).is_pending());
      answer(SUSPENDED);
      assert!(run(quest::fetch(|| true)).is_err());
      host::with(|h| h.sleep_held = false);
      assert!(matches!(host::poll(queued.as_mut()), std::task::Poll::Ready(Err(_))));
      assert_eq!(sent(), ["GET /quests/@me"]);
   }

   #[test]
   fn requests_resume_after_the_suspension_ends_and_other_accounts_are_unaffected() {
      account(7);
      answer(BRIEF);
      assert!(run(quest::fetch(|| true)).is_err());
      account(8);
      answer(CLEAR);
      assert!(run(quest::fetch(|| true)).is_ok());
      account(7);
      assert!(run(quest::fetch(|| true)).is_err());
      host::with(|h| h.clock = 61_000);
      assert!(run(quest::fetch(|| true)).is_ok());
      assert!(!traffic::suspended());
   }

   #[test]
   fn a_null_restriction_changes_nothing() {
      account(7);
      answer(CLEAR);
      run_state().engine.set(Engine::Running);
      assert!(run(quest::fetch(|| true)).is_ok());
      drive_every_quest_call(7);
      assert!(sent().len() > 7, "sent: {:?}", sent());
      assert!(run_state().engine.get() == Engine::Running);
   }
}

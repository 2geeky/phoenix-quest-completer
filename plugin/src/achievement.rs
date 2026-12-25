//! `ACHIEVEMENT_IN_ACTIVITY`: OAuth authorize, proxy ticket, then the two
//! discordsays POSTs, with the grant cleanup the upstream plugin performs.

use crate::{
   host::{
      discord_write::WriteMethod,
      runtime::current_user,
      http::{
         Method as HttpMethod,
         Request as HttpRequest,
         fetch,
      },
      json::{
         Kind,
         Value,
      },
      log::{
         Level,
         write,
      },
   },
   traffic::{self, STOPPED, send_once},
};

/// Upstream's authorize body. The fake location context keeps Discord from
/// needing a real guild channel to start the OAuth flow.
const AUTHORIZE_BODY: &str = concat!(
   "{\"permissions\":\"0\",\"authorize\":true,\"integration_type\":1,",
   "\"location_context\":{\"guild_id\":\"10000\",\"channel_id\":\"10000\",\"channel_type\":10000}}",
);

/// Runs the bypass for `quest_id`/`app_id`, expecting `target` progress.
pub async fn bypass(quest_id: &str, app_id: &str, target: i64) -> Result<(), String> {
   if app_id.is_empty() || !app_id.bytes().all(|byte| byte.is_ascii_digit()) {
      return Err(format!(
         "application id {app_id:?} is not numeric, refusing the OAuth flow"
      ));
   }
   // Upstream refuses to create a grant it cannot attribute, because it
   // snapshots and revokes OAuth state around the flow.
   let Some(account) = current_user() else {
      return Err("no confirmed Discord account, refusing to create an OAuth grant".to_owned());
   };
   // A pause, a stop, an account switch or turning the bypass off ends the chain.
   let active = || crate::game_active(quest_id, account) && crate::Options::load().achievement_bypass;
   // An unreadable snapshot aborts the flow: authorizing without knowing which
   // grants predate it would leave behind a grant cleanup cannot identify.
   let before = snapshot(app_id, &active).await?;
   check_account(account, "before authorization")?;
   // An authorize that never left created no grant, so there is none to revoke.
   let code = match authorize(account, app_id, &active).await {
      Err(err) if err == STOPPED => return Err(err),
      code => code,
   };
   let result = match code {
      Ok(code) => chain(account, quest_id, app_id, &code, target, &active).await,
      Err(err) => Err(err),
   };
   cleanup(app_id, &before, account).await;
   result
}

/// The proxy ticket through to the progress POST. Cleanup runs after this
/// returns, success or failure, because the grant exists once authorize is sent.
async fn chain(
   account: u64,
   quest_id: &str,
   app_id: &str,
   code: &str,
   target: i64,
   active: &impl Fn() -> bool,
) -> Result<(), String> {
   let ticket = proxy_ticket(account, app_id, active).await?;
   if !active() { return Err(STOPPED.to_owned()); }
   let referrer = format!(
      "https://{app_id}.discordsays.com/?instance_id=example-cl-instance&platform=desktop&discord_proxy_ticket={ticket}"
   );
   let token = discordsays_authorize(quest_id, app_id, code, &referrer).await?;
   if !active() { return Err(STOPPED.to_owned()); }
   report_progress(quest_id, app_id, &token, &referrer, target).await
}

/// The signed-in account is unchanged, or an error naming the boundary.
fn check_account(account: u64, stage: &str) -> Result<(), String> {
   match current_user() {
      Some(current) if current == account => Ok(()),
      Some(_) => Err(format!(
         "the Discord account changed {stage}, stopping the OAuth flow"
      )),
      None => Err(format!(
         "account identity is unavailable {stage}, refusing to touch OAuth state"
      )),
   }
}

/// Every grant id `app_id` already held. Any read or parse failure aborts the
/// flow: without a snapshot, cleanup cannot tell new grants from old ones.
async fn snapshot(app_id: &str, active: &impl Fn() -> bool) -> Result<Vec<String>, String> {
   let response = traffic::get("/oauth2/tokens".to_owned(), active).await?;
   if !(200..300).contains(&response.status) {
      return Err(format!(
         "could not snapshot OAuth grants: HTTP {}",
         response.status
      ));
   }
   let tokens = Value::parse(&response.body)
      .ok_or_else(|| "could not snapshot OAuth grants: body is not JSON".to_owned())?;
   if tokens.kind() != Kind::Array {
      return Err("could not snapshot OAuth grants: body is not an array".to_owned());
   }
   let mut ids = Vec::new();
   for grant in tokens.items() {
      if grant_application(&grant).as_deref() == Some(app_id)
         && let Some(id) = text(&grant, &["id"])
      {
         ids.push(id);
      }
   }
   Ok(ids)
}

/// Runs the OAuth authorize and returns the `code` from its redirect location.
async fn authorize(account: u64, app_id: &str, active: &impl Fn() -> bool) -> Result<String, String> {
   let path = format!(
      "/oauth2/authorize?response_type=code&client_id={app_id}&scope=identify%20applications.commands%20applications.entitlements"
   );
   let response = send_once(account, WriteMethod::Post, &path, Some(AUTHORIZE_BODY.to_owned()), active).await?;
   if !(200..300).contains(&response.status) {
      return Err(format!("authorize returned HTTP {}", response.status));
   }
   let location = Value::parse(&response.body)
      .and_then(|body| text(&body, &["location"]))
      .unwrap_or_default();
   code_from(&location).ok_or_else(|| "authorize returned no code".to_owned())
}

/// Exchanges the grant for the discordsays proxy ticket.
async fn proxy_ticket(account: u64, app_id: &str, active: &impl Fn() -> bool) -> Result<String, String> {
   let path = format!("/applications/{app_id}/proxy-tickets");
   let response = send_once(account, WriteMethod::Post, &path, Some("{}".to_owned()), active).await?;
   if response.status == 403 && error_code(&response.body) == Some(50165) {
      return Err("quest is age-gated or delisted".to_owned());
   }
   if !(200..300).contains(&response.status) {
      return Err(format!("proxy ticket returned HTTP {}", response.status));
   }
   Value::parse(&response.body)
      .and_then(|body| text(&body, &["ticket"]))
      .ok_or_else(|| "proxy ticket missing".to_owned())
}

/// Both activity POSTs carry the same headers, as upstream's do. Only the token
/// differs: it is empty until the activity has issued one.
fn activity_headers(token: &str, quest_id: &str, referrer: &str) -> Vec<(String, String)> {
   [
      ("X-Auth-Token", token),
      ("X-Discord-Quest-ID", quest_id),
      ("Referer", referrer),
      ("Content-Type", "application/json"),
   ]
   .map(|(name, value)| (name.to_owned(), value.to_owned()))
   .to_vec()
}

/// Authorizes the activity session and returns the token it hands back.
async fn discordsays_authorize(
   quest_id: &str,
   app_id: &str,
   code: &str,
   referrer: &str,
) -> Result<String, String> {
   let response = fetch(HttpRequest {
      method:  HttpMethod::Post,
      url:     format!("https://{app_id}.discordsays.com/.proxy/acf/authorize"),
      headers: activity_headers("", quest_id, referrer),
      body:    Some(format!("{{\"code\":{}}}", quoted(code)).into_bytes()),
   })
   .await?;
   if !(200..300).contains(&response.status) {
      return Err(format!(
         "discordsays authorize returned HTTP {}",
         response.status
      ));
   }
   let body = String::from_utf8_lossy(&response.body);
   Value::parse(&body)
      .and_then(|body| text(&body, &["token"]))
      .ok_or_else(|| "discordsays authorize returned no token".to_owned())
}

/// Reports the target progress for the quest.
async fn report_progress(
   quest_id: &str,
   app_id: &str,
   token: &str,
   referrer: &str,
   target: i64,
) -> Result<(), String> {
   let response = fetch(HttpRequest {
      method:  HttpMethod::Post,
      url:     format!("https://{app_id}.discordsays.com/.proxy/acf/quest/progress"),
      headers: activity_headers(token, quest_id, referrer),
      body:    Some(
         format!("{{\"progress\":{target},\"quest_id\":{}}}", quoted(quest_id)).into_bytes(),
      ),
   })
   .await?;
   if !(200..300).contains(&response.status) {
      return Err(progress_error(response.status));
   }
   Ok(())
}

fn progress_error(status: u16) -> String {
   let mut message = format!("discordsays progress returned HTTP {status}");
   if (500..600).contains(&status) {
      message.push_str(" · turn off achievement bypass");
   }
   message
}

/// Deletes the grants that appeared since `before`, ignoring every failure but
/// stopping if the account changes mid-cleanup.
async fn cleanup(app_id: &str, before: &[String], account: u64) {
   if !cleanup_allowed(account, "before cleanup") {
      return;
   }
   // Cleanup runs after a stop too, but never against another account.
   let same_account = || current_user() == Some(account);
   let Ok(response) = traffic::get("/oauth2/tokens".to_owned(), same_account).await else {
      return;
   };
   if !(200..300).contains(&response.status) {
      return;
   }
   let Some(tokens) = Value::parse(&response.body) else {
      return;
   };
   if tokens.kind() != Kind::Array {
      return;
   }
   if !cleanup_allowed(account, "after listing") {
      return;
   }
   for grant in tokens.items() {
      if grant_application(&grant).as_deref() != Some(app_id) {
         continue;
      }
      let Some(id) = text(&grant, &["id"]) else {
         continue;
      };
      if before.contains(&id) {
         continue;
      }
      if !cleanup_allowed(account, "before a delete") {
         return;
      }
      let path = format!("/oauth2/tokens/{id}");
      match send_once(account, WriteMethod::Delete, &path, None, || true).await {
         Ok(answer) if (200..300).contains(&answer.status) => {},
         Ok(answer) => write(
            Level::Warn,
            &format!(
               "phoenix-quests: grant cleanup {id} returned HTTP {}",
               answer.status
            ),
         ),
         Err(err) => write(
            Level::Warn,
            &format!("phoenix-quests: grant cleanup {id}: {err}"),
         ),
      }
   }
}

/// Whether cleanup may still touch OAuth state, logging why not.
fn cleanup_allowed(account: u64, stage: &str) -> bool {
   match check_account(account, stage) {
      Ok(()) => true,
      Err(err) => {
         write(Level::Warn, &format!("phoenix-quests: {err}"));
         false
      },
   }
}

/// The application a grant belongs to, as `application.id` or `application_id`.
fn grant_application(grant: &Value) -> Option<String> {
   text(grant, &["application", "id"]).or_else(|| text(grant, &["application_id"]))
}

/// The `code` query parameter of a redirect location, undecoded.
fn code_from(location: &str) -> Option<String> {
   let (_, query) = location.split_once('?')?;
   query
      .split('&')
      .find_map(|pair| pair.strip_prefix("code="))
      .filter(|code| !code.is_empty())
      .map(str::to_owned)
}

/// The numeric `code` of a JSON error body.
fn error_code(body: &str) -> Option<i64> {
   Value::parse(body)?.get("code")?.integer()
}

fn field(value: &Value, path: &[&str]) -> Option<Value> {
   let (first, rest) = path.split_first()?;
   let next = value.get(first)?;
   if rest.is_empty() {
      Some(next)
   } else {
      field(&next, rest)
   }
}

fn text(value: &Value, path: &[&str]) -> Option<String> {
   field(value, path)?.text().filter(|text| !text.is_empty())
}

/// JSON text for `text`, quoted and escaped.
fn quoted(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         '\u{8}' => out.push_str("\\b"),
         '\u{c}' => out.push_str("\\f"),
         ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::host;

   #[test]
   fn progress_names_the_quest_and_activity_like_authorize_does() {
      host::with(|host| host.replies = [(200, r#"{"token":"token"}"#.to_owned()), (200, String::new())].into());
      let referrer = "https://9.discordsays.com/";
      let token = host::run(discordsays_authorize("7", "9", "code", referrer)).unwrap();
      host::run(report_progress("7", "9", &token, referrer, 1)).unwrap();
      let sent = host::with(|host| host.headers.clone());
      for name in ["X-Discord-Quest-ID", "Referer"] {
         let value = |headers: &[(String, String)]| {
            headers.iter().find(|header| header.0 == name).map(|header| header.1.clone())
         };
         assert!(value(&sent[0]).is_some());
         assert_eq!(value(&sent[1]), value(&sent[0]), "{name}");
      }
   }

   #[test]
   fn server_errors_suggest_disabling_the_bypass() {
      for status in [500, 503, 599] {
         assert_eq!(
            progress_error(status),
            format!("discordsays progress returned HTTP {status} · turn off achievement bypass")
         );
      }
   }

   #[test]
   fn other_errors_keep_their_original_message() {
      assert_eq!(progress_error(403), "discordsays progress returned HTTP 403");
   }
}

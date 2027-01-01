//! The opt-in route for `ACHIEVEMENT_IN_ACTIVITY`: authorize the quest's
//! application, take a proxy ticket, then report to the activity's own server.
//! Discord cannot tell which grant this made, so none is listed or deleted here.

use crate::{
   host::{
      discord::Response,
      discord_write::WriteMethod,
      http::{fetch, Method, Request},
      json::Value,
   },
   quest::quoted,
   traffic::{self, Lease},
};

/// The location only has to be well formed: no real channel takes part.
const AUTHORIZE_BODY: &str = concat!(
   "{\"permissions\":\"0\",\"authorize\":true,\"integration_type\":1,",
   "\"location_context\":{\"guild_id\":\"10000\",\"channel_id\":\"10000\",\"channel_type\":10000}}",
);

/// Discord's error code for an age-gated or delisted application.
const UNAVAILABLE: i64 = 50165;

/// Why the chain ended. No message holds a code, a ticket, a token or an ID.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
   /// Cancelled before the authorization was sent, so nothing has changed.
   Unsent,
   /// Cancelled after the authorization was sent.
   Cancelled,
   /// The report went out and its answer was lost.
   Unanswered,
   Refused(String),
}

impl From<traffic::Error> for Failure {
   fn from(err: traffic::Error) -> Self {
      match err {
         traffic::Error::Cancelled => Self::Cancelled,
         err => Self::Refused(err.to_string()),
      }
   }
}

fn refused(text: &str) -> Failure {
   Failure::Refused(text.to_owned())
}

/// Runs the chain once. `live` is checked before every request. `Ok` means that
/// the activity accepted the report, not that Discord completed the quest.
/// `authorized` is called as soon as Discord has accepted the grant.
pub async fn bypass(
   lease: Lease,
   quest_id: &str,
   app_id: &str,
   target: i64,
   live: impl Fn() -> bool,
   authorized: impl FnOnce(),
) -> Result<(), Failure> {
   // The ID becomes part of a host name.
   if app_id.is_empty() || !app_id.bytes().all(|byte| byte.is_ascii_digit()) {
      return Err(refused("the quest names no valid application"));
   }
   let path = format!(
      "/oauth2/authorize?response_type=code&client_id={app_id}&scope=identify%20applications.commands%20applications.entitlements"
   );
   let body = Some(AUTHORIZE_BODY.to_owned());
   let response = match traffic::send_once(lease, WriteMethod::Post, &path, body, &live).await {
      Err(traffic::Error::Cancelled) => return Err(Failure::Unsent),
      answer => answer?,
   };
   accepted("the authorization", response.status)?;
   authorized();
   let code = text(&response.body, "location")
      .and_then(|location| code_from(&location))
      .ok_or_else(|| refused("the authorization returned no code"))?;

   let path = format!("/applications/{app_id}/proxy-tickets");
   let response = traffic::send_once(lease, WriteMethod::Post, &path, Some("{}".to_owned()), &live).await?;
   if unavailable(&response) {
      return Err(refused("the activity is age-gated or delisted"));
   }
   accepted("the proxy ticket", response.status)?;
   let ticket = text(&response.body, "ticket").ok_or_else(|| refused("Discord returned no proxy ticket"))?;

   let activity = Activity { lease, quest_id, app_id, ticket: &ticket };
   let body = format!("{{\"code\":{}}}", quoted(&code));
   let (status, body) = activity.post("authorize", "", body, &live).await?
      .ok_or_else(|| refused("the activity did not answer"))?;
   accepted("the activity", status)?;
   let token = text(&body, "token").ok_or_else(|| refused("the activity returned no token"))?;

   let body = format!("{{\"progress\":{target},\"quest_id\":{}}}", quoted(quest_id));
   let (status, _) = activity.post("quest/progress", &token, body, &live).await?
      .ok_or(Failure::Unanswered)?;
   accepted("the activity", status)
}

/// The quest's activity, as its own server sees this session.
struct Activity<'a> {
   lease:    Lease,
   quest_id: &'a str,
   app_id:   &'a str,
   ticket:   &'a str,
}

impl Activity<'_> {
   /// The status and the body, or `None` when no answer came back.
   async fn post(
      &self,
      route: &str,
      token: &str,
      body: String,
      live: &impl Fn() -> bool,
   ) -> Result<Option<(u16, String)>, Failure> {
      if !self.lease.valid() || !live() {
         return Err(Failure::Cancelled);
      }
      traffic::ready()?;
      let origin = format!("https://{}.discordsays.com", self.app_id);
      let referrer = format!(
         "{origin}/?instance_id=example-cl-instance&platform=desktop&discord_proxy_ticket={}",
         self.ticket
      );
      let headers = [
         ("X-Auth-Token", token),
         ("X-Discord-Quest-ID", self.quest_id),
         ("Referer", &referrer),
         ("Content-Type", "application/json"),
      ];
      // A transport error can quote the address, so its text is dropped.
      Ok(fetch(Request {
         method:  Method::Post,
         url:     format!("{origin}/.proxy/acf/{route}"),
         headers: headers.map(|(name, value)| (name.to_owned(), value.to_owned())).to_vec(),
         body:    Some(body.into_bytes()),
      })
      .await
      .ok()
      .map(|response| (response.status, String::from_utf8_lossy(&response.body).into_owned())))
   }
}

fn accepted(step: &str, status: u16) -> Result<(), Failure> {
   if (200..300).contains(&status) {
      Ok(())
   } else {
      Err(Failure::Refused(format!("{step} answered HTTP {status}")))
   }
}

fn unavailable(response: &Response) -> bool {
   response.status == 403
      && Value::parse(&response.body)
         .and_then(|body| body.get("code"))
         .and_then(|code| code.integer())
         == Some(UNAVAILABLE)
}

/// The non-empty text `name` of a JSON object.
fn text(body: &str, name: &str) -> Option<String> {
   Value::parse(body)?.get(name)?.text().filter(|text| !text.is_empty())
}

/// The `code` query parameter of a redirect location, undecoded.
fn code_from(location: &str) -> Option<String> {
   let (_, query) = location.split_once('?')?;
   query
      .split(['&', '#'])
      .find_map(|pair| pair.strip_prefix("code="))
      .filter(|code| !code.is_empty())
      .map(str::to_owned)
}

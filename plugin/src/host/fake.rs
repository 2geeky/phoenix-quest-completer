//! An in-memory host for native tests. Types come from the real WIT bindings.
//! Only the functions and the resources, which trap off wasm, are replaced.

use crate::sunbird::plugin::settings;
use std::{
   cell::RefCell,
   collections::{BTreeMap, VecDeque},
   future::poll_fn,
   rc::{Rc, Weak},
   task::Poll,
};
#[cfg(test)]
use std::{
   future::Future,
   pin::{Pin, pin},
   task::{Context, Waker},
};

/// What the fake host holds and what the plugin did to it.
pub struct State {
   pub settings: BTreeMap<String, settings::Value>,
   pub clock:   u64,
   pub user:    Option<u64>,
   pub storage: BTreeMap<String, String>,
   pub toasts:  Vec<String>,
   pub banners: Vec<String>,
   /// The header and body of the open floating panel.
   pub float: Option<(ui::Node, ui::Node)>,
   /// A build without floating panels.
   pub float_refused: bool,
   pub events:  Vec<String>,
   /// Answers for Discord and HTTP calls, in call order.
   pub replies: VecDeque<(u16, String)>,
   /// While set, those calls stay in flight.
   pub held: bool,
   /// Every request the plugin sent, with the clock time it left.
   pub requests: Vec<(u64, String)>,
   /// Answers a call when `replies` is empty.
   pub server: Option<fn(&str) -> (u16, String)>,
   /// Clock time a Discord read takes.
   pub read_ms: u64,
   /// Headers of each HTTP request, in call order.
   pub headers: Vec<Vec<(String, String)>>,
   /// While set, a sleep does not return.
   pub sleep_held: bool,
   /// While set, hiding activity or starting a game session stays in flight.
   pub hide_held: bool,
   pub session_held: bool,
   pub hide_fails: bool,
   pub session_fails: bool,
   pub sound_fails: bool,
   /// The account that signs in between hiding and the session start.
   pub switch_before_session: Option<u64>,
   /// The accounts that asked to hide, to start a session, and that got one.
   pub hide_calls: Vec<u64>,
   pub session_calls: Vec<u64>,
   pub publications: Vec<u64>,
   /// Game sessions that live protections share.
   #[cfg(feature = "presence")]
   protection: Weak<discord_write::Protection>,
}

impl Default for State {
   fn default() -> Self {
      Self {
         settings: BTreeMap::new(),
         // Not zero, which the plugin reads as "never".
         clock:   1_000,
         user:    None,
         storage: BTreeMap::new(),
         toasts:  Vec::new(),
         banners: Vec::new(),
         float: None,
         float_refused: false,
         events:  Vec::new(),
         replies: VecDeque::new(),
         held:    false,
         requests: Vec::new(),
         server:  None,
         read_ms: 0,
         headers: Vec::new(),
         sleep_held: false,
         hide_held: false,
         session_held: false,
         hide_fails: false,
         session_fails: false,
         sound_fails: false,
         switch_before_session: None,
         hide_calls: Vec::new(),
         session_calls: Vec::new(),
         publications: Vec::new(),
         #[cfg(feature = "presence")]
         protection: Weak::new(),
      }
   }
}

/// A saved setting, `None` until a test sets one.
pub fn setting(key: &str) -> settings::Value {
   with(|state| state.settings.get(key).cloned()).unwrap_or(settings::Value::None)
}

// One host per test thread.
thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// Drives a future the fake host answers at once.
#[cfg(test)]
pub fn run<T>(future: impl Future<Output = T>) -> T {
   let mut future = pin!(future);
   match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
      Poll::Ready(value) => value,
      Poll::Pending => panic!("the fake host never answered"),
   }
}

/// Polls a future that the fake host may hold in flight.
#[cfg(test)]
pub fn poll<T>(future: Pin<&mut impl Future<Output = T>>) -> Poll<T> {
   future.poll(&mut Context::from_waker(Waker::noop()))
}

/// Stays in flight while `held` is set.
async fn gate(held: fn(&State) -> bool) {
   poll_fn(|_| if with(|state| held(state)) { Poll::Pending } else { Poll::Ready(()) }).await;
}

/// Reads or changes the fake host of this test thread.
pub fn with<R>(change: impl FnOnce(&mut State) -> R) -> R {
   STATE.with_borrow_mut(change)
}

fn event(text: impl Into<String>) {
   with(|state| state.events.push(text.into()));
}

/// For destructors, which can run while this thread tears its state down.
fn drop_event(text: &str) {
   let _ = STATE.try_with(|state| state.borrow_mut().events.push(text.to_owned()));
}

/// The same conversions the `plugin` attribute adds, so `?` works natively.
macro_rules! into_string {
   ($($error:ty),*) => {
      $(
         impl From<$error> for String {
            fn from(err: $error) -> Self {
               err.name().to_owned()
            }
         }
      )*
   };
}

into_string!(
   crate::sunbird::plugin::ui::UiError,
   crate::sunbird::plugin::storage::StorageError,
   crate::sunbird::plugin::commands::CommandError,
   crate::sunbird::plugin::discord::RequestError,
   crate::sunbird::plugin::gateway::GatewayError
);

impl From<crate::sunbird::plugin::http::FetchError> for String {
   fn from(err: crate::sunbird::plugin::http::FetchError) -> Self {
      format!("{err:?}")
   }
}

async fn reply(call: String) -> Option<(u16, String)> {
   event(call.clone());
   with(|state| state.requests.push((state.clock, call.clone())));
   gate(|state| state.held).await;
   // The server runs outside the borrow, so it can change the host while its
   // request is still in flight.
   let (queued, server) = with(|state| (state.replies.pop_front(), state.server));
   queued.or_else(|| server.map(|server| server(&call)))
}

pub mod discord {
   pub use crate::sunbird::plugin::discord::{RequestError, Response};

   pub async fn get(path: String) -> Result<Response, RequestError> {
      super::with(|state| state.clock += state.read_ms);
      super::reply(format!("GET {path}"))
         .await
         .map(|(status, body)| Response { status, body })
         .ok_or(RequestError::Network)
   }
}

pub mod discord_write {
   pub use crate::sunbird::plugin::discord_write::{Write, WriteMethod};
   use super::{discord::{RequestError, Response}, drop_event, event, gate, with};
   use std::rc::Rc;

   #[cfg(feature = "presence")]
   /// Restores the activity setting when the last owner drops it.
   pub(super) struct Protection {
      account: u64,
   }

   #[cfg(feature = "presence")]
   impl Drop for Protection {
      fn drop(&mut self) {
         drop_event("restore");
      }
   }

   #[cfg(feature = "presence")]
   pub struct ActivitySuppression {
      protection: Rc<Protection>,
   }

   #[cfg(feature = "presence")]
   pub struct GameSession {
      _protection: Option<Rc<Protection>>,
   }

   #[cfg(feature = "presence")]
   impl Drop for GameSession {
      fn drop(&mut self) {
         drop_event("close");
      }
   }

   pub async fn send(request: Write) -> Result<Response, RequestError> {
      let body = request.body.unwrap_or_default();
      super::reply(format!("{:?} {} {body}", request.method, request.path))
         .await
         .map(|(status, body)| Response { status, body })
         .ok_or(RequestError::Network)
   }

   #[cfg(feature = "presence")]
   pub async fn suppress_game_activity_for(account: u64) -> Result<ActivitySuppression, String> {
      with(|state| state.hide_calls.push(account));
      gate(|state| state.hide_held).await;
      with(|state| {
         if state.user != Some(account) || state.hide_fails {
            return Err("unavailable".to_owned());
         }
         let protection = state.protection.upgrade()
            .filter(|protection| protection.account == account)
            .unwrap_or_else(|| {
               state.events.push("hide".to_owned());
               let protection = Rc::new(Protection { account });
               state.protection = Rc::downgrade(&protection);
               protection
            });
         Ok(ActivitySuppression { protection })
      })
   }

   #[cfg(feature = "presence")]
   async fn start(account: u64, protection: Option<Rc<Protection>>) -> Result<GameSession, String> {
      with(|state| state.session_calls.push(account));
      event("start");
      gate(|state| state.session_held).await;
      with(|state| {
         if state.user != Some(account) || state.session_fails {
            return Err("unavailable".to_owned());
         }
         state.publications.push(account);
         Ok(())
      })?;
      Ok(GameSession { _protection: protection })
   }

   #[cfg(feature = "presence")]
   pub async fn start_game_session(_application: u64) -> Result<GameSession, String> {
      start(with(|state| state.user).ok_or("missing identity")?, None).await
   }

   #[cfg(feature = "presence")]
   pub async fn start_game_session_protected(
      _application: u64,
      held: &ActivitySuppression,
   ) -> Result<GameSession, String> {
      let account = held.protection.account;
      with(|state| {
         if let Some(user) = state.switch_before_session {
            state.user = Some(user);
         }
         if state.user != Some(account) {
            return Err("wrong account".to_owned());
         }
         Ok(())
      })?;
      start(account, Some(Rc::clone(&held.protection))).await
   }
}

pub mod http {
   pub use crate::sunbird::plugin::http::{FetchError, Method, Request, Response};

   pub async fn fetch(request: Request) -> Result<Response, FetchError> {
      super::with(|state| state.headers.push(request.headers.clone()));
      super::reply(format!("{:?} {}", request.method, request.url))
         .await
         .map(|(status, body)| Response { status, headers: Vec::new(), body: body.into_bytes() })
         .ok_or(FetchError::Timeout)
   }
}

pub mod commands {
   pub use crate::sunbird::plugin::commands::*;
   use crate::sunbird::plugin::types::Icon;

   pub struct Command;

   pub fn declare_command(
      _tag: u32,
      name: &str,
      _description: &str,
      _icon: Option<Icon>,
      _shape: &CommandShape,
   ) -> Result<Command, DeclareError> {
      super::event(format!("declare {name}"));
      Ok(Command)
   }
}

pub mod types {
   pub use crate::sunbird::plugin::types::*;
}

pub mod ui {
   pub use crate::sunbird::plugin::ui::*;
   use super::{event, with};
   use std::{cell::RefCell, rc::Rc};

   pub struct UserPanel;

   impl UserPanel {
      pub fn update(&self, panel: Option<&Panel>) {
         event(format!("panel {}", panel.map_or("none", |panel| &panel.title)));
      }
   }

   /// A node of a plugin tree. A clone is the same node.
   #[derive(Clone)]
   pub struct Node(Rc<RefCell<FakeNode>>);

   struct FakeNode {
      tag: u32,
      text: String,
      children: Vec<Node>,
   }

   fn described(component: &Component) -> String {
      match component {
         Component::Text(text) => text.value.clone(),
         Component::Button(button) => format!("[{}]", button.label),
         _ => String::new(),
      }
   }

   impl Node {
      pub fn create(tag: u32, component: &Component) -> Result<Self, UiError> {
         Ok(Self(Rc::new(RefCell::new(FakeNode { tag, text: described(component), children: Vec::new() }))))
      }

      pub fn create_progress(tag: u32, progress: &Progress) -> Result<Self, UiError> {
         let node = FakeNode { tag, text: format!("bar {}", progress.label), children: Vec::new() };
         Ok(Self(Rc::new(RefCell::new(node))))
      }

      pub fn update(&self, component: &Component) -> Result<(), UiError> {
         self.0.borrow_mut().text = described(component);
         Ok(())
      }

      pub fn update_progress(&self, progress: &Progress) -> Result<(), UiError> {
         self.0.borrow_mut().text = format!("bar {}", progress.label);
         Ok(())
      }

      pub fn insert(&self, child: &Node, _before: Option<&Node>) {
         self.0.borrow_mut().children.push(child.clone());
      }

      pub fn remove(&self, child: &Node) {
         self.0.borrow_mut().children.retain(|kept| !Rc::ptr_eq(&kept.0, &child.0));
      }

      /// Every text the tree shows, in order.
      pub fn texts(&self) -> Vec<String> {
         let node = self.0.borrow();
         let own = (!node.text.is_empty()).then(|| node.text.clone());
         own.into_iter().chain(node.children.iter().flat_map(Node::texts)).collect()
      }

      /// The tag of the button with this label.
      pub fn button(&self, label: &str) -> Option<u32> {
         let node = self.0.borrow();
         if node.text == format!("[{label}]") {
            return Some(node.tag);
         }
         node.children.iter().find_map(|child| child.button(label))
      }
   }

   /// An open floating panel. Dropping it closes the panel, as in the host.
   pub struct Mounted;

   impl Drop for Mounted {
      fn drop(&mut self) {
         let _ = super::STATE.try_with(|state| state.borrow_mut().float = None);
      }
   }

   pub fn open_floating_panel(
      _title: &str,
      _panel: FloatingPanel,
      root: &Node,
      header: Option<&Node>,
   ) -> Result<Mounted, UiError> {
      with(|state| {
         if state.float_refused {
            return Err(UiError::NotFoundInThisBuild);
         }
         state.float = header.map(|header| (header.clone(), root.clone()));
         Ok(Mounted)
      })
   }

   pub fn add_user_panel(_panel: Option<&Panel>) -> Result<UserPanel, UiError> {
      Ok(UserPanel)
   }

   pub fn notify(title: &str, body: Option<&str>, sticky: bool) {
      assert!(sticky, "errors must stay until the user closes them");
      with(|state| state.banners.push(format!("{title}: {}", body.unwrap_or_default())));
   }

   pub fn toast(text: &str) {
      with(|state| state.toasts.push(text.to_owned()));
   }

   #[cfg(feature = "presence")]
   pub fn play_sound(cue: Sound) -> Result<(), UiError> {
      event(format!("sound {cue:?}"));
      if with(|state| state.sound_fails) { Err(UiError::Refused) } else { Ok(()) }
   }
}

pub mod runtime {
   use super::{event, with};

   pub fn current_user() -> Option<u64> {
      with(|state| state.user)
   }

   pub fn now() -> u64 {
      with(|state| state.clock)
   }

   pub async fn sleep(ms: u32) {
      super::gate(|state| state.sleep_held).await;
      with(|state| state.clock += u64::from(ms));
   }

   pub fn defer(tag: u32, id: u64) {
      event(format!("defer {tag} {id}"));
   }
}

pub mod log {
   pub use crate::sunbird::plugin::log::Level;

   pub fn write(_level: Level, text: &str) {
      super::event(format!("log {text}"));
   }
}

pub mod storage {
   pub use crate::sunbird::plugin::storage::StorageError;
   use super::with;

   pub fn get(key: &str) -> Option<String> {
      with(|state| state.storage.get(key).cloned())
   }

   pub fn set(key: &str, json: &str) -> Result<(), StorageError> {
      with(|state| state.storage.insert(key.to_owned(), json.to_owned()));
      Ok(())
   }
}

pub mod json {
   pub use crate::sunbird::plugin::json::Kind;
   use serde_json::Value as Json;

   pub struct Value(Json);

   impl Value {
      pub fn parse(text: &str) -> Option<Self> {
         serde_json::from_str(text).ok().map(Self)
      }

      pub fn kind(&self) -> Kind {
         match self.0 {
            Json::Null => Kind::Null,
            Json::Bool(_) => Kind::Boolean,
            Json::Number(_) => Kind::Number,
            Json::String(_) => Kind::Text,
            Json::Array(_) => Kind::Array,
            Json::Object(_) => Kind::Object,
         }
      }

      pub fn get(&self, key: &str) -> Option<Self> {
         self.0.get(key).cloned().map(Self)
      }

      pub fn items(&self) -> Vec<Self> {
         self.0.as_array().into_iter().flatten().cloned().map(Self).collect()
      }

      pub fn entries(&self) -> Vec<(String, Self)> {
         self.0
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| (key.clone(), Self(value.clone())))
            .collect()
      }

      pub fn boolean(&self) -> Option<bool> {
         self.0.as_bool()
      }

      pub fn number(&self) -> Option<f64> {
         self.0.as_f64()
      }

      pub fn integer(&self) -> Option<i64> {
         self.0.as_i64().or_else(|| self.0.as_str()?.parse().ok())
      }

      pub fn unsigned(&self) -> Option<u64> {
         self.0.as_u64().or_else(|| self.0.as_str()?.parse().ok())
      }

      pub fn text(&self) -> Option<String> {
         self.0.as_str().map(str::to_owned)
      }
   }
}

//! Every host call goes through this module. A wasm build takes them from the
//! SDK bindings. A native build, which only runs the tests, takes a fake host.

#[cfg(target_arch = "wasm32")]
pub use crate::sunbird::plugin::{
   commands, discord, discord_write, host as runtime, http, json, log, storage, types, ui,
};

#[cfg(not(target_arch = "wasm32"))]
mod fake;
#[cfg(not(target_arch = "wasm32"))]
pub use fake::*;

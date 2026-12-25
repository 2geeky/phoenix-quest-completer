//! Account-scoped Variety progress.

use crate::sunbird::plugin::{json::Value, storage};

pub const TARGET: usize = 101;
const KEY_PREFIX: &str = "variety-progress:";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
   pub games: Vec<u64>,
   pub count: usize,
}

fn key(account: u64) -> String { format!("{KEY_PREFIX}{account}") }

pub fn load(account: u64) -> State {
   let Some(text) = storage::get(&key(account)) else { return State::default(); };
   let Some(root) = Value::parse(&text) else { return State::default(); };
   let mut games = Vec::new();
   if let Some(items) = root.get("games") {
      for item in items.items() {
         let Some(id) = item.unsigned().filter(|id| *id != 0) else { continue };
         if !games.contains(&id) { games.push(id); }
      }
   }
   let stored = root.get("count").and_then(|value| value.unsigned())
      .and_then(|count| usize::try_from(count).ok()).unwrap_or(0);
   State { count: stored.max(games.len()).min(TARGET), games }
}

pub fn save(account: u64, games: &[u64], count: usize) -> Result<(), String> {
   let mut body = format!(r#"{{"count":{},"games":["#, count.min(TARGET));
   for (index, id) in games.iter().filter(|id| **id != 0).enumerate() {
      if index > 0 { body.push(','); }
      body.push_str(&id.to_string());
   }
   body.push_str("]}");
   storage::set(&key(account), &body).map_err(|_| "could not save Variety progress".to_owned())
}

pub fn count_setting(value: f64) -> usize {
   if !value.is_finite() || value <= 0.0 { return 0; }
   value.floor().clamp(0.0, TARGET as f64) as usize
}

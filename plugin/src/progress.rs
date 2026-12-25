//! Account-scoped badge progress: the game IDs already sent.

use crate::sunbird::plugin::{json::Value, storage};

/// The key predates the badge command and stays, so earlier progress counts.
const KEY_PREFIX: &str = "variety-progress:";

fn key(account: u64) -> String { format!("{KEY_PREFIX}{account}") }

pub fn load(account: u64) -> Vec<u64> {
   let Some(root) = storage::get(&key(account)).and_then(|text| Value::parse(&text)) else { return Vec::new(); };
   let Some(items) = root.get("games") else { return Vec::new(); };
   items.items().iter().filter_map(Value::unsigned).filter(|id| *id != 0).collect()
}

pub fn save(account: u64, games: &[u64]) -> Result<(), String> {
   let ids: Vec<String> = games.iter().map(u64::to_string).collect();
   let body = format!(r#"{{"games":[{}]}}"#, ids.join(","));
   storage::set(&key(account), &body).map_err(|_| "could not save badge progress".to_owned())
}

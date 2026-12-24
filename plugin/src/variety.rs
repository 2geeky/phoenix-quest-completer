//! Discord's detectable game catalog used by the `/orion variety` runner.

use crate::sunbird::plugin::{
   http::{fetch, Method, Request},
   json::Value,
};

pub const CATALOG_URL: &str = "https://cdn.discordapp.com/detectables/games.json";
pub const TARGET_GAMES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
   pub id: u64,
   pub name: String,
}

fn id(entry: &Value) -> Option<u64> {
   entry
      .get("id")
      .and_then(|value| value.text().or_else(|| value.integer().map(|number| number.to_string())))
      .and_then(|text| text.parse::<u64>().ok())
      .filter(|id| *id != 0)
}

pub fn parse(body: &str) -> Result<Vec<Game>, String> {
   let root = Value::parse(body).ok_or_else(|| "game catalog is not valid JSON".to_owned())?;
   let mut games = Vec::new();
   for entry in root.items() {
      let Some(id) = id(&entry) else { continue };
      if games.iter().any(|game: &Game| game.id == id) { continue; }
      let name = entry
         .get("name")
         .and_then(|value| value.text())
         .filter(|name| !name.is_empty())
         .unwrap_or_else(|| format!("Game {id}"));
      games.push(Game { id, name });
   }
   if games.is_empty() {
      return Err("game catalog contains no usable titles".to_owned());
   }
   Ok(games)
}

pub async fn load() -> Result<Vec<Game>, String> {
   let response = fetch(Request {
      method: Method::Get,
      url: CATALOG_URL.to_owned(),
      headers: vec![],
      body: None,
   })
   .await
   .map_err(|error| format!("game catalog request failed: {error:?}"))?;
   if response.status != 200 {
      return Err(format!("game catalog returned HTTP {}", response.status));
   }
   parse(&String::from_utf8_lossy(&response.body))
}

pub fn shuffle(games: &mut [Game], mut seed: u64) {
   for index in (1..games.len()).rev() {
      seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
      games.swap(index, (seed as usize) % (index + 1));
   }
}

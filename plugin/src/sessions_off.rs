//! `sessions` for upstream Sunbird, which has no local game session or sound
//! imports. Quest credit comes from REST, so every cue and session is a no-op.

pub fn clear() {}
pub async fn prepare(_id: &str, _app: u64, _account: u64) {}
pub fn started() {}
pub fn completed(_id: &str) {}
pub fn failed() {}
pub fn badge_failed() {}
pub fn badge_finished() {}
pub async fn sync() {}

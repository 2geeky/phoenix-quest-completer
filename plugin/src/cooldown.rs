use crate::sunbird::plugin::storage;

pub fn until(account: Option<u64>) -> u64 {
   account.and_then(|account| storage::get(&format!("enroll-after:{account}")))
      .and_then(|value| value.parse().ok()).unwrap_or(0)
}

pub fn record(account: u64, deadline: u64) -> Result<(), String> {
   storage::set(&format!("enroll-after:{account}"), &deadline.to_string())
      .map_err(|_| "could not save enrollment cooldown".to_owned())
}

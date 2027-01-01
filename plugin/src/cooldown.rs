//! The enrollment deadline of each account.

use std::{cell::RefCell, collections::BTreeMap};

use crate::host::storage;

thread_local! {
   /// Holds a deadline that storage would not take.
   static MEMORY: RefCell<BTreeMap<u64, u64>> = const { RefCell::new(BTreeMap::new()) };
}

pub fn until(account: Option<u64>) -> u64 {
   account.map_or(0, |account| {
      let stored = storage::get(&format!("enroll-after:{account}"))
         .and_then(|value| value.parse().ok()).unwrap_or(0);
      MEMORY.with_borrow(|memory| memory.get(&account).copied()).unwrap_or(0).max(stored)
   })
}

/// Keeps the longest deadline, in memory first.
pub fn record(account: u64, deadline: u64) -> Result<(), String> {
   let deadline = deadline.max(until(Some(account)));
   MEMORY.with_borrow_mut(|memory| memory.insert(account, deadline));
   storage::set(&format!("enroll-after:{account}"), &deadline.to_string())
      .map_err(|_| "could not save enrollment cooldown".to_owned())
}

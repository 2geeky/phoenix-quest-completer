use crate::*;

/// Why a scan was not accepted.
pub(crate) enum Missed {
   /// The request was cancelled before it was sent.
   Skipped,
   /// Discord asked to wait, which is not a failure.
   Limited,
   Failed(String),
}

impl From<String> for Missed {
   fn from(reason: String) -> Self {
      Self::Failed(reason)
   }
}

impl From<quest::ReadError> for Missed {
   fn from(err: quest::ReadError) -> Self {
      match err {
         quest::ReadError::Traffic(traffic::Error::Cancelled) => Self::Skipped,
         quest::ReadError::Traffic(traffic::Error::Limited(_)) => Self::Limited,
         err => Self::Failed(err.to_string()),
      }
   }
}

pub(crate) async fn refresh(lease: traffic::Lease) -> Result<bool, Missed> {
   let account = lease.account();
   let quests = quest::fetch(lease, tick_active).await?;
   if !tick_active() { return Ok(false); }
   if current_user() != Some(account) {
      return Err("account changed during quest scan".to_owned().into());
   }
   let options = Options::load();
   let stamp = now();
   let mut active_list = run_state().queue(|active| active.clone());
   active_list.retain(|item| item.done || quests.iter().any(|quest| quest.id == item.id));

   let mut with_tasks = 0usize;
   let mut runnable = 0usize;
   let mut enrolled_count = 0usize;
   let mut claimed_count = 0usize;
   let mut newly_completed = Vec::new();
   let mut pending = false;
   for (index, quest) in quests.iter().enumerate() {
      if !quest.tasks.is_empty() {
         with_tasks += 1;
      }
      if quest.enrolled {
         enrolled_count += 1;
      }
      if quest.claimed {
         claimed_count += 1;
         // Claimed elsewhere: nothing is left to post.
         if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
            active.claimed = true;
            active.done = true;
            active.completed = true;
         }
      }
      if !quest.claimed && paused(&quest.id, &quest.name) { pending = true; }
      if quest.claimed || skipped(&quest.id) || paused(&quest.id, &quest.name) {
         continue;
      }
      let Some(task) = quest::pick(quest) else {
         continue;
      };
      runnable += usize::from(!is_unsupported(task.kind));
      if options.orb_quests_only && !quest.orbs.any() {
         continue;
      }
      if is_unsupported(task.kind) {
         let note = unsupported_reason(&task.key);
         if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
            active.orbs = quest.orbs;
            active.key = task.key;
            active.kind = task.kind;
            active.completed = quest.completed;
            if !active.done {
               active.note = note.to_owned();
            }
         } else {
            active_list.push(Active {
               id: quest.id.clone(),
               name: quest.name.clone(),
               key: task.key,
               target: task.target,
               app_id: task.app_id,
               kind: task.kind,
               started: false,
               opened: false,
               progress: 0,
               next_due: u64::MAX,
               last_post: stamp,
               video_suspended_at: None,
               failures: 0,
               done: false,
               completed: quest.completed,
               earlier: quest.completed,
               claimed: false,
               claim_attempted: false,
               orbs: quest.orbs,
               sealed: quest.sealed.clone(),
               expires: quest.expires,
               note: note.to_owned(),
            });
         }
         continue;
      }

      let mut enrolled = quest.enrolled;
      if !enrolled && !quest.completed && options.auto_enroll {
         // Discord's enroll route is one shared bucket. A 429 answers for every
         // quest, so wait out its `retry_after` without holding up the scan or
         // the quests already enrolled.
         if now() < cooldown::until(current_user()) {
            pending = true;
            continue;
         }
         let response = quest::enroll(lease, quest, options.verbose).await;
         if let Ok(response) = &response && response.status == 429 {
            let wait = traffic::cooldown(response).unwrap_or(60_000);
            cooldown::record(account, now().saturating_add(wait))?;
         }
         if !tick_active() { return Ok(false); }
         if current_user() != Some(account) {
            return Err("account changed during enrollment".to_owned().into());
         }
         match response {
            Ok(response) if (200..300).contains(&response.status) => enrolled = true,
            Ok(response) if matches!(response.status, 403 | 404 | 410) => {
               run_state().skip(quest.id.clone());
               continue;
            },
            Ok(response) if response.status == 429 => {
               pending = true;
               let wait = traffic::cooldown(&response).unwrap_or(60_000);
               log(
                  Level::Warn,
                  &format!(
                     "enroll {}: rate limited, next enroll in {}s",
                     quest.name,
                     wait.div_ceil(1_000)
                  ),
               );
               continue;
            },
            Ok(response) => {
               log(
                  Level::Warn,
                  &format!("enroll {} returned HTTP {}", quest.name, response.status),
               );
            },
            Err(err) => log(Level::Warn, &format!("enroll {}: {err}", quest.name)),
         }
      }
      if !enrolled {
         pending |= options.auto_enroll && !quest.completed;
         continue;
      }

      let progress = progress_of(quest, &task.key);
      if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
         active.name = quest.name.clone();
         active.orbs = quest.orbs;
         active.expires = quest.expires;
         active.key = task.key.clone();
         active.target = task.target;
         active.app_id = task.app_id.clone();
         active.kind = task.kind;
         active.progress = active.progress.max(progress);
         if quest.completed {
            if !active.completed { newly_completed.push(short_name(&active.name, 24)); }
            active.done = true;
            active.completed = true;
            active.note = "completed".to_owned();
         }
      } else {
         active_list.push(Active {
            id: quest.id.clone(),
            name: quest.name.clone(),
            key: task.key,
            target: task.target,
            app_id: task.app_id,
            kind: task.kind,
            started: false,
            opened: false,
            progress,
            next_due: stamp + 1_500 + (index as u64 % 3) * 1_200,
            last_post: stamp,
            video_suspended_at: None,
            failures: 0,
            done: quest.completed,
            completed: quest.completed,
            earlier: quest.completed,
            claimed: quest.claimed,
            claim_attempted: false,
            orbs: quest.orbs,
            sealed: quest.sealed.clone(),
            expires: quest.expires,
            note: if quest.completed {
               "completed".to_owned()
            } else {
               String::new()
            },
         });
      }
   }
   run_state().last_scan.set(stamp);
   run_state().queue(|current| {
      for item in &mut active_list {
         if let Some(latest) = current.iter().find(|latest| latest.id == item.id) {
            item.preserve_slot_state(latest);
         }
      }
   });
   run_state().set_queue(active_list);
   // Announced after the queue keeps them, so a rescan cannot repeat one.
   if options.notify {
      for name in newly_completed {
         toast(&format!("Completed · {name}"));
      }
   }
   let queued = run_state().queue(Vec::len);
   log(
      Level::Info,
      &format!(
         "scan: {} quests, {with_tasks} with tasks, {runnable} runnable, \
          {enrolled_count} enrolled, {claimed_count} claimed, {queued} queued",
         quests.len()
      ),
   );
   if with_tasks == 0 && !quests.is_empty() && let Some(sample) = quest::first_config() {
      log(Level::Warn, &format!("scan sample: {sample}"));
   }
   Ok(!pending)
}

pub(crate) async fn claim_done() {
   if !Options::load().try_to_claim_reward {
      return;
   }
   let pending = run_state().queue(|active_list| {
      active_list
         .iter()
         .filter(|item| item.done && item.completed && !item.claimed)
         .filter(|item| !item.claim_attempted && !paused(&item.id, &item.name))
         .cloned()
         .collect::<Vec<_>>()
   });
   let Some(lease) = traffic::Lease::current() else { return; };
   for active in pending {
      run_state().queue_mut(|active_list| {
         if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
            item.claim_attempted = true;
         }
      });
      let quest = quest::Quest {
         id: active.id.clone(),
         name: active.name.clone(),
         enrolled: true,
         completed: true,
         claimed: false,
         orbs: active.orbs,
         tasks: Vec::new(),
         progress: Vec::new(),
         sealed: active.sealed.clone(),
         expires: active.expires,
      };
      let result = quest::claim(lease, &quest).await;
      // A claim that never left is tried again after a resume.
      if matches!(result, Err(traffic::Error::Cancelled)) {
         run_state().queue_mut(|active_list| {
            if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
               item.claim_attempted = false;
            }
         });
         if tick_active() { continue; }
      }
      if !tick_active() { return; }
      match result {
         Ok(claim) if claim.claimed => {
            run_state().queue_mut(|active_list| {
               if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
                  item.claimed = true;
                  item.note = "claimed".to_owned();
               }
            });
            if Options::load().notify {
               toast(&format!("Claimed · {}", short_name(&active.name, 24)));
            }
         },
         Ok(claim) if claim.captcha => {
            done(&active.id, "claim needs a captcha", false);
         },
         Ok(claim) => {
            done(
               &active.id,
               claim.message.as_deref().unwrap_or("claim failed"),
              false,
            );
         },
         Err(err) => done(&active.id, &err.to_string(), false),
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::{fixtures::item, host::{self, run}};

   #[test]
   fn a_completion_seen_by_a_scan_is_announced_once() {
      host::with(|h| h.user = Some(11));
      run_state().account.set(Some(11));
      run_state().engine.set(Engine::Running);
      run_state().begin_tick();
      run_state().set_queue(vec![item("1", quest::Kind::Video)]);
      let listed = r#"{"quests":[{"id":"1","config":{"task_config_v2":{"tasks":{"WATCH_VIDEO":{"target":10}}}},"user_status":{"enrolled_at":"2026-01-01T00:00:00Z","completed_at":"2026-01-01T00:00:00Z"}}]}"#;
      host::with(|h| h.replies = [(200, listed.to_owned()), (200, listed.to_owned())].into());
      assert!(run(refresh(traffic::Lease::current().unwrap())).is_ok());
      assert_eq!(host::with(|h| h.toasts.clone()), ["Completed · 1"]);
      assert!(run(refresh(traffic::Lease::current().unwrap())).is_ok());
      assert_eq!(host::with(|h| h.toasts.len()), 1);
   }
}

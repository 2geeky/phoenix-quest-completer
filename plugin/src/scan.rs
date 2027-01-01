use crate::*;

/// Why a scan was not accepted.
pub(crate) enum Missed {
   /// The request was cancelled, so its result is not used.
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
   let quest::Listing { mut quests, unreadable, repeated } = quest::fetch(lease, tick_active).await?;
   if !tick_active() { return Ok(false); }
   if current_user() != Some(account) {
      return Err("account changed during quest scan".to_owned().into());
   }
   let options = Options::load();
   let stamp = now();
   let mut active_list = run_state().queue(|active| active.clone());
   // The rows this list allows work on.
   let mut listed: Vec<String> = Vec::new();

   // Neither copy of a repeated id can be trusted over the other. A duplicate
   // gets a row to show why only where the run would work on the quest.
   for (index, quest) in quests.iter().enumerate() {
      if repeated.contains(&quest.id) && !active_list.iter().any(|item| item.id == quest.id)
         && !quest.claimed && !paused(&quest.id, &quest.name)
         && !(options.orb_quests_only && !quest.orbs.any())
         && (quest.enrolled || !quest.completed && options.enrolls() && !skipped(&quest.id))
         && let Some(task) = quest::pick(quest)
         && !is_unsupported(task.kind)
      {
         let new = row(quest, task, index, stamp);
         active_list.push(run_state().recall(&quest.id).filter(|old| old.same_task(&new)).unwrap_or(new));
      }
   }
   quests.retain(|quest| !repeated.contains(&quest.id));

   let mut with_tasks = 0usize;
   let mut runnable = 0usize;
   let mut enrolled_count = 0usize;
   let mut claimed_count = 0usize;
   let mut newly_completed = Vec::new();
   let mut signup = false;
   let mut filtered = false;
   for (index, quest) in quests.iter().enumerate() {
      if !quest.tasks.is_empty() {
         with_tasks += 1;
      }
      if quest.enrolled {
         enrolled_count += 1;
      }
      if quest.claimed {
         claimed_count += 1;
         listed.push(quest.id.clone());
         // Claimed elsewhere: nothing is left to post.
         if let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id) {
            // A confirmed claim clears what an earlier attempt reported.
            let settled = active.unconfirmed || active.claim_attempted && !active.claimed;
            active.claimed = true;
            active.confirm();
            if settled {
               active.note = "claimed".to_owned();
            }
         }
         continue;
      }
      // A completion settles an unconfirmed row, whatever the filters say now.
      if quest.completed
         && let Some(active) = active_list.iter_mut().find(|item| item.id == quest.id && item.unconfirmed)
      {
         listed.push(quest.id.clone());
         newly_completed.push(short_name(&active.name, 24));
         active.confirm();
         active.orbs = quest.orbs;
         active.sealed = quest.sealed.clone();
         active.expires = quest.expires;
         active.withheld = None;
         continue;
      }
      let held = paused(&quest.id, &quest.name);
      let Some(task) = quest::pick(quest) else {
         continue;
      };
      let unsupported = is_unsupported(task.kind);
      runnable += usize::from(!held && !unsupported);
      if options.orb_quests_only && !quest.orbs.any() {
         continue;
      }
      let existing = active_list.iter().position(|item| item.id == quest.id);
      let mut enrolled = quest.enrolled;
      if held {
         // A filter holds the run open only over work the run would otherwise do.
         filtered |= !quest.completed && !unsupported
            && (quest.enrolled || options.enrolls() && !skipped(&quest.id));
         // A paused row follows the list. A quest not queued yet stays out.
         if existing.is_none() { continue; }
      }
      // A skipped quest is never enrolled again, but runs if the server lists it as enrolled.
      else if !unsupported && !enrolled && !quest.completed && options.enrolls() && !skipped(&quest.id) {
         // Discord's enroll route is one shared bucket. A 429 answers for every
         // quest, so wait out its `retry_after` without holding up the scan or
         // the quests already enrolled.
         if run_state().signups_stopped.get().is_some() || now() < cooldown::until(current_user()) {
            signup = true;
            continue;
         }
         let response = quest::enroll(lease, quest, options.verbose).await;
         let accepted = response.as_ref().is_ok_and(|response| (200..300).contains(&response.status));
         // A sent signup may have been received, so a run sends one per quest.
         if lease.holds()
            && !matches!(response, Err(traffic::Error::Limited(_) | traffic::Error::Cancelled))
         {
            run_state().skip(quest.id.clone());
         }
         if matches!(response, Err(traffic::Error::Limited(u64::MAX))) && lease.holds() {
            let reason = "Discord sent an enrollment limit with no reachable end. This run signs up no more quests.";
            log(Level::Warn, reason);
            run_state().signups_stopped.set(Some(reason));
         }
         if !tick_active() { return Ok(false); }
         if current_user() != Some(account) {
            return Err("account changed during enrollment".to_owned().into());
         }
         match response {
            Ok(_) if accepted => enrolled = true,
            Ok(response) => log(Level::Warn, &format!("enroll returned HTTP {}", response.status)),
            Err(err) => {
               signup |= matches!(err, traffic::Error::Limited(_));
               log(Level::Warn, &format!("enroll: {err}"));
            },
         }
         // A filter set while the signup waited holds this quest too.
         filtered |= !enrolled && !skipped(&quest.id) && paused(&quest.id, &quest.name);
      }
      if !enrolled && !unsupported {
         continue;
      }

      listed.push(quest.id.clone());
      let mut next = row(quest, task, index, stamp);
      // The same task goes on from where it is, also one that left the list and
      // came back. Another one starts anew.
      let old = existing.map(|at| active_list[at].clone()).or_else(|| run_state().recall(&quest.id));
      if let Some(old) = old {
         // A claim is never sent twice for one quest.
         next.claim_attempted = old.claim_attempted;
         if !old.same_task(&next) && old.claim_attempted {
            // The claim's result stays with the quest, whatever its task is now.
            next.claimed |= old.claimed;
            if !next.claimed && !unsupported {
               next.note.clone_from(&old.note);
            }
         }
         if old.same_task(&next) {
            let mut kept = old.clone();
            kept.name = next.name;
            kept.orbs = next.orbs;
            kept.expires = next.expires;
            kept.sealed = next.sealed;
            if kept.withheld.take().is_some() {
               kept.failures = 0;
            }
            if next.progress > kept.progress {
               kept.failures = 0;
               kept.credit(next.progress, stamp);
            }
            if quest.completed && !kept.completed {
               if !unsupported { newly_completed.push(short_name(&kept.name, 24)); }
               kept.confirm();
            }
            next = kept;
         }
      }
      match existing {
         Some(at) => active_list[at] = next,
         None => active_list.push(next),
      }
   }

   // A row the list does not allow keeps no claim on the run: an unfinished one
   // goes, unless the list cannot be read for it, and a finished one is history.
   let anonymous = unreadable.iter().any(Option::is_none);
   // An unfinished row that stays withheld must not hold the run open forever.
   let mut given_up = Vec::new();
   active_list.retain_mut(|item| {
      if listed.contains(&item.id) { return true; }
      let reason = if repeated.contains(&item.id) {
         "listed more than once in the quest list"
      } else if unreadable.iter().flatten().any(|id| *id == item.id) || anonymous {
         "its entry in the quest list cannot be read"
      } else if item.done {
         "no longer in the quest list"
      } else {
         run_state().depart(item.clone(), stamp);
         return false;
      };
      item.withheld = Some(reason);
      if !item.done && !item.completed {
         item.failures = item.failures.saturating_add(1);
         if item.failures >= MAX_FAILURES {
            given_up.push((item.id.clone(), reason));
         }
      }
      true
   });
   run_state().last_scan.set(stamp);
   run_state().queue(|current| {
      for item in &mut active_list {
         if let Some(latest) = current.iter().find(|latest| latest.id == item.id) {
            item.preserve_slot_state(latest);
         }
      }
   });
   run_state().set_queue(active_list);
   for (id, reason) in given_up {
      done(&id, reason, false);
   }
   run_state().held.set(match (signup, filtered) {
      (true, _) => Held::Signup,
      (false, true) => Held::Filter,
      (false, false) => Held::Nothing,
   });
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
         "scan: {} quests, {} unreadable, {with_tasks} with tasks, {runnable} runnable, \
          {enrolled_count} enrolled, {claimed_count} claimed, {queued} queued",
         quests.len(),
         unreadable.len()
      ),
   );
   Ok(!(signup || filtered))
}

/// A new row for what the list says about `quest`.
fn row(quest: &quest::Quest, task: quest::Task, index: usize, stamp: u64) -> Active {
   let unsupported = is_unsupported(task.kind);
   let progress = if unsupported { 0 } else { progress_of(quest, &task.key) };
   let note = if unsupported {
      unsupported_reason(&task.key)
   } else if quest.completed {
      "completed"
   } else {
      ""
   };
   Active {
      id: quest.id.clone(),
      name: quest.name.clone(),
      key: task.key,
      target: task.target,
      app_id: task.app_id,
      kind: task.kind,
      started: false,
      opened: false,
      progress,
      next_due: if unsupported { u64::MAX } else { stamp + 1_500 + (index as u64 % 3) * 1_200 },
      last_post: stamp,
      video_suspended_at: None,
      failures: 0,
      credited_at: None,
      done: quest.completed && !unsupported,
      completed: quest.completed,
      unconfirmed: false,
      bypass_tried: false,
      earlier: quest.completed,
      claimed: quest.claimed,
      claim_attempted: false,
      orbs: quest.orbs,
      sealed: quest.sealed.clone(),
      expires: quest.expires,
      note: note.to_owned(),
      withheld: None,
   }
}

/// A claim that the setting asks for and that has not been sent yet.
pub(crate) fn claim_due(item: &Active) -> bool {
   item.done && item.completed && !item.claimed && !item.claim_attempted && item.eligible()
}

pub(crate) async fn claim_done() {
   if !Options::load().try_to_claim_reward {
      return;
   }
   let pending = run_state().queue(|active_list| {
      active_list
         .iter()
         .filter(|item| claim_due(item))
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
         reward: None,
         tasks: Vec::new(),
         progress: Vec::new(),
         sealed: active.sealed.clone(),
         expires: active.expires,
      };
      if Options::load().verbose {
         log(Level::Info, "claim post");
      }
      let result = quest::claim(lease, &quest).await;
      // A claim that never left is tried again after a resume.
      let limited = matches!(result, Err(traffic::Error::Limited(_)));
      if limited || matches!(result, Err(traffic::Error::Cancelled)) {
         run_state().queue_mut(|active_list| {
            if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
               item.claim_attempted = false;
            }
         });
         if limited { return; }
         if tick_active() { continue; }
         return;
      }
      // The claim was sent, so its answer is kept also when the queue was
      // paused meanwhile. It is not sent again.
      if !lease.holds() { return; }
      let record = |note: String| run_state().queue_mut(|active_list| {
         if let Some(item) = active_list.iter_mut().find(|item| item.id == active.id) {
            item.note = note;
         }
      });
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
         Ok(claim) if claim.captcha => record("claim needs a captcha".to_owned()),
         Ok(claim) if denied(claim.status) => {
            record(format!("Discord refused the claim (HTTP {})", claim.status));
         },
         Ok(claim) => record(format!("claim not confirmed (HTTP {})", claim.status)),
         Err(err) => record(err.to_string()),
      }
      if !tick_active() { return; }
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
      let listed = r#"{"quests":[{"id":"1","config":{"application":{"id":"123"},"task_config_v2":{"tasks":{"WATCH_VIDEO":{"target":300}}}},"user_status":{"enrolled_at":"2026-01-01T00:00:00Z","completed_at":"2026-01-01T00:00:00Z"}}]}"#;
      host::with(|h| h.replies = [(200, listed.to_owned()), (200, listed.to_owned())].into());
      assert!(run(refresh(traffic::Lease::current().unwrap())).is_ok());
      assert_eq!(host::with(|h| h.toasts.clone()), ["Completed · 1"]);
      assert!(run(refresh(traffic::Lease::current().unwrap())).is_ok());
      assert_eq!(host::with(|h| h.toasts.len()), 1);
   }
}

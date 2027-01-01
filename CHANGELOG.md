# Changelog

User-visible changes, newest first. The version is the one in [Cargo.toml](plugin/Cargo.toml).

## 0.3.7 (2027-01-01)

### Before you update

- **View only** is new and on. Quests do not progress until you turn it off and run `/phoenix start` again.
- The panel's **×** now stops the run. Collapse the panel to keep quests running.
- **Achievement bypass** keeps its saved value from 0.3.6. Check it: the plugin no longer removes the app's access after a run.

### Added

- **View only** reads the quest list every five minutes and sends no quest requests.
- Notices in view only: new quests, rewards that wait, completed quests, and accepted quests about to end. **Notices for Orb quests only** and **End reminder** adjust them.
- An optional `hours` value for `/phoenix badge`.
- The Orb balance in `/phoenix status`.
- A warning at each start that runs quests.

### Changed

- Discord's quest suspensions are stored per account. Quest and badge starts are refused until the suspension ends. Start on load and automatic enrollment stay off for that account afterward.
- Desktop play quests of the same game share one session and one slot.
- The achievement bypass runs at most once per quest and run, and waits for Discord's list to confirm the quest. A failure that it could address names the setting.
- A 401 from Discord stops and clears the queue. Five failed quest list reads in a row stop it too.
- A badge run reads the quest list first and does not start if that fails.
- Private channels are no longer searched for a voice channel.

### Fixed

- The queue's time estimate stays visible while one quest retries, waits for confirmation or has no timer.
- A quest counts as completed only when Discord confirms it. An unconfirmed request is not sent again.
- Late answers from an earlier run or another account change nothing.
- **Stop** works during a rate limit, and limits longer than 24 hours are kept in full.
- A quest with an unreadable or duplicated list entry gets no requests.
- Logs and alerts no longer contain quest or account identifiers or server text.

## 0.3.6 and earlier

These versions have no changelog. See the [commit history](https://github.com/2geeky/phoenix-quest-completer/commits/main).

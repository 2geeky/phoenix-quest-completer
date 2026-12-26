# Credits and attribution

Phoenix Quests has two upstream sources. It extends an existing Rust port. It is not a clean-room rewrite.

| Project or contributor | Role |
| --- | --- |
| [OrionQuests by nyxxbit](https://github.com/nyxxbit/discord-quest-completer) | Original quest implementation and behavior that the port follows. Its MIT license names Gabriel Bertolassi. |
| [Sunbird Rust port by alunit3](https://github.com/sunbird-tools/sunbird/pull/604) | Earlier Rust/Wasm implementation used as the basis for this fork. |
| [2geeky](https://github.com/2geeky) | Maintains Phoenix Quests. Added desktop REST play, panel and cooldown fixes, regression tooling, and standalone packaging. |
| [Sunbird contributors](https://github.com/sunbird-tools/sunbird) | Host runtime, SDK, component interfaces, and plugin packager. The host remains a separate dependency. |

## License notices

Phoenix Quests is licensed under the [EUPL-1.2](../LICENSE). Copyright (c) 2026 2geeky for this fork's contributions.

Inherited code keeps its [MIT notice](../LICENSE-MIT), which names the original author. Versions published before the change to EUPL-1.2 remain available under MIT. Neither notice claims authorship of the entire Rust codebase.

The source header in [lib.rs](../plugin/src/lib.rs) retains the original OrionQuests attribution. The table above records the Rust port's lineage and this fork's role. Keep applicable upstream notices when redistributing the code or substantial portions of it.

Sunbird's license governs its separate checkout. This repository does not relicense the host or distribute its source tree.

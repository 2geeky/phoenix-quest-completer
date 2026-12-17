# Credits and attribution

Phoenix Quest Completer has two upstream sources. It extends an existing Rust port. It is not a clean-room rewrite.

| Project or contributor | Role |
| --- | --- |
| [OrionQuests by nyxxbit](https://github.com/nyxxbit/discord-quest-completer) | Original quest implementation and behavior that the port follows. Its MIT license names Gabriel Bertolassi. |
| [Sunbird Rust port by alunit3](https://github.com/sunbird-tools/sunbird/pull/604) | Earlier Rust/Wasm implementation used as the basis for this fork. |
| [2geeky](https://github.com/2geeky) | Maintains Phoenix Quest Completer. Added desktop REST play, session controls, panel and cooldown fixes, regression tooling, and standalone packaging. |
| [Sunbird contributors](https://github.com/sunbird-tools/sunbird) | Host runtime, SDK, component interfaces, and plugin packager. The host remains a separate dependency. |

## License notices

The [MIT license](../LICENSE) retains the original copyright notice. The additional 2geeky notice covers this fork's contributions. It does not replace earlier notices or claim authorship of the entire Rust codebase.

The source header in [lib.rs](../plugin/src/lib.rs) retains the original OrionQuests attribution. The table above records the Rust port's lineage and this fork's role. Keep applicable upstream notices when redistributing the code or substantial portions of it.

Sunbird's license governs its separate checkout. This repository does not relicense the host or distribute its source tree.

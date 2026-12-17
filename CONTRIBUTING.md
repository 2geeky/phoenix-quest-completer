# Contributing

Keep changes focused and explain the behavior they change. This repository contains the quest plugin. Changes to Sunbird's runtime, SDK, WIT interfaces, or platform integration belong in [Sunbird](https://github.com/sunbird-tools/sunbird).

Read the [architecture](docs/ARCHITECTURE.md) before changing task selection, scheduling, request pacing, or session cleanup. Use [the build guide](docs/BUILDING.md) for the required toolchain and test commands.

## Propose a change

1. Start a branch from the current `main`.
2. Follow the existing Rust and Python structure. Avoid unrelated formatting changes.
3. Add a small regression test when behavior changes. Use synthetic data and host stubs.
4. Run the relevant regression suites. Build the complete Wasm component when plugin code or packaging changes.
5. Update the documentation for changed commands, settings, host requirements, or limitations.
6. Open a pull request. Explain the problem, resulting behavior, checks run, and untested paths.

A native test with stubs is not a full Wasm or client test. State which layer each check covers. For live checks, name the operating system and public client build. Do not include personal account details.

Do not change a real account's settings, enroll quests, claim rewards, or create OAuth grants merely to produce test evidence without the account owner's consent. Prefer fixtures for automated tests.

## Report a bug

Open an [issue](https://github.com/2geeky/phoenix-quest-completer/issues) with:

- Plugin version and compatible Sunbird source revision.
- Operating system and Discord Phoenix build.
- Task type and relevant plugin settings.
- Steps to reproduce, expected result, and actual result.
- A short, redacted error message and whether local tests reproduce it.

Do not attach tokens, authentication headers, OAuth codes, proxy tickets, raw network captures, private messages, account identifiers, or local filesystem paths. Check screenshots for names, servers, and chats before sharing them.

Do not publish a security report that includes private data. Describe the affected boundary without the sensitive values. Use GitHub's private vulnerability reporting option if it is available for the repository.

## Attribution

Keep the [MIT notices](LICENSE) and [upstream credits](docs/CREDITS.md). Describe this project as a fork of the Rust port. Do not claim that all inherited code was written here.

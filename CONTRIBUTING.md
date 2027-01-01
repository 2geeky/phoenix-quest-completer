# Contributing

Keep changes focused and explain the behavior they change. This repository contains the quest plugin. Changes to Sunbird's runtime, SDK, WIT interfaces, or platform integration belong in [Sunbird](https://github.com/sunbird-tools/sunbird).

Read the [architecture](docs/ARCHITECTURE.md) before changing task selection, scheduling, or request pacing. Use [the build guide](docs/BUILDING.md) for the required toolchain and test commands.

## Propose a change

1. Start a branch from the current `main`.
2. Follow the existing Rust structure. Avoid unrelated formatting changes.
3. Add a small regression test when behavior changes. Use synthetic data and the fake host.
4. Run the tests. Build the complete Wasm component when plugin code or packaging changes.
5. Update the documentation for changed commands, settings, host requirements, or limitations. Add user-visible changes to the [changelog](CHANGELOG.md).
6. Open a pull request. Explain the problem, resulting behavior, checks run, and untested paths.

A native test with stubs is not a full Wasm or client test. State which layer each check covers. For live checks, name the operating system and public client build. Do not include personal account details.

Do not change a real account's settings, enroll quests, claim rewards, or create OAuth grants merely to produce test evidence without the account owner's consent. Prefer fixtures for automated tests.

## Iterate on UI design

Build locally while a design is still changing. It is faster than a CI run.

1. Run the tests and [build the component](docs/BUILDING.md#build-the-component) on your machine.
2. Commit locally. Do not push each design attempt, because every push to a pull request runs CI.
3. When the design is agreed, push once. CI then checks it on Linux and macOS.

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

Contributions are accepted under [EUPL-1.2](LICENSE). Keep the [MIT notices](LICENSE-MIT) and [upstream credits](docs/CREDITS.md). Describe this project as a fork of the Rust port. Do not claim that all inherited code was written here.

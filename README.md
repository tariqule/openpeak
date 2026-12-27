<img src="docs/images/banner.png" alt="OpenPeak. Find the AI chat where you already solved it. Works with Claude Code, Codex, Cursor, Copilot, Gemini CLI and OpenCode." width="100%">

<p align="center">
  <a href="https://github.com/tariqule/openpeak-app/actions/workflows/ci.yml"><img src="https://github.com/tariqule/openpeak-app/actions/workflows/ci.yml/badge.svg" alt="Test status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-b3315f" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/macOS_13%2B-Apple_silicon-1d282f" alt="macOS 13 or later on Apple silicon">
</p>

<p align="center">
  <a href="https://github.com/tariqule/openpeak-app/releases/download/v0.1.0/OpenPeak_0.1.0_aarch64.dmg"><b>Download for Mac (Apple silicon)</b></a> &nbsp;&nbsp;
  <a href="#install">Install</a> &nbsp;&nbsp;
  <a href="#let-your-agent-search-its-own-past">Use it from your agent</a> &nbsp;&nbsp;
  <a href="docs/status.md">Status</a>
</p>

You fixed this bug three weeks ago. The answer is in a chat with Claude Code. Or was it Codex, in another repo?

**OpenPeak puts your AI coding conversations in one private, searchable place on your Mac.** Find the old answer, reopen the chat where you left off, or hand the work to a different agent. No account, no cloud, no telemetry.

<img src="docs/images/demo.gif" alt="Typing 'login storage choice' finds a conversation about keeping sessions in Redis, opens it, and then shows project knowledge found in past chats" width="100%">

<sub>The chat it finds never uses the words "login", "storage" or "choice". All pictures show the real app with invented projects.</sub>

## What it does

### Search every tool at once

Press <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>Space</kbd> from any app. Word search works right away. Add a small local model and it also finds chats by meaning.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
  <img src="docs/images/search-light.png" alt="Search results from Claude Code, Codex and Cursor in one list" width="100%">
</picture>

### Pick up where you left off

See your latest work across every repo, and what may still be unfinished. Before OpenPeak gives you the command to reopen a chat, it checks that the folder and branch are still right.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/overview-dark.png">
  <img src="docs/images/overview-light.png" alt="The overview, with the latest conversation and a Resume button" width="100%">
</picture>

### Hand work to another agent

Started in Codex, want to finish in Claude Code? OpenPeak writes a short brief with the goal, the state of the code and the decisions you confirmed. You read it, then paste it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/handoff-dark.png">
  <img src="docs/images/handoff-light.png" alt="A brief for another agent, with the original request and the state of the code" width="100%">
</picture>

### Remember what you decided

A local model can suggest decisions, fixes and conventions from past chats. Each one quotes its source, and nothing counts until you confirm it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/memory-dark.png">
  <img src="docs/images/memory-light.png" alt="Suggested project knowledge, each with its quote and buttons to confirm or reject" width="100%">
</picture>

## Works with

| Tool | Search | Reopen the chat |
|---|---|---|
| Claude Code | Yes | Yes |
| Codex | Yes | Yes |
| Cursor | Agent transcripts | Command offered, not tested yet |
| GitHub Copilot CLI | Yes | Command offered, not tested yet |
| GitHub Copilot in VS Code | Yes | Hand off only |
| Gemini CLI | Yes, not yet tested on a real chat | Command offered, not tested yet |
| OpenCode | Most versions | Command offered, not tested yet |
| ChatGPT and Claude.ai | From an export file | Hand off only |

## Private by design

- **It stays on your Mac.** OpenPeak goes online only to download a model, and only when you press Download.
- **Encrypted.** Conversations and search indexes are stored with SQLCipher. The key is in your keychain or behind your passphrase.
- **You approve first.** Nothing is read until you say yes, and your original files are never changed.
- **Models are locked in.** They run in the macOS sandbox and cannot open connections.

## Install

**[Download OpenPeak 0.1.0 for Mac (.dmg)](https://github.com/tariqule/openpeak-app/releases/download/v0.1.0/OpenPeak_0.1.0_aarch64.dmg)** · Apple silicon (M1 or newer) · macOS 13 or later

1. Open the downloaded DMG and drag OpenPeak into Applications.
2. Eject the disk image and open OpenPeak from Applications.
3. Create a workspace and choose which histories to import.

This early build is ad hoc signed and has not been notarized by Apple. If macOS cannot verify the developer, check the [release checksum](https://github.com/tariqule/openpeak-app/releases/tag/v0.1.0) and read [Apple’s guidance](https://support.apple.com/en-us/102445). If you trust the app, choose **System Settings → Privacy & Security → Open Anyway** after trying to launch it.

You can also [build from source](#build-it).

## Let your agent search its own past

OpenPeak includes an MCP server, so an agent can look up what you already solved:

```sh
/Applications/OpenPeak.app/Contents/MacOS/openpeak projects      # find the project's number
claude mcp add openpeak -- /Applications/OpenPeak.app/Contents/MacOS/openpeak mcp --project 3
```

The agent can read only that project, and only while your workspace is open. Use `--all` instead of `--project` to allow everything. What the agent reads is sent to its provider like the rest of its conversation. OpenPeak hides secrets it recognizes, but it cannot recognize them all.

## How good are the local models?

They are optional, free to use and need no account. In our test, search by meaning put the right chat first for 44 of 48 questions, against 22 with words only. The recommended model found 61% of the facts worth remembering, and about four in ten of its suggestions were not worth keeping. That is why you confirm each one.

The test chats were written and labeled by an AI, so treat this as a good sign and not proof. [Full numbers and method](docs/intelligence-evaluation.md).

To use them, open **Settings → Local intelligence**, or use the command line:

```sh
alias openpeak=/Applications/OpenPeak.app/Contents/MacOS/openpeak
openpeak models                                       # sizes, memory and what is recommended here
openpeak models --install qwen3-embedding-0.6b        # search by meaning
openpeak models --install qwen3.5-4b                  # suggestions from your conversations
openpeak study                                        # read them now
openpeak memory                                       # what it found
```

## Build it

You need Rust (rustup picks the right version), Node 20 or later, pnpm 9 and the Xcode Command Line Tools.

```sh
git clone https://github.com/tariqule/openpeak-app.git
cd openpeak-app/apps/desktop
pnpm install --frozen-lockfile
pnpm tauri build
```

The installer is written to `target/release/bundle/dmg`. Open it and drag OpenPeak to Applications.

To use only the command line, from the repository folder:

```sh
cargo build --release -p openpeak
target/release/openpeak create Personal
target/release/openpeak agents
target/release/openpeak add claude_code ~/.claude/projects
target/release/openpeak scan
target/release/openpeak search stripe webhook
```

## Test it

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
cargo build -p openpeak && cd apps/desktop && pnpm build && node e2e/run.mjs   # needs Google Chrome
```

## Read more

- [Status and plan](docs/status.md)
- [How good the local models are](docs/intelligence-evaluation.md)
- [Design decisions](docs/adr)
- [What we reuse and why](docs/dependency-evaluation.md)

## Contribute

OpenPeak is early, and real histories are the best test. The most useful things you can do:

- [Open an issue](https://github.com/tariqule/openpeak-app/issues) if a tool's history does not import. Describe the format, but please do not paste private chats.
- Try **Resume** with Cursor, Copilot, Gemini CLI or OpenCode and say whether it worked.
- Pick something from [what is not built yet](docs/status.md#not-built).

If OpenPeak saves you from solving something twice, a star helps other people find it.

## License

[Apache-2.0](LICENSE)

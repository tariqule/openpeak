# OpenPeak

Find and continue your past AI coding conversations. OpenPeak brings your Claude Code and Codex history, and your ChatGPT and Claude.ai exports, into one encrypted, searchable place on your Mac.

- **Search everything** across repositories, from anywhere with Cmd+Shift+Space.
- **Pick up old work.** OpenPeak checks the folder and branch before it gives you the command to resume.
- **Hand work to another agent** with a brief you can read first.
- **Optional local models** suggest project knowledge, titles and unfinished work, and search by meaning. They run on your Mac, need no account, and are downloaded only when you ask.
- **Private.** Your history is encrypted on your computer, nothing is read until you approve it, and originals are never changed. There is no account and no telemetry.

This is early software for Apple Silicon Macs. See [what works and what does not](docs/status.md).

## Build it

You need Rust (rustup picks the right version), Node 20 or later, pnpm 9 and the Xcode Command Line Tools.

```sh
cd apps/desktop
pnpm install
pnpm tauri build
```

The installer is written to `target/release/bundle/dmg`. Open it and drag OpenPeak to Applications. It is not signed yet.

To use only the command line:

```sh
cargo build --release -p openpeak
target/release/openpeak create Personal
target/release/openpeak agents
target/release/openpeak add claude_code ~/.claude/projects
target/release/openpeak scan
target/release/openpeak search stripe webhook
```

### Let an agent search your history

```sh
openpeak projects                                     # find the project's number
claude mcp add openpeak -- /path/to/openpeak mcp --project 3
```

The agent can read only that project, and only while your workspace is open. Use `--all` instead of `--project` to allow everything. What the agent reads is sent to its provider like the rest of its conversation. OpenPeak hides secrets it recognizes, but it cannot recognize them all.

### Use local models

In the app, open Settings and choose a model under Local intelligence. On the command line:

```sh
openpeak models                                       # sizes, memory and what is recommended here
openpeak models --install qwen3-embedding-0.6b        # search by meaning
openpeak models --install qwen3.5-4b                  # suggestions from your conversations
openpeak study                                        # read them now
openpeak memory                                       # what it found
```

Suggestions quote their source and stay suggestions until you confirm them. See [how good they are](docs/intelligence-evaluation.md).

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

## License

[Apache-2.0](LICENSE)

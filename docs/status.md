# Status and plan

Updated 2026-12-25.

| Step | State |
|---|---|
| 1. Foundation and encrypted storage | Working |
| 2. Find Claude Code, Codex, Copilot, Cursor, Gemini CLI and OpenCode | Working. A new workspace offers everything found and imports it with one approval. All parsers have run on real files, except that no real Gemini CLI conversation was available: the 1,487 files on the test Mac hold only Gemini's own startup text |
| 3. Import and map to repositories | Working |
| 4. Desktop app and search | Working in the browser test. The Mac app builds, starts and runs its own service; its window has not been checked by an automated test |
| 5. Organization and optional local models | Working. OpenPeak can download and run small models itself, after the user presses Download. They suggest titles, categories and unfinished work, and add search by meaning |
| 6. Shared memory and recovery | Resume and review work. With the 4B model, extraction found 61% of the labeled facts in unseen conversations, against 4% for the keyword rules. About four in ten suggestions are not worth keeping, so a person confirms each one ([evaluation](intelligence-evaluation.md)). Agents can search history over MCP, read-only and limited to the projects the user chose |
| 7. Handoff and resource monitoring | Working |

## Measured

On an Apple Silicon Mac with 48 GB, using 10,000 made-up conversations with 100,000 messages:

| Search | 95th percentile | Goal |
|---|---|---|
| One exact match | 0.4 ms | 200 ms |
| Two words | 15 ms (slowest 392 ms) | 200 ms |
| Most common word | 48 ms | 200 ms |
| By meaning, comparing 100,000 stored messages | 195 ms | 1,000 ms |

The idle service uses 3 MB, or 21 to 31 MB just after importing 10 MB. Unlocking and importing briefly reach 66 to 94 MB. The goal is 50 MB. Performance on a 16 GB Mac has not been tested.

## Not built

- Import from Gemini and Grok exports
- Chats from Cursor's editor database and from OpenCode versions with another database layout. OpenPeak reads Cursor's agent transcripts, which hold no tool results and few times
- Reopening chats that were held in the Cursor editor. The resume commands for Cursor, Gemini CLI and OpenCode follow each tool's own help or source but have not been tried. Only Cursor's program is installed on the test Mac, and trying it would start a session in a real account
- Reopening a Copilot chat in VS Code. OpenPeak can only hand it off. `copilot --resume` for the command line tool is offered but has not been tried
- Workflow suggestions beyond counting repeated requests, repeated errors and very large outputs
- Running models ourselves on Intel Macs, Windows and Linux. A user's own model server works there
- Adding a model file of your own to OpenPeak. Use Ollama or LM Studio for that
- Restore and workspace switching in the app (restore exists in the service only)
- Code signing and notarization, so macOS will warn anyone who downloads the app.
- Windows, Linux and Intel Macs

# Dependency evaluation

**Last checked:** 2026-12-25. Licenses, versions and activity come from GitHub and crates.io. No independent security review has been done.

## In use

| Need | Selected | How we use it |
|---|---|---|
| Encrypted database, full-text search | rusqlite with bundled SQLCipher, FTS5 | Library. Apple's own cryptography, no OpenSSL. A test confirms no readable text on disk |
| Vector search | sqlite-vec | Library, for distance calculations inside the encrypted file |
| Keys | keyring, chacha20poly1305, argon2 | Libraries |
| Service, commands | Tokio, clap | Libraries |
| System readings | sysinfo | Library, plus one macOS call for memory pressure |
| Archives | zip, zstd | Libraries, with size limits |
| Model engine | llama.cpp `llama-server` b13710 (MIT) | Separate sandboxed program, downloaded on request ([ADR 7](adr/0007-openpeak-runs-its-own-optional-models.md)). A server the user already runs works too |
| Understanding conversations | Qwen3.5 4B, or 2B for small computers (Apache-2.0) | Downloaded on request. Chosen by [measurement](intelligence-evaluation.md) |
| Search by meaning | Qwen3 Embedding 0.6B, EmbeddingGemma 2 or MiniLM L6 v2 (all Apache-2.0) | Downloaded on request |
| Downloads | The system's `curl` | Separate program, https only |
| Git | The installed `git` | Separate program |
| Desktop | Tauri 2, React | Libraries. The app is 24 MB |
| Icons and formatted replies | lucide-react (ISC), react-markdown and remark-gfm (MIT) | Libraries. They add 175 kB to the interface. HTML is never rendered, and links and pictures in imported text are not opened or loaded |
| Interface tests | Playwright, axe-core | Development only |
| Agent access | rmcp 3.17, the official MCP SDK (Apache-2.0) | Library, in the command-line program only |

**Written ourselves, and why**

- **History importers.** ctx has the closest code, but its crates are not published and depend on many internal ones. We learned the formats from agent-sessions and nicknisi/sessions, both MIT. Gemini CLI's format comes from its own source (Apache-2.0, 0.74.1). Copilot, Cursor and OpenCode were learned from the structure of real files. No code was copied.
- **Secret detection.** A short list of patterns adapted from gitleaks (MIT), because its rules are not a Rust library.
- **Long lists.** The browser's own `content-visibility`, so TanStack Virtual was dropped.
- **Memory.** The code that asks the model, checks quotes and avoids duplicates. The closest projects do not fit:

  | Project | Finding |
  |---|---|
  | Mem0 (Apache-2.0) | Python runtime and its own vector store. We took the idea of adding facts first and comparing them with known ones afterwards |
  | Agent Beacon (MIT) | Shares memory between agents, but leads to a cloud account. Ideas only |
  | Microsoft TokenEconomizer (MIT) | Python. We took the idea of counting repeated failures and large outputs |

- **Not used for models:** llama-cpp-2 (needs a C++ build and shares our process), Ollama as a requirement (a second always-on program), LFM3 1.7B (its license is not open source), Qwen3 0.6B, 1.7B and 4B (worse notes than Qwen3.5 of similar size), a separate vector database (sqlite-vec already works inside the encrypted file).

## Rules for accepting a dependency

1. The license is compatible with the proposed Apache-2.0 core. Read the license file itself; GitHub's label can miss added terms.
2. It is actively maintained, and its version is pinned in a lockfile.
3. It adds no second runtime (Python, Node, JVM) to the always-on daemon.
4. Its memory and binary-size cost is measured before it moves to Selected.

Ways to integrate, in order of preference: library, separate program we call, adapted source with attribution, custom code.

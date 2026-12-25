# 7. OpenPeak runs its own optional models

Status: accepted, 2026-12-25. Replaces [ADR 5](0005-local-models-through-the-users-server.md) for Apple silicon Macs. A model server the user already runs still works.

**Decision.** OpenPeak downloads llama.cpp's official `llama-server` (MIT, build b13710, 17 MB) together with the first model, when the user presses Download. The service runs it as a separate process and talks to it on this computer only, with a random key.

- The address, size and SHA-256 of every file are fixed in the code. A file that does not match is deleted.
- The process runs in the macOS sandbox. It cannot open connections, and it can write only to the graphics cache of macOS.
- One process per kind of model (understanding, search), shared by all roles. A role is a prompt, a reply format and limits, not a process.
- It starts when needed and stops after a minute without work, when memory runs short, when the workspace is locked, or when the service ends for any reason.
- One background worker. It rests as long as it works, waits while on battery, and reads what is left to do from the database, so no queue can pile up.

**Why a process and not a library.** The Rust binding needs a C++ build with cmake, and a crash or memory error in the model would take the open vault with it. Ending a process gives back all of its memory. Loading takes under a second.

**Cost.** `sandbox-exec` is marked as deprecated by Apple, though macOS itself still uses it. If it disappears, models stop starting; nothing else breaks. The engine is updated only when OpenPeak is.

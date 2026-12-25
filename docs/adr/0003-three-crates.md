# 3. Three crates instead of seventeen

Status: accepted, 2026-12-25

**Decision.** `openpeak-core` (storage, import, search, organization, memory), `openpeak-daemon` (socket) and `openpeak-cli`, plus the Tauri shell.

**Why.** The boundaries that matter today are process boundaries. Modules inside the core are enough for the rest, and splitting a crate later is mechanical.

**Revisit when** a module needs its own dependencies or a second consumer, such as a plugin API.

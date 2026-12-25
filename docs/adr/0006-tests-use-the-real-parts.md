# 6. Tests use the real parts and made-up data

Status: accepted, 2026-12-25

**Decision.** Tests run against a real encrypted vault, real Git repositories and the real service. Conversations are always made up. The interface test drives the built pages in Chrome under the desktop app's security policy, with a small bridge in place of the Tauri shell.

**Cost.** Tauri has no automated driver on macOS, so native dialogs, the global shortcut and the packaged window need a manual check.

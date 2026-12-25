# 2. One local service over a private socket

Status: accepted, 2026-12-25

**Decision.** One background service owns the vault. The desktop app and CLI talk to it over a Unix socket in a private folder. The service checks the caller's user ID and a random token. It opens no network port, and it exits after 30 idle minutes.

**Why.** Only one process may hold the key and write. A network port could be reached by web pages.

**Cost.** Any program running as the same user can read the token, so this does not protect against malware in the user's own account. Windows needs a named-pipe version.

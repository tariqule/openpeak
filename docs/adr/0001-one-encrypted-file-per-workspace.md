# 1. One encrypted file per workspace

Status: accepted, 2026-12-25

**Decision.** Each workspace is one SQLCipher database holding text, the full-text index and vectors. A random database key is wrapped by a key from the system keychain, or from a passphrase through Argon2id.

**Why.** Separate index files would each need their own encryption and could leak text. One file also makes purge, backup and moving a workspace simple. Separate files per workspace keep personal and professional history apart.

**Cost.** Vector search compares every vector. It has not been measured with a large history. A lost passphrase cannot be recovered.

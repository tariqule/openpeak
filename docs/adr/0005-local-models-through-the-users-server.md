# 5. Local models run in the user's own server

Status: replaced by [ADR 7](0007-openpeak-runs-its-own-optional-models.md) on Apple silicon Macs, 2026-12-25.

**Decision.** OpenPeak can use a model server already running on this computer (Ollama, llama-server or LM Studio). It accepts only loopback addresses and ignores proxies and redirects. It downloads no models. Every feature except meaning-based search and summaries works without one.

**Why.** The bundled runtime, model downloads and hardware tuning are a large amount of work whose value is unproven: the first local summaries were mediocre.

**Cost.** Users without a model server get no local AI. Loading and unloading models is up to that server.

**Revisit when** measured quality justifies shipping a model.

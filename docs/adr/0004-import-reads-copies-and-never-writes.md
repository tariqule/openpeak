# 4. Import reads, copies text and never writes back

Status: accepted, 2026-12-25

**Decision.** Nothing is read until the user approves a folder or file. The importer copies message text and the facts search needs, not the raw JSON. It remembers its position in each file and saves that together with the imported messages. Records it cannot read are set aside and counted.

**Why.** Provider formats are undocumented and change. Stable message keys let a newer parser correct old imports in place.

**Cost.** Fields we did not keep need a second read of the original, which the provider may have deleted by then.

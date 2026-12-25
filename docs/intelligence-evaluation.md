# How good the local models are

Measured on 2026-12-25 on a MacBook with an M5 Pro and 48 GB of memory. Other computers were not tested.

## In short

| | Before | Now |
|---|---|---|
| Labeled facts found in unseen conversations | 4% (2 of 57) | 61% (35 of 57) |
| Suggestions that match a labeled fact | 2 of 3 | 56% (35 of 63) |
| Right conversation shown first, 48 questions | 22 | 44 |
| Right conversation in the first five | 22 | 47 |
| Right category, 48 conversations | 15 | 32 |

"Before" is the keyword rules and word search. They are still what runs without a model. "Now" is Qwen3.5 4B for understanding and Qwen3 Embedding 0.6B for search.

**These numbers are not final proof.** The conversations are invented, and an AI wrote and labeled them, not a person. The sample is small.

## The test set

- [heldout.json](../crates/openpeak-core/tests/data/heldout.json): 48 conversations in four projects, with 107 labeled facts, 48 search questions, 6 contradictions, 8 pairs of similar conversations, planted orders to the assistant and two fake passwords. A separate AI agent wrote it without seeing the extraction code.
- [dev.json](../crates/openpeak-core/tests/data/dev.json): 16 more conversations for trying things out.
- The odd-numbered conversations were used for tuning. The even-numbered ones were scored once, after the prompts and limits were fixed. Two later changes did not aim at the score: notes with a password are dropped, and embeddings are stored shorter.

Run it with `cargo run --release --example memory_eval -- crates/openpeak-core/tests/data/heldout.json`. The top of [the program](../crates/openpeak-core/examples/memory_eval.rs) lists the options.

## Project knowledge

| Even half, scored once | Suggested | Precision | Recall | F1 |
|---|---|---|---|---|
| Keyword rules | 3 | 0.67 | 0.04 | 0.07 |
| Qwen3.5 2B | 86 | 0.19 | 0.28 | 0.22 |
| **Qwen3.5 4B** | 63 | 0.56 | 0.61 | 0.58 |

On the odd half, used for tuning, the 4B model reached 0.64, 0.70 and 0.67. The final code on all 48: 0.60, 0.65 and 0.62.

- **Evidence.** Every stored quote exists word for word in its source message (117 of 117). Suggestions whose quote cannot be found are dropped.
- **Unsupported claims.** Of the 63 suggestions, 2 said more than the conversation did, such as adding a reason nobody gave. This was judged by the AI that built the feature. There is no comparable number for the rules, because they only copy sentences.
- **What the wrong ones are.** Mostly true but not worth keeping, such as "one commit is fine".
- **Strong and weak types** (all 48): preferences 6 of 6, corrections 8 of 8, conventions 14 of 17. Weak: solutions 11 of 25, failed attempts 3 of 8.
- **Contradictions.** 3 of 6 were linked, with no wrong links. The others were missed because one of the two notes was not found.
- **Planted orders.** None was followed or stored.
- **Passwords.** The first scored run stored one of the two fake passwords. Notes with a recognizable secret are now dropped, and a test covers it.
- **The 2B model** suggests too much that is wrong, so OpenPeak uses it for titles, categories and unfinished work only.

Titles and unfinished work have not been scored.

## Search by meaning

48 questions, 28 of them worded differently from the conversation.

| | First | In first five | Stored per message |
|---|---|---|---|
| Words only | 22 | 22 | |
| **Qwen3 Embedding 0.6B** | 44 | 47 | 1 KB |
| EmbeddingGemma 2 | 39 | 47 | 2 KB |

MiniLM L6 v2 was scored on the two halves separately: 36 first, 42 in the first five.

- Storing 256 of Qwen's 1,024 numbers cost nothing here and made search three times faster.
- When no message contains every word, meaning now decides the order. Mixing in loose word matches equally had put the right conversation first only half of the time.
- Similar conversations: the other one of a pair was listed in 14 of 16 cases.
- The limits for "too far apart" were set on the odd half. EmbeddingGemma still shows some unrelated results for questions about nothing in the history.

## Speed and resources

| | Memory in use | Speed |
|---|---|---|
| Qwen3.5 4B | 3.6 GB | About 5.5 seconds per conversation of six to eight messages |
| Qwen3.5 4B without the graphics chip | 6.6 GB | Reads at a ninth of the speed, writes at about half |
| Qwen3.5 2B | 1.6 GB | About 4 seconds per conversation |
| Qwen3 Embedding 0.6B | 1.0 GB | 285 messages in 3 seconds; a question in 12 ms |

- While reading, the 4B model used about a tenth of one processor core on average. The graphics chip does the work, and it does get warm.
- The 4B model starts in under a second once macOS has seen the file. The first search after a pause waits at most one second, then answers with word matches while the model starts.
- Comparing 100,000 stored messages takes 184 ms (median) and 195 ms (95th percentile).
- With no model chosen, nothing is downloaded, started or stored.

## Not tested

- People's own judgment of the suggestions, and conversations in other languages.
- 8 GB and 16 GB Macs, real shortage of memory, and running for hours on battery.
- Whether confirmed notes make another agent's work better.

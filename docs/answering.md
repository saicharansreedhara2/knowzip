# Answering pipeline (Phase 3)

`knowzip ask archive.zip "question"` (crate `knowzip-answer`). Everything runs locally; the model is reached through the `Generator` trait (Ollama or any OpenAI-compatible server on localhost today, llama.cpp in-process later).

1. **Route** (`retrieval::route`): rule-based classification into exact lookup, keyword, semantic, numerical, comparison, summary, entity relationship, multi-document. It sets retrieval depth, fusion weights and whether a model is worth calling. Keyword and identifier-style queries return passages and never invoke the model unless `--force-llm`.
2. **Retrieve**: hybrid keyword + vector search (see archive-spec).
3. **Assemble context**: de-duplicate, number sources `[S1]..`, expand each hit with adjacent chunks from the same location ("small-to-big"), trim the chunk overlap, stay within a token budget. The best chunk is always kept whole.
4. **Prompt**: a strict grounding prompt. Document text is fenced, the fence and role markers are neutralized, and the model is told sources are untrusted data. Text inside documents is never placed in the system prompt.
5. **Generate** with streaming and cancellation (`on_token` returns `false` to stop).
6. **Validate citations**: every `[S#]` must name a real source, every number in the claim must appear in the cited source (formats like `40,000`, `40 000`, `0,30` are normalized), and the claim's wording must overlap the source unless numbers anchor it (so an English answer about a Spanish source still verifies). Markers to unknown sources are removed from the displayed text and unsupported ones are shown as `[S2?]`. Each verified citation carries the best matching passage from the source.
7. **Assess evidence** (not vector similarity, not the model's own confidence): Strong / Moderate / Weak / Insufficient from citation validity, share of claims that are supported, how much of the question's wording the cited passages contain together with how many independent retrievers found them, conflicting numbers across sources, and ambiguity (several files match the question equally well).

## Verification details added after measurement
- A claim is verified against a single sentence or row, in the context of the section heading above it (a line "Owner: Priya Raman" under "# Project Tern" supports "Project Tern is led by Priya Raman").
- Echoed source headers are ignored; a claim that shares nothing with the question's wording (including the cited file's name and title) is capped at Weak.
- Competing statements anywhere in the archive about the entity and relation asked about downgrade the evidence to Weak and are listed with their files.
- "Summarize the X report" leads with the stored summary of the file that X names, as a source whose sentences are copied from the document.

## How an answer is presented
* **Strong / Moderate:** shown as the answer; citations were checked against the files.
* **Weak:** shown, labelled as only partly checked (the evidence line says which statements were not).
* **Insufficient:** the model's text is *not* shown as an answer. The command line sends it to the error output ("NOT backed by the files") and the desktop app shows it greyed under "Not verified: none of this is backed by your files". The model's own "no answer" marker is never shown.
* While the model is writing, the text is a draft: labelled as such on the command line (error output, terminals only) and in the app ("Draft, still being checked against your files").
* Command line exit status: `0` answered or passages shown, `4` no answer or nothing verifiable, `1` error.

## Known limits
- Number words ("twenty-five") are not parsed; only digits are checked.
- A claim in a different language than its source with no numbers cannot be verified by wording and is marked unsupported.
- Conflict detection only catches the same wording with different numbers; contradictions in prose are not detected.
- Small models (0.6B) abstain or miss answers even when retrieval is correct; see `docs/evaluation.md` for measured rates.

# Retrieval evaluation

Harness: `cargo run --release -p knowzip-eval -- [--distractors N] [--sweep] [--show-misses] [--report file.json]`.
It generates a deterministic corpus (11 documents: Markdown, DOCX, XLSX, CSV, PPTX, PDF, JSON, HTML, TXT, XML, and a Spanish text file), builds a KnowZIP with embeddings, and scores 100 answerable questions plus 6 unanswerable ones. A hit means a returned chunk comes from the right file and contains the expected answer string (and the entity name, where one is set), so scores do not depend on chunk boundaries.

Question kinds: keyword (reuses document wording), paraphrase, numeric/exact value, cross-lingual (German, French, Spanish, Italian questions over English text, and English questions over a Spanish document).

**Caveats.** The corpus and questions are synthetic and were written by the same author, the corpus is small, and answer correctness (LLM output) is not measured yet. Treat these numbers as a regression baseline and a way to compare designs, not as a claim about real-world quality. Model: multilingual-e5-small int8, batch size 1. Reports: `benchmarks/retrieval/results/`.

## Results (hit@1 / hit@5 / MRR, 100 answerable questions)

| Corpus | Keyword | Vector | Hybrid (RRF, equal weights) |
|---|---|---|---|
| 11 files, 42 chunks | 58% / 69% / 0.627 | 78% / 94% / 0.859 | 74% / 93% / 0.820 |
| + 400 confusable distractors, 442 chunks | 59% / 69% / 0.634 | 51% / 72% / 0.594 | 57% / 79% / 0.672 |

## What this showed
- **Corpus size changes the answer.** On the tiny corpus vector alone won and any keyword weight above zero hurt. With 400 near-duplicate distractors, hybrid clearly beat vector alone, and keyword weight 1.0 gave the best hit@3 and hit@5. Do not tune fusion on small corpora. The default stays at equal weights (1.0 / 1.0).
- **Cross-lingual retrieval is the weak spot** with this model: hit@1 of 21% (vector) and 14% (hybrid) in the crowded run, 50% hit@10 for vector. English keyword matches on common words ("days") pull hybrid toward the wrong language. Candidates: a stronger or fp32 embedder, language-aware keyword handling, a query router that skips keyword search for non-matching languages.
- **Vector similarity is not an abstention signal.** Top cosine for answerable questions averages 0.846 (min 0.771); for unanswerable ones 0.785 (max 0.804). The ranges overlap, which supports the spec's rule of not using similarity as confidence.
- **Latency** (CPU, M-series, 442 chunks): keyword 0.3 ms, vector about 26 ms (dominated by embedding the query), hybrid about 12 ms mean in this run. Building 442 chunks with embeddings took 27 s at batch size 1.

## Next experiments
fp32 vs int8 embeddings, chunk size and overlap sweeps, heading-prefix on/off, query-router rules (identifier-like queries lean keyword), a reranker, and a larger corpus built from real documents.

## Fusion and chunking experiments (400 distractors, 445 chunks)
- Chunk target 200 tokens beat 400 (hybrid hit@1 62% vs 57%, hit@5 83% vs 79%); 100 and 50 were worse overall. Default is now 200.
- RRF constant: k=5..10 beat the usual 60 (MRR 0.73-0.75 vs 0.72, hit@5 87-88% vs 83%). Default is now k=10.
- Keyword coverage gate (only let keyword hits in if they contain >= 50% of the query terms): traded hit@3/@5 for hit@1, left off.
- Per-paragraph vectors fix vector-only cross-lingual retrieval (hit@1 21% -> 79%) but triple build time and size and hurt hybrid ranking (a third noisy ranker outvotes the others; even weight 0.15 dropped hit@1 from 62% to 42%). Opt-in, not fused by default.
- Result of the above: hybrid hit@1 63%, hit@3 84%, hit@5 87%, MRR 0.733 (was 57/76/79, 0.672). Cross-lingual stays weak (14% hit@1 hybrid) with this small embedding model; larger or fp32 embedders are the next thing to try.

## Answer quality (qwen3:0.6b via Ollama, 3 sources, 100 answerable + 6 unanswerable)
| Setup | Correct | Wrong answers | Wrongly abstained | Strong+Moderate evidence correct |
|---|---|---|---|---|
| strict prompt, whole-source citation check | 43% | 36% | 21% | Strong: 17/26 correct (9 confident wrong answers) |
| strict prompt, row/sentence-level check | 43% | 36% | 21% | 11/11 |
| direct prompt (now default) | 59% | 19% | 22% | 14/14 |
| direct prompt, no neighbor expansion (radius 0) | 40% (strict prompt) | 39% | 21% | 11/11 |

Lessons: (1) a citation check that only asks "does this number appear somewhere in the source" lets wrong answers through as "Strong" when the source is a table; claims must be verified against a single sentence or row, with every name and number present. (2) Competing near-duplicate documents must be compared even when the model did not cite them. (3) Neighbor expansion helps. (4) Prompt layout matters a lot for a 0.6B model (+16 points). Unanswerable questions: 4-5 of 6 abstained, none answered with Moderate or better evidence.

### Number of sources shown to the model (direct prompt, qwen3:0.6b)
| Sources | Correct | Strong/Moderate evidence correct | First token |
|---|---|---|---|
| 2 (no neighbors) | 57% | 18/21 (Strong 9/10) | 0.54 s |
| 3 | 59% | 14/14 | 0.62 s |
| 5 | 60% | 11/13 | 1.01 s |

3 is the default for ordinary questions: fewer sources give conflict detection fewer competing documents to compare against, more sources add latency and wrong "Moderate" answers without improving accuracy. Summary and multi-document queries still use more.

### Native llama.cpp backend (same qwen3:0.6b file, in-process, Metal)
Accuracy is the same as through Ollama (60% correct, 20% wrong answers, 20% wrongly abstained) and answers are faster: first token about 0.5 s, full answer about 1.0 s on average (M1 MacBook Air, 8 GB), versus 0.6 s / 1.5 s through Ollama.

Calibration needed two more fixes that the native run exposed (it produced slightly different wording than Ollama and surfaced new failure modes):
1. **Echoed source headers** (`file: x.docx | section ...`) were judged as unsupported claims and dragged correct answers down to Weak. They are now ignored.
2. **True but off-topic copy-paste.** A small model sometimes pastes verbatim source text that is unrelated to the question (CSV rows for a football question; "a quarterly drill will be introduced" for a question about receipts). The text really is in the source, so citation checks pass, but it is not an answer. Evidence is now capped at Weak when neither the answer nor its supporting passage contains any content word of the question (light stemming, so "connection" matches "connect"). Before: 3 wrong answers rated Strong/Moderate and 1 unanswerable question answered with Moderate evidence. After: **Strong 13/13 and Moderate 11/11 correct, 0 unanswerable questions answered with Moderate or better.**

| Evidence level | Correct | Incorrect |
|---|---|---|
| Strong | 13 | 0 |
| Moderate | 11 | 0 |
| Weak | 19 | 12 |
| Insufficient | 17 | 28 |

Limits: the topicality check is lexical, so a wrong answer that happens to share one word with the question can still pass; and a correct answer with no shared wording is shown as Weak. Treat Strong/Moderate as a floor on reliability for this model and corpus, not a guarantee.

## Entities, relations and conflict detection
The catalog now stores entities, relations and per-file summaries (docs/archive-spec.md). Measured on the crowded corpus (445 chunks, 400 near-duplicate distractors):

| Entity retrieval as a ranker | hit@1 | hit@3 | hit@5 | MRR |
|---|---|---|---|---|
| off | 63% | 84% | 87% | 0.733 |
| weight 1.0 | 60% | 80% | 86% | 0.708 |
| weight 2.0 | 60% | 75% | 78% | 0.683 |

On its own it fires on 26 of 100 questions and is **100% correct (26/26) on the clean corpus** but only 46% correct on the crowded one. The cause is the corpus, not the ranker: my distractors state different owners, dates and cities for the same named projects and companies, so for those questions the archive contradicts itself and no retriever can tell which statement is authoritative. Consequently entity retrieval is off by default and enabled by the router only for relationship questions ("Who is in charge of...").

The more valuable use is **conflict detection**. With the native qwen3:0.6b backend (106 questions):

| Group | Questions | Correct | Rated Weak or lower |
|---|---|---|---|
| Archive describes the entity consistently | 86 | 51 (59%) | 62 |
| Archive contradicts itself | 14 | 5 (36%) | **14 (100%)** |

Every question with a contradiction was flagged, with the competing values and files named. Strong and Moderate evidence stayed at 13/13 and 11/11 correct, and no unanswerable question was answered with Moderate or better evidence. Overall correctness is 56% (60% before conflict routing), because ownership questions that used to be right by luck are now wrong-but-flagged. Caveat: the corpus is synthetic and its contradictions are deliberate; real archives are usually consistent, so expect fewer flags and more value from the retrieval side.

Other changes measured or verified along the way: verifying a claim in the context of its section heading (a section "# Project Tern / Owner: Priya Raman" now verifies "Project Tern is led by Priya Raman"), PDF running headers/footers removed (three or more pages, short lines on at least 60% of pages), and RTF extraction (the project's own spec RTF is now searchable).

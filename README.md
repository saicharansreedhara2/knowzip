# KnowZIP

**Ask questions about the files inside a ZIP, and get answers with sources you can check. Everything runs on your own computer.**

KnowZIP turns an ordinary ZIP file into something you can talk to. Put your documents in a ZIP (reports, contracts, notes, spreadsheets, slides, PDFs, code), let KnowZIP read them once, and then ask things like *"How many days of parental leave do staff get?"* or *"Which contract mentions a 90 day notice period?"*. Each answer shows which file and which page, slide, sheet or section it came from, and tells you how much to trust it.

Your files are never uploaded anywhere. There is no account and no tracking.

> **Status:** working and tested on macOS (Apple silicon). Windows and Linux builds compile in automation but have not been run by hand yet. The app is not signed, so on another Mac you have to approve it the first time. See [What works and what does not](#what-works-and-what-does-not-yet).
>
> **Testers wanted:** all hands-on testing so far was done on one Mac. If you use **Windows or Linux**, an **Intel Mac**, or an **NVIDIA, AMD, Intel or Vulkan/DirectML GPU**, please try it and tell us what happens, good or bad. See [Help us test](#help-us-test-other-systems-and-gpus).

---

## Why it exists

Most "chat with your documents" tools want you to upload everything to a cloud service, or they give you an answer with no way to tell whether it is true. KnowZIP is built on three ideas:

1. **A ZIP stays a ZIP.** The result is a normal ZIP file. Any other program (Finder, Explorer, `unzip`, 7-Zip) opens it and gets your original files, untouched. KnowZIP only adds a hidden folder called `.knowzip/` with a search index. Send the ZIP to someone and they can use it with or without KnowZIP.
2. **Private by default.** Reading, searching and answering all happen on your machine with small open models. The only network use is downloading a model, and only after you have seen its size and confirmed.
3. **Answers must be checkable.** Every claim in an answer is tied to a passage in your files. KnowZIP verifies those citations itself and rates the answer from *Strong* to *Insufficient*. If your files do not contain the answer, it says so instead of guessing.

---

## What you can do with it

- **Open any ZIP** and browse, preview and search its files.
- **Search two ways at once:** by the exact words (keyword search) and by meaning (it finds a paragraph about "annual leave" when you ask about "vacation days"). Searching across languages (a German question over English text) is still weak, see "What works and what does not (yet)" below.
- **Ask questions in plain language** and get a written answer with numbered sources. Click a source to see the exact passage.
- **See how trustworthy each answer is:** *Strong*, *Moderate*, *Weak* or *Insufficient* evidence, with the reasons (were all citations verified? is there conflicting information in the files? does the answer even relate to the question?).
- **Create a new KnowZIP** from any mix of files and folders. You see the exact layout, the expected size, time and disk space before anything is written.
- **Add search to a ZIP you already have.** By default a new file is written and your original is left alone. If you want, you can opt in to updating the ZIP itself (safe against power cuts and failures, see below).
- **Extract files** from a ZIP into a new folder, all of it or just what you pick.
- **Work from anywhere:** drag a ZIP, files or folders onto the window or the Dock icon, use *Open With*, a Finder right-click item (macOS), or a `knowzip` command in Terminal.

---

## How it works (in plain words)

```
your files  -->  read each one  -->  cut into short passages  -->  build a search index
                                                                          |
   answer with sources  <--  check every citation  <--  local AI model  <--  find the best passages
```

1. **Reading.** KnowZIP extracts the text from each file (more formats below) and notes where each piece came from (page, slide, sheet, section).
2. **Indexing.** The text is split into short overlapping passages and stored in a small database inside the ZIP, together with automatic summaries and the names, dates, numbers and relationships it can find. Optionally it also stores a numeric "meaning fingerprint" of each passage so that search by meaning works.
3. **Asking.** Your question is matched against the passages using keyword and meaning search together. The best passages are handed to a small language model running on your computer, with strict instructions to use only that text.
4. **Checking.** Afterwards KnowZIP checks every sentence of the answer against the cited passages (including that numbers and names really appear there) and rates the result. Unverifiable citations are flagged, not hidden.

If no language model is available, you still get the matching passages with their sources.

---

## Supported files

| Kind | Formats |
|---|---|
| Text and code | `.txt`, Markdown, source code, CSV/TSV, JSON, XML, HTML, RTF |
| Office | Word (`.docx`), PowerPoint (`.pptx`), Excel/OpenDocument spreadsheets (`.xlsx`, `.xls`, `.ods`) |
| Documents | PDF (page-aware, repeated headers and page numbers removed) |

Everything else is still stored in the ZIP, untouched, and listed as "not searchable". **Not supported yet:** text inside images (OCR), scanned PDFs without a text layer, and structure-aware reading of source code.

---

## Download and install

### With pip (the command line)

```bash
pip3 install knowzip
knowzip --help
```

This installs the `knowzip` command (a compiled program inside the package). It does not include the desktop app. **Availability:** the package has been built and tested locally on Apple silicon Macs; it is published to PyPI when a release is made (the automated multi-platform build is set up but has not been run yet), so until then `pip3 install knowzip` installs only a name-reserving placeholder. On Linux and Windows the pip build does not yet run answer models itself; it uses Ollama if present or shows passages.

### Easiest for the desktop app: build it yourself (macOS)

You need [Rust](https://rustup.rs) and the Tauri command-line tool.

```bash
git clone https://github.com/saicharansreedhara2/knowzip
cd knowzip
cargo install tauri-cli --version "^2" --locked
cd apps/desktop/src-tauri
cargo tauri build --features metal --bundles app
```

The app appears at `target/release/bundle/macos/KnowZIP.app`. The `metal` option lets answer models use the Apple GPU (it needs `cmake`; install it with `brew install cmake`). Drag the app to Applications.

Because the app is not yet signed with an Apple Developer ID, macOS will say it cannot verify it the first time you open a copy that came from another computer. Right-click the app and choose **Open**, or allow it in System Settings, Privacy and Security. An app you build yourself on your own Mac opens normally.

### The command line

Inside the desktop app: **Settings, Command line, Install the command**. This adds a `knowzip` link to Terminal (no administrator password needed). Or, from the source folder:

```bash
cargo install --path apps/cli --features metal
```

### First launch

A short setup walks you through the privacy basics, the optional search-by-meaning model, an optional answer model, and the Finder and Terminal shortcuts. Every download shows its size and license first, and every step can be skipped.

---

## Using the desktop app

1. **Open a ZIP** (button, drag and drop, or *Open With*). If it has no index yet, choose **Build search index**.
2. In the build panel you see an estimate (size, time, disk space) and choose:
   - whether to include **search by meaning** (slower to build, finds more),
   - **Save as a new ZIP** (recommended, your original stays exactly as it is), or **Update this ZIP itself** (see below).
3. **Search** inside the documents, **preview** files with their summaries, or go to **Ask** and type a question.
4. Read the answer, check the **numbered sources**, and look at the evidence rating.

To make a ZIP from scratch: **Create a KnowZIP from files or folders**, add what you want (or drop it on the window), check the layout preview, and save.

### Updating a ZIP in place (optional)
Saves disk space and time, but it changes your file, so it is off by default and asks for confirmation. Your files inside are not rewritten. Before anything changes, KnowZIP saves a recovery journal; the result is fully verified; and if anything goes wrong, or the computer loses power, the original is restored exactly (the app offers *Recover* the next time you open it, or run `knowzip recover file.zip`).

---

## Using the command line

```bash
knowzip estimate  my-folder/                       # size, time and disk space, writes nothing
knowzip build     my-folder/ notes.txt -o kb.zip --embed   # any mix of files and folders
knowzip index     existing.zip indexed.zip         # add search to a ZIP (new file)
knowzip index     existing.zip --in-place          # opt in: update the ZIP itself
knowzip recover   existing.zip                     # finish or undo an interrupted in-place update
knowzip info      kb.zip                           # contents and index status
knowzip verify    kb.zip --full                    # re-check everything
knowzip search    kb.zip "notice period" --mode hybrid
knowzip ask       kb.zip "How many days of leave do staff get?"
knowzip models list                                # models, sizes, licenses, fit for this computer
knowzip hardware                                   # what this computer and this build can use
```

`--embed` adds search by meaning. Run `knowzip --help` for everything.

**Good to know**
- **Quotes mean an exact phrase:** `knowzip search kb.zip '"notice period" contract'` only returns passages that contain *notice period* in that order; the other words only affect ranking.
- **`ask` prints only what could be checked.** The checked answer goes to the normal output; anything the files do not back goes to the error output, so saving the output never saves an unverified claim. Exit status: `0` answered (or passages shown), `4` no answer or none that could be verified, `1` error.
- **Big files:** a file bigger than the "largest searchable file" is stored in the ZIP but not made searchable. The default depends on your computer's memory (256 MB on an 8 GB Mac, 2 GB on 64 GB). `knowzip estimate` names such files and the memory they would need; raise the limit with `--max-file-size 1GB` (in the app: Settings, *Largest file to make searchable*). A value your computer cannot safely handle is refused with the numbers, and a file is only read when it is expected to fit in the memory that is free at that moment. A ZIP made by someone else is held to 256 MB unless you choose the limit yourself.
- **Text encodings:** UTF-8 and UTF-16 are read directly. Other encodings (Shift_JIS, GBK, Windows-1252 and so on) are read as the file declares or as detected, reported in the build output, and refused rather than indexed as gibberish when they do not read as text.
- **Tables and JSON:** each long row (CSV) or item (a JSON array) is its own passage, so a source says `row 1299`, not `rows 1275-1300`. CSV separators `, ; | tab` are detected.

---

## Models

KnowZIP uses two kinds of small open models. They are **downloaded once, stored outside your ZIPs**, and shared by all your archives.

| Model | What it does | Notes |
|---|---|---|
| **multilingual-e5-small** (search by meaning) | Turns passages into numbers so meaning can be searched, in 100 languages | Two builds: **fp16** (recommended: about twice as fast, less memory, 252 MB download) and **int8** (smaller download, 135 MB). Archives remember which one made them, and the matching one is used automatically. |
| **Answer model** (optional) | Writes the answer from the passages | Qwen3 0.6B, 1.7B, 4B, Qwen3.5 4B, SmolLM3 3B, chosen to fit your computer's memory. You can also import your own GGUF model or use a local Ollama server. |

Every catalogue entry is pinned to an exact revision and checked against its published SHA-256 before use. Downloads can be paused and resumed, and you can move models to another computer with an offline bundle. Details in [`docs/model-management.md`](docs/model-management.md).

---

## Privacy and security

- **Nothing leaves your computer.** No telemetry, no accounts. Model servers are only accepted on your own machine. The page that shows your documents cannot load anything from the internet.
- **ZIP files are treated as hostile.** KnowZIP defends against path tricks (ZIP Slip), decompression bombs, crafted Office files and PDFs, XML attacks, booby-trapped search indexes, and documents that try to give the AI instructions. This was tested with fuzzing (tens of thousands of corrupted inputs) and attack files, and the problems that testing found were fixed. All the code is memory-safe Rust with no `unsafe`.
- **Your originals are safe.** Extraction never overwrites existing files, and building never changes your source files.
- **Honest limits:** parsers run inside the app (a very pathological file can keep a processor core busy), and the integrity checks catch damage, not deliberate forgery. The full list is in [`docs/security.md`](docs/security.md).

---

## Speed and size (measured on a MacBook Air M1, 8 GB)

| | Result |
|---|---|
| Open the app | about 0.3 seconds, about 70 MB of memory when idle |
| Keyword index of 651 files (9 MB of text) | under 2 seconds |
| Search by meaning | roughly 9 to 11 passages per second with the fp16 model, so a few thousand passages take minutes, not seconds |
| Memory while search-by-meaning model is loaded | about 0.8 GB (freed automatically after a few idle minutes) |
| Added by the index | a few MB for a few thousand passages (it mostly compresses well) |

KnowZIP tells you the expected time and disk space before it starts, and refuses to start if the disk is too full. On battery power it uses one processor core to save energy. Full numbers and how they were measured: [`docs/performance.md`](docs/performance.md).

---

## What works and what does not (yet)

**Works and is tested:** everything above on macOS with Apple silicon: building, indexing, searching, answering with citations, the evidence ratings, drag and drop, Open With, the model manager, the in-place update and recovery, the extract action, the setup wizard, the command line. 168 automated tests, 37 interface tests (including an accessibility checker), a fuzzing and attack suite, and a retrieval evaluation (`docs/evaluation.md`).

**Honest caveats**
- **Windows and Linux** are built by the automated checks but nobody has run the app there yet.
- **GPU options** (NVIDIA CUDA, Vulkan, Windows DirectML) are in the code and compile in automation, but have never been run on real hardware. Apple Metal works. Core ML works but is not faster for this model. See [`docs/acceleration.md`](docs/acceleration.md).
- **The Finder right-click item** is installed and registered correctly with macOS, but the final click in Finder's menu has not been tried by hand.
- **Screen readers:** automated accessibility checks pass, but a real VoiceOver or NVDA session has not been done.
- **Answer quality depends on the small model.** In our test the smallest model answered about 56 to 60 percent of questions correctly, and searching across languages is still weak (about 14 percent on first try). The evidence rating exists precisely because of this: treat *Weak* answers as leads, not facts. Bigger models do better.
- **The app is not signed**, so other Macs show a one-time warning.
- **Not built yet:** OCR for images and scanned PDFs, reading source code by structure, a published PyPI release (the pip package builds and installs locally, but nothing has been published yet beyond the name-reserving placeholder). Testing on other systems is in [Help us test](#help-us-test-other-systems-and-gpus).

---

## Help us test other systems and GPUs

KnowZIP has been used and tested by hand on **one computer: a MacBook Air with Apple silicon (macOS 15)**. Everything else is untested in practice. The code for other systems exists and compiles in automated checks, but nobody has run it, so it will very likely have bugs we cannot see from here. **We would love your help.**

**Especially welcome**
- **Windows** (10 or 11): the desktop app, the `knowzip` command, file association and drag and drop, the DirectML option.
- **Linux** (any distribution): the desktop app (needs WebKitGTK), the command line, the Vulkan and CUDA options.
- **Intel Macs** and **older macOS versions** (the app targets macOS 12 and later).
- **GPUs:** NVIDIA (CUDA), AMD and Intel (Vulkan), Windows GPUs (DirectML). These backends have never run on real hardware, so a report that "it works, and it was this fast" is as valuable as a bug report.
- **Screen reader users:** VoiceOver, NVDA, JAWS or Orca. The accessibility work so far is automated checks only.
- **Real documents:** your own mix of PDFs, Office files and notes, especially in languages other than English.

**What to try:** install it, build an index for a folder of your own files, search, ask a question, extract a file, and (if you have a GPU) turn on the matching option in Settings, then tell us whether it was used and how long indexing took.

**How to report**
- Open an issue on GitHub and include your operating system and version, your computer and GPU, how you installed KnowZIP, the output of `knowzip hardware`, what you did, and what you expected compared with what happened. Screenshots help.
- **Found the cause? Send a pull request.** Fixes, ports, tests and documentation improvements are all welcome, and so are suggestions and ideas, even half-formed ones. See [`CONTRIBUTING.md`](CONTRIBUTING.md) for how to build, test and what we look for.
- Security problems: please report them privately (see [`docs/security.md`](docs/security.md)) instead of opening a public issue.

---

## For developers

```
crates/archive          ZIP building, inspecting, safe extraction, in-place update with journal
crates/extractor        text out of each file format
crates/indexer          chunking, summaries, entities, building and estimating
crates/knowledge        the .knowzip format: manifest, SQLite catalog, vectors
crates/retrieval        keyword, meaning and entity search, rank fusion, query routing
crates/answer           context, prompts, citation checking, evidence rating
crates/inference        the embedding model (ONNX Runtime) and answer models (llama.cpp or Ollama)
crates/model-manager    model catalogue, hardware advice, verified downloads
crates/verifier         integrity checks
crates/hardware-detection   what this computer can do
apps/cli                the knowzip command
apps/desktop            the Tauri desktop app (Rust core, plain HTML/JS interface)
tests/security          fuzzers and attack tests
benchmarks/             retrieval evaluation and measurements
```

```bash
cargo test --workspace --exclude knowzip-security-tests      # main tests
cargo test --release -p knowzip-security-tests               # fuzzing and attack tests
(cd apps/desktop/ui-tests && npm install && npm test)        # interface and accessibility tests
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check                                             # licenses and known vulnerabilities
```

More: [`docs/architecture.md`](docs/architecture.md), [`docs/development.md`](docs/development.md), [`docs/archive-spec.md`](docs/archive-spec.md) (the file format), [`docs/answering.md`](docs/answering.md) (how answers are checked), [`docs/desktop.md`](docs/desktop.md), [`docs/evaluation.md`](docs/evaluation.md), [`docs/release.md`](docs/release.md) (signing and releasing), [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md). The original specification is in [`docs/spec.txt`](docs/spec.txt).

---

## License

MIT, Copyright (c) 2026 Saicharan Sreedhara. You may use, modify and redistribute KnowZIP, including commercially, as long as the copyright notice and the license text in [`LICENSE`](LICENSE) stay with copies of the code. Third-party components (llama.cpp, ONNX Runtime, the Rust libraries and the models) keep their own licenses, listed in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

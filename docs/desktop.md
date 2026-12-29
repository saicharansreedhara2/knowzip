# Desktop app

Tauri 2 (stable 2.13) with a dependency-free HTML/CSS/JavaScript interface (no framework, no build step), so it starts fast and uses little memory.

```
apps/desktop/
  src-tauri/src/core.rs       all behaviour, no GUI dependency (tested directly)
  src-tauri/src/commands.rs   thin async Tauri commands; blocking work runs on a worker pool
  src-tauri/src/settings.rs   persisted settings (settings.json in the app config folder)
  src-tauri/src/dto.rs        the plain data sent to the UI
  ui/                         index.html, style.css, app.js
  ui-tests/                   jsdom smoke tests of the UI against a fake backend
```

## Run and build
```
cargo run -p knowzip-desktop --features metal          # macOS, runs models itself on the GPU
cargo run -p knowzip-desktop --features llama          # other platforms, CPU
cargo run -p knowzip-desktop                           # no built-in runtime; uses a local Ollama server
cd apps/desktop/src-tauri && cargo tauri build --features metal --bundles app   # KnowZIP.app, about 61 MB (needs: cargo install tauri-cli --version 2.13.1 --locked)
cd apps/desktop/ui-tests && npm install && npm test    # UI tests
```

## Screens
- **Home**: open a ZIP, create a KnowZIP from a folder, recent archives, model status.
- **Archive**: file list with filter, preview of any text file (first 200 KB), search inside the documents (keyword + meaning, matches highlighted), index status, and a clear offer to build an index when there is none. Building writes a new file next to the original; the original is never modified or overwritten. Progress shows the stage, the file or passage count, an estimated time remaining once the embedding stage has enough samples, and a Cancel button that leaves no partial file.
- **Ask**: conversation with streaming answers (shown as a draft until checked; text the files do not back is labelled "Not verified"), an evidence rating (Strong / Moderate / Weak / Insufficient) with the reasons, verified citations with the supporting passage and a link to open the file, the full list of passages the model saw, Stop (button or Esc), Copy answer, and short follow-up questions that borrow the previous question for retrieval.
- **Models**: this computer's hardware and memory budget, a first-time setup banner (what is required, what is recommended, exact sizes), every catalogue model with size, license, fit on this computer and status, download with an explicit size confirmation, pause/resume, verify, use, remove, import your own GGUF.
- **Settings**: model folder, answer backend (automatic / built-in / Ollama), Ollama model and address (loopback only), processor use, GPU use, number of passages, context size, answer length, default for search by meaning, the largest file to make searchable (Automatic from this computer's memory, or a choice the computer can handle; bigger files stay in the ZIP but are not searchable), privacy statement, cache listing and clearing.

Keyboard: Ctrl/Cmd+O open, Ctrl/Cmd+1-5 switch screens, Ctrl/Cmd+K focus the question or search box, Enter to ask, Shift+Enter newline, Esc stops an answer. Navigation uses real buttons with `aria-current`; the answer area is an `aria-live` region; light and dark themes follow the system; animations respect reduced-motion.

## Security model
- Archive contents, file names and model output are untrusted. The UI builds the page with `createElement`/`textContent` only (`h()` in `app.js`); it never assigns HTML. The UI tests plant `<img onerror>` in a file name, `<script>` in a file preview, and `<b>` in model output and assert nothing is created or executed.
- Content-Security-Policy: `default-src 'self'; script-src 'self'; style-src 'self'; connect-src ipc:` plus no frames, objects or forms. The page cannot load remote content or run inline scripts.
- The page has only the `core:default` capability. File pickers are opened by the backend, not exposed to the page. Previews can only name entries that exist in the open archive.
- Downloads need the exact byte count shown to the user to be passed back (`DownloadPlan::approve`). Answer generation only talks to loopback addresses.
- Nothing is sent anywhere except model downloads the user confirmed.

## Known gaps
- Tested on macOS only. No Windows/Linux build has been run.
- The app icon is a placeholder. The bundle is only ad-hoc signed, not signed with a Developer ID or notarized, so another Mac's Gatekeeper will warn about it. The minimum macOS version is set to 12 in `tauri.conf.json` (llama.cpp needs `std::filesystem`, which Tauri's default floor of 10.13 does not provide). The `.dmg` target was not built.
- No drag-and-drop of ZIP files onto the window, and no "extract files" action (use any ZIP tool; the files are ordinary).
- Follow-ups are basic (previous question added to retrieval for short questions); there is no conversation memory in the model prompt.
- The Neural Engine is not used. Embeddings run on the CPU through ONNX Runtime.
- Accessibility was designed in (keyboard, roles, contrast, live regions) but has not been checked with a screen reader.
- The first answer after launch loads the model (about half a second warm; about 18 seconds the very first time on a Mac while GPU shaders compile). The UI shows "Thinking…" but not yet a dedicated loading message.


## Creating a KnowZIP from files and folders
**Create a KnowZIP from files or folders** (Home) opens one panel: add files and folders with the pickers or by dropping them on the window, see the exact layout the new ZIP will have (names, renames, items left out and why), see the estimate (size, time, disk space), choose whether to include search by meaning, and choose where to save. Layout rules: a single folder keeps its contents at the top level; several items are stored relative to their closest common folder; the same file chosen twice is stored once; name clashes are renamed `name (2).ext`, never overwritten; symbolic links, unreadable files, `.DS_Store`/`Thumbs.db`/`desktop.ini` and the output file itself are skipped and listed. The preview, the estimate and the builder use one planner, so they cannot disagree.

## Adding an index to an existing ZIP
The default writes a **new ZIP** (entries are copied as stored, so dates and permissions are kept and nothing is recompressed). **Update this ZIP itself** is an explicit option: it adds only the index, needs almost no extra space, and is protected by a journal, full verification and automatic rollback (see `docs/security.md`). It is unavailable for a ZIP that already has an index.

## Getting files into the app
* Drag a ZIP, files or folders onto the window or the Dock icon. A single ZIP opens; anything else starts the create panel.
* **Open With** on a `.zip` (KnowZIP is registered as an alternative viewer, never the default).
* **Settings > Finder right-click menu** (macOS) adds *Create KnowZIP* under Quick Actions for any selection. It is a standard Automator service whose only action is `open -b app.knowzip.desktop "$@"`; remove it from the same place.
* Command line / second launch: paths are handed to the running window (single-instance).

## Memory and power
Models are loaded on first use and freed after a configurable idle time (default 5 minutes, never while a job runs); they reload on demand. Indexing and embedding use one core (Efficient), two (Balanced) or all (Maximum); on battery power or in low power mode they drop to one core unless turned off. Spin-waiting in the model runtime is always off. Measurements are in `docs/performance.md`.

## The `knowzip` command
Settings > Command line adds a link named `knowzip` (in `/usr/local/bin` if writable, otherwise `~/.local/bin`, with the PATH line to add) that points at the app itself. The app checks the name it was started under and behaves as the command line tool when it is `knowzip`, so no second program is shipped. It never replaces a different program named `knowzip`, and Remove only deletes links it made. macOS and Linux only; Windows would need a console-subsystem helper.

## First-run setup, extracting, and accessibility
* **First run:** a five-step setup (welcome and privacy, search by meaning, answers, Finder and command-line shortcuts, done). Every download shows its size and license first, any step can be skipped, and it can be run again from Settings. If the app is opened with a file, the setup waits until next time.
* **Extract:** *Extract all files* (Archive) and *Extract this file* (preview) copy files into a **new folder** next to where you choose, named after the ZIP and numbered if taken, with progress and Cancel; nothing existing is touched, a failed or cancelled extraction removes what it started, and links inside ZIPs are never recreated.
* **Accessibility:** automated checks (axe-core over every screen and the dialogs, heading order, focus moving to the new screen's heading, progress bars with values, errors announced as alerts, shortcut hints hidden from screen readers, WCAG AA contrast on both themes, reduced-motion respected) run with the UI tests. This is **not** a substitute for a session with VoiceOver or NVDA by a screen-reader user, which has not been done.

## Asking about the right ZIP
Ask is always about one ZIP, shown in a picker at the top (name, whether it is searchable). The picker lists the open ZIP and recent ones (same file names in different folders show their folder) and **Open another ZIP...**. Switching keeps the conversation you leave: each ZIP has its own, kept in memory until you quit KnowZIP (nothing is written to disk), and the picker shows how many questions each has. It is locked while an answer is being written, a ZIP that fails to open leaves you where you were, and *Clear this conversation* starts over for the current ZIP. Rebuilding a ZIP's index starts its conversation fresh, because older answers no longer apply. Asking across several ZIPs at once is not supported yet.

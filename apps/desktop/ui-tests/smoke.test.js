'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');

const UI = path.join(__dirname, '..', 'ui');
const html = fs.readFileSync(path.join(UI, 'index.html'), 'utf8').replace(/<script src="app.js"><\/script>/, '');
const appJs = fs.readFileSync(path.join(UI, 'app.js'), 'utf8');
const tick = (ms = 25) => new Promise((r) => setTimeout(r, ms));

const MODELS = {
  folder: '/models', native_backend: true, recommended: 'qwen3-1.7b-q4_k_m',
  hardware: { summary: 'macOS 15 (aarch64), 8 cores, 8.0 GiB RAM', os: 'macOS', arch: 'aarch64', cpu: 'Apple M1', cores: 8, ram_bytes: 8e9, free_ram_bytes: 3e9, free_disk_bytes: 40e9, accelerators: ['Metal'], model_budget_bytes: 3.7e9, budget_explanation: '8 GiB minus reserves' },
  models: [
    { preferred: false, id: 'multilingual-e5-small-int8', kind: 'embedding', name: 'multilingual-e5-small (int8)', publisher: 'Microsoft', license: 'mit', quantization: 'int8', tier: 'default', runtime: 'ONNX Runtime', notes: '', download_bytes: 135e6, status: 'installed', status_detail: null, active: false, recommended: false, fit: null, memory_bytes: null, fit_notes: [] },
    { preferred: true, id: 'multilingual-e5-small-fp16', kind: 'embedding', name: 'multilingual-e5-small (fp16)', publisher: 'Microsoft', license: 'mit', quantization: 'fp16', tier: 'recommended', runtime: 'ONNX Runtime', notes: 'Recommended for search by meaning: about twice as fast with the same quality. The base model is MIT licensed.', download_bytes: 252e6, status: 'not_installed', status_detail: null, active: false, recommended: false, fit: null, memory_bytes: null, fit_notes: [] },
    { id: 'qwen3-1.7b-q4_k_m', kind: 'generation', name: 'Qwen3 1.7B', publisher: 'Qwen', license: 'apache-2.0', quantization: 'Q4_K_M', tier: 'recommended', runtime: 'llama.cpp (GGUF)', notes: 'Good step up.', download_bytes: 1107e6, status: 'not_installed', status_detail: null, active: false, recommended: true, fit: 'comfortable', memory_bytes: 1.9e9, fit_notes: [] },
    { id: 'qwen3-4b-q4_k_m', kind: 'generation', name: 'Qwen3 4B', publisher: 'Qwen', license: 'apache-2.0', quantization: 'Q4_K_M', tier: 'recommended', runtime: 'llama.cpp (GGUF)', notes: '', download_bytes: 2497e6, status: 'installed', status_detail: null, active: true, recommended: false, fit: 'tight', memory_bytes: 3.4e9, fit_notes: ['upper bound'] },
  ],
};
const SETTINGS = { model_dir: null, backend: 'auto', ollama_model: 'qwen3:0.6b', ollama_endpoint: 'http://127.0.0.1:11434', context_tokens: 1800, max_sources: 3, max_answer_tokens: 300, performance: 'balanced', gpu: 'auto', embed_by_default: true, recent: ['/Users/me/docs.zip'], onboarded: true };
const EVIL = '<img src=x onerror="window.__pwned=1">.txt';
const archive = (status = 'ready') => ({
  path: '/Users/me/docs.zip', name: 'docs.zip', size_bytes: 5000, file_count: 2, uncompressed_bytes: 9000,
  entries: [{ path: EVIL, size: 10, compressed: 8 }, { path: 'policy.txt', size: 500, compressed: 300 }],
  knowledge: { entities: 12, relations: 5, status, problems: status === 'damaged' ? ['catalog.sqlite was modified'] : [], documents: 2, chunks: 5, unsupported: [{ path: 'blob.bin', reason: 'no extractor for .bin files' }], semantic: { in_archive: false, model: null, available: false, note: null } },
});
const answer = (over = {}) => ({
  question: 'q', text: 'Staff receive 27 days of leave [S1]. <b>bold</b>', abstained: false, used_model: true, model: 'llama.cpp:x', query_type: 'Numerical',
  evidence: { level: 'strong', label: 'Strong evidence', reasons: ['all 1 citation(s) verified against 1 file(s)'], relevance: 0.9, coverage: 1, citation_validity: 1, conflicts: [], ambiguous: false },
  citations: [{ n: 1, path: 'policy.txt', location: 'document', support: 'verified', matched_by_verification: false, passage: 'Full-time staff receive 27 days of annual leave.' },
    { n: 2, path: null, location: null, support: 'unknown', matched_by_verification: false, passage: null }],
  sources: [{ n: 1, path: 'policy.txt', location: 'document', text: 'Full-time staff receive 27 days of annual leave.' }],
  retrieve_ms: 12, first_token_ms: 480, generate_ms: 900, ...over,
});

/** Boot the UI against a fake backend. `handlers[cmd]` may be a value or function. */
async function boot(handlers = {}) {
  const dom = new JSDOM(html, { runScripts: 'outside-only', pretendToBeVisual: true, url: 'http://localhost/' });
  const w = dom.window;
  const calls = []; const listeners = {};
  const base = { get_settings: SETTINGS, models: MODELS, cache_info: { partial_download_bytes: 0, partial_files: 0, recent_archives: 1 } };
  w.__TAURI__ = {
    core: { invoke: async (cmd, args) => {
      calls.push([cmd, args]);
      const h = cmd in handlers ? handlers[cmd] : base[cmd];
      if (h === undefined) return null;
      if (h instanceof Error) throw h.message;
      return typeof h === 'function' ? h(args) : h;
    } },
    event: { listen: async (name, cb) => { listeners[name] = cb; return () => { delete listeners[name]; }; } },
  };
  w.HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  w.HTMLDialogElement.prototype.close = function (v) { this.open = false; this.returnValue = v; this.dispatchEvent(new w.Event('close')); };
  w.Element.prototype.scrollIntoView = () => {};
  w.eval(appJs);
  await tick();
  const $ = (s) => w.document.querySelector(s);
  const $$ = (s) => [...w.document.querySelectorAll(s)];
  const click = async (el) => { assert.ok(el, 'element to click exists'); el.dispatchEvent(new w.MouseEvent('click', { bubbles: true })); await tick(); };
  const byText = (sel, text) => $$(sel).find((e) => e.textContent.includes(text));
  return { w, $, $$, calls, listeners, click, byText, called: (c) => calls.filter((x) => x[0] === c).map(([n, a]) => [n, JSON.parse(JSON.stringify(a ?? null))]), text: () => w.document.body.textContent };
}

test('home shows actions, model status and recent archives', async () => {
  const ui = await boot();
  assert.match(ui.$('#screen-home').textContent, /Open a ZIP/);
  assert.match(ui.$('#screen-home').textContent, /Search by meaning: installed/);
  assert.match(ui.$('#screen-home').textContent, /Qwen3 4B/);
  assert.ok(ui.byText('#screen-home button', 'docs.zip'), 'recent archive listed');
  assert.equal(ui.$('#nav [aria-current="page"]').dataset.screen, 'home');
});

test('opening an archive lists files as inert text, never as HTML', async () => {
  const ui = await boot({ pick_zip: '/Users/me/docs.zip', open_archive: archive(), preview: { path: EVIL, size: 10, kind: 'text', text: '<script>window.__pwned=2</script>', truncated: false, summary: 'A <i>summary</i> of the file.', outline: ['One', 'Two'] } });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  assert.equal(ui.$('#nav [aria-current="page"]').dataset.screen, 'archive');
  assert.match(ui.$('#screen-archive').textContent, /docs\.zip/);
  assert.match(ui.$('#screen-archive').textContent, /Searchable/);
  assert.ok(ui.text().includes(EVIL), 'hostile file name is shown literally');
  assert.equal(ui.$$('#screen-archive img').length, 0, 'no element was created from the file name');
  await ui.click(ui.byText('.file', 'onerror'));
  assert.equal(ui.$('#preview-pane pre').textContent, '<script>window.__pwned=2</script>');
  assert.match(ui.$('#preview-pane').textContent, /Summary: A <i>summary<\/i> of the file\./, 'stored summary is shown as text');
  assert.match(ui.$('#preview-pane').textContent, /Sections: One · Two/);
  assert.equal(ui.$$('#preview-pane i').length, 0);
  assert.equal(ui.$$('#screen-archive script').length, 0);
  assert.equal(ui.w.__pwned, undefined, 'nothing executed');
  // filtering
  const f = ui.$('#file-filter'); f.value = 'policy'; f.dispatchEvent(new ui.w.Event('input'));
  assert.equal(ui.$$('#screen-archive .file').length, 1 + 0, 'filter keeps matching files only');
  assert.match(ui.text(), /1 file cannot be searched/);
});

test('content search highlights matches with <mark> built from text', async () => {
  const hit = { path: 'policy.txt', location: 'document', heading: null, snippet: '…receive 27 [days] of <b>annual</b> [leave]…', score: 1, found_by: ['keyword', 'meaning'] };
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), search: [hit] });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  ui.$('#content-search').value = 'days';
  await ui.click(ui.byText('#screen-archive button', 'Search'));
  const marks = ui.$$('#screen-archive mark').map((m) => m.textContent);
  assert.deepEqual(marks, ['days', 'leave']);
  assert.ok(ui.text().includes('<b>annual</b>'), 'markup in a snippet stays literal text');
  assert.equal(ui.$$('#screen-archive b').length, 0);
  assert.deepEqual(ui.called('search')[0][1], { query: 'days', mode: 'hybrid' });
});

const EST = (over = {}) => ({ files: 2, searchable_files: 2, source_text: '9 KB', index_text: '40 KB to 90 KB', output_text: '60 KB to 120 KB', time_text: 'under a minute', time_keyword_text: 'under a minute', required_text: '70 MB', free_text: '20.0 GB', enough_space: true, in_place: false, notes: [], ...over });
const PLAN = (over = {}) => ({ total_files: 4, total_size: '12.0 KB', top_level: [{ name: 'Reports/', files: 3 }, { name: 'loose.txt', files: 1 }], files: [{ path: 'Reports/q1.txt', size: '2 KB' }, { path: EVIL, size: '1 KB' }], files_hidden: 2, skipped: [{ path: '/x/Reports/link.txt', reason: 'symbolic link (not followed)' }], skipped_total: 1, renamed: [{ from: 'a.txt', to: 'a (2).txt' }], duplicates_ignored: 1, ...over });

test('an unindexed archive offers a new ZIP by default, shows the estimate, and builds with progress', async () => {
  let resolveBuild;
  const ui = await boot({
    pick_zip: '/x/plain.zip', open_archive: archive('none'), pick_save: '/x/plain.knowzip.zip', estimate_build: EST(),
    build_index: () => new Promise((r) => { resolveBuild = () => r(archive('ready')); }),
  });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  assert.match(ui.$('#screen-archive').textContent, /no search index yet/);
  assert.doesNotMatch(ui.$('#screen-archive').textContent, /null/, 'no stray "null" text');
  await ui.click(ui.byText('button', 'Build search index'));
  assert.equal(ui.$('#nav [aria-current="page"]'), null, 'the build panel is not a nav item');
  assert.ok(ui.$('#mode-new').checked, 'saving a new ZIP is the default');
  assert.ok(ui.$('#embed-cb').checked, 'search by meaning is on by default when the model is installed');
  assert.match(ui.$('#estimate').textContent, /40 KB to 90 KB/);
  assert.match(ui.$('#estimate').textContent, /20\.0 GB free/);
  assert.equal(ui.$('#go').disabled, true, 'cannot build before choosing where to save');
  await ui.click(ui.$('#pick-target'));
  assert.equal(ui.$('#target-path').textContent, '/x/plain.knowzip.zip');
  assert.equal(ui.$('#go').disabled, false);
  const est = ui.called('estimate_build').at(-1)[1];
  assert.deepEqual([est.sources, est.embed, est.inPlace, est.target], [['/Users/me/docs.zip'], true, false, '/x/plain.knowzip.zip']);
  await ui.click(ui.$('#go'));
  const b = ui.called('build_index')[0][1];
  assert.deepEqual([b.source, b.target, b.embed], ['/Users/me/docs.zip', '/x/plain.knowzip.zip', true]);
  ui.listeners['index-progress']({ payload: { stage: 'indexing', done: 1, total: 4, current: 'a.txt' } });
  assert.match(ui.$('#screen-archive').textContent, /Reading file 2 of 4: a\.txt/);
  ui.listeners['index-progress']({ payload: { stage: 'embedding', done: 30, total: 60, current: null } });
  assert.match(ui.$('#screen-archive').textContent, /30 of 60 passages/);
  assert.equal(ui.$('#screen-archive .progress > div').style.width, '50%');
  await ui.click(ui.byText('#screen-archive button', 'Cancel'));
  assert.equal(ui.called('cancel_work').length, 1);
  resolveBuild(); await tick(50);
  assert.match(ui.$('#screen-archive').textContent, /Searchable/);
});

test('updating a ZIP in place is opt-in, explained, and needs a second confirmation', async () => {
  let resolveBuild;
  const ui = await boot({ pick_zip: '/x/plain.zip', open_archive: archive('none'), estimate_build: (a) => EST({ in_place: a.inPlace, required_text: a.inPlace ? '8 MB' : '70 MB' }),
    build_index_in_place: () => new Promise((r) => { resolveBuild = () => r(archive('ready')); }) });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  await ui.click(ui.byText('button', 'Build search index'));
  assert.match(ui.$('#screen-create').textContent, /Changes the original file/);
  assert.ok(!ui.$('#mode-inplace').checked && !ui.$('#mode-inplace').disabled);
  ui.$('#mode-inplace').checked = true; ui.$('#mode-inplace').dispatchEvent(new ui.w.Event('change')); await tick();
  assert.equal(ui.called('estimate_build').at(-1)[1].inPlace, true);
  assert.match(ui.$('#estimate').textContent, /8 MB/);
  assert.equal(ui.$('#pick-target'), null, 'no save-as step when updating in place');
  assert.equal(ui.$('#go').textContent, 'Update this ZIP');
  await ui.click(ui.$('#go'));
  assert.ok(ui.$('#confirm').open, 'asks before changing the original');
  assert.match(ui.$('#confirm').textContent, /put the file back exactly/);
  await ui.click(ui.byText('#confirm button', 'Cancel'));
  assert.equal(ui.called('build_index_in_place').length, 0);
  await ui.click(ui.$('#go'));
  await ui.click(ui.byText('#confirm button', 'Update this ZIP'));
  assert.deepEqual(ui.called('build_index_in_place')[0][1], { source: '/Users/me/docs.zip', embed: true });
  resolveBuild(); await tick(50);
  assert.match(ui.$('#screen-archive').textContent, /Searchable/);
});

test('in-place is not offered for a ZIP that already has an index problem', async () => {
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive('damaged'), estimate_build: EST() });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  await ui.click(ui.byText('button', 'Build search index'));
  assert.ok(ui.$('#mode-inplace').disabled);
  assert.match(ui.$('#screen-create').textContent, /Not available/);
});

test('creating from a selection previews the exact layout, renamed files, and left-out items as text', async () => {
  const ui = await boot({
    pick_files: ['/a/Reports/q1.txt', '/a/loose.txt'], pick_folders: ['/a/Reports'], plan_selection: PLAN(), estimate_build: EST(),
    pick_save: '/out/KnowZIP.zip', create_archive: () => archive('ready'),
  });
  await ui.click(ui.byText('button', 'Create a KnowZIP'));
  assert.equal(ui.$('#screen-create').hidden, false);
  assert.equal(ui.$('#go').disabled, true, 'nothing chosen yet');
  assert.match(ui.$('#sources').textContent, /Nothing chosen yet/);
  await ui.click(ui.$('#add-files'));
  await ui.click(ui.$('#add-folders'));
  assert.deepEqual(ui.called('plan_selection').at(-1)[1].sources, ['/a/Reports/q1.txt', '/a/loose.txt', '/a/Reports']);
  assert.match(ui.$('#layout').textContent, /will contain 4 files \(12\.0 KB\)/);
  assert.match(ui.$('#layout').textContent, /Reports\/ \(3 files\)/);
  assert.match(ui.$('#layout').textContent, /a \(2\)\.txt/);
  assert.match(ui.$('#layout').textContent, /and 2 more/);
  assert.match(ui.$('#layout').textContent, /1 item left out/);
  assert.match(ui.$('#layout').textContent, /symbolic link/);
  assert.match(ui.$('#layout').textContent, /chosen more than once/);
  assert.ok(ui.$('#layout').textContent.includes(EVIL));
  assert.equal(ui.$$('#screen-create img').length, 0, 'a hostile file name never becomes markup');
  assert.equal(ui.w.__pwned, undefined);
  await ui.click(ui.$('#pick-target'));
  assert.equal(ui.$('#go').disabled, false);
  await ui.click(ui.$('#go'));
  assert.deepEqual(ui.called('create_archive')[0][1], { sources: ['/a/Reports/q1.txt', '/a/loose.txt', '/a/Reports'], target: '/out/KnowZIP.zip', embed: true });
  assert.match(ui.$('#screen-archive').textContent, /Searchable/);
});

test('a source can be removed, and the build button follows what is valid', async () => {
  const ui = await boot({ pick_files: ['/a/x.txt', '/a/y.txt'], plan_selection: PLAN(), estimate_build: EST(), pick_save: '/o.zip' });
  await ui.click(ui.byText('button', 'Create a KnowZIP'));
  await ui.click(ui.$('#add-files'));
  assert.equal(ui.$$('#sources li').length, 2);
  await ui.click(ui.byText('#sources button', 'Remove'));
  assert.equal(ui.$$('#sources li').length, 1);
  await ui.click(ui.byText('#screen-create button', 'Clear'));
  assert.match(ui.$('#sources').textContent, /Nothing chosen yet/);
  assert.equal(ui.$('#go').disabled, true);
});

test('not enough disk space blocks the build and says why; battery and size notes are shown', async () => {
  const notes = ['Because this computer is running on battery, indexing uses one processor core to save battery and keep the fan quiet. It takes longer; plug in for full speed.', 'Not enough free space: about 5.0 GB is needed and 1.0 GB is available where the result will be saved.'];
  const ui = await boot({ pick_files: ['/a/big.txt'], plan_selection: PLAN(), pick_save: '/o.zip', estimate_build: EST({ enough_space: false, free_text: '1.0 GB', required_text: '5.0 GB', notes }) });
  await ui.click(ui.byText('button', 'Create a KnowZIP'));
  await ui.click(ui.$('#add-files'));
  await ui.click(ui.$('#pick-target'));
  assert.equal(ui.$('#go').disabled, true);
  assert.match(ui.$('#estimate').textContent, /running on battery/);
  assert.match(ui.$('#estimate').textContent, /Not enough free space/);
  assert.match(ui.$('#build-actions').textContent, /not enough free disk space/);
  assert.ok(ui.$$('#estimate .banner.bad').length === 1 && ui.$$('#estimate .banner.warn').length === 1);
});

test('dropping a ZIP opens it; dropping files starts a new ZIP; dropping onto the build screen adds to it', async () => {
  const ui = await boot({ open_archive: archive('none'), plan_selection: PLAN(), estimate_build: EST(), take_pending_open: [] });
  ui.listeners['tauri://drag-enter']({ payload: {} });
  assert.ok(ui.w.document.body.classList.contains('dragging'));
  ui.listeners['tauri://drag-leave']({ payload: {} });
  assert.ok(!ui.w.document.body.classList.contains('dragging'));
  ui.listeners['tauri://drag-drop']({ payload: { paths: ['/Users/me/docs.zip'] } }); await tick(50);
  assert.deepEqual(ui.called('open_archive')[0][1], { path: '/Users/me/docs.zip' });
  assert.equal(ui.$('#nav [aria-current="page"]').dataset.screen, 'archive');
  ui.listeners['tauri://drag-drop']({ payload: { paths: ['/d/a.txt', '/d/Folder'] } }); await tick(50);
  assert.equal(ui.$('#screen-create').hidden, false);
  assert.deepEqual(ui.called('plan_selection').at(-1)[1].sources, ['/d/a.txt', '/d/Folder']);
  ui.listeners['tauri://drag-drop']({ payload: { paths: ['/d/b.txt', '/d/a.txt'] } }); await tick(50);
  assert.deepEqual(ui.called('plan_selection').at(-1)[1].sources, ['/d/a.txt', '/d/Folder', '/d/b.txt'], 'added once, in order');
});

test('files opened by the system (Open With, Dock, command line) are picked up at launch and later', async () => {
  let queue = ['/launch/one.zip'];
  const ui = await boot({ open_archive: archive('ready'), take_pending_open: () => { const q = queue; queue = []; return q; }, plan_selection: PLAN(), estimate_build: EST() });
  assert.deepEqual(ui.called('open_archive')[0][1], { path: '/launch/one.zip' }, 'the file the app was launched with is opened');
  queue = ['/later/a.txt', '/later/b.txt'];
  await ui.listeners['open-paths']({ payload: null }); await tick(50);
  assert.deepEqual(ui.called('plan_selection').at(-1)[1].sources, ['/later/a.txt', '/later/b.txt']);
});

test('an interrupted in-place update is offered for recovery before the ZIP opens', async () => {
  let recovered = false;
  const ui = await boot({
    pick_zip: '/x/half.zip', recover_archive: () => { recovered = true; return 'The interrupted update was undone. The file is exactly as it was before.'; },
    open_archive: () => { if (!recovered) throw '[needs-recovery] An update of this ZIP was interrupted earlier, so the file may be half-written.'; return archive('none'); },
  });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  assert.ok(ui.$('#confirm').open);
  assert.match(ui.$('#confirm').textContent, /half-written/);
  assert.doesNotMatch(ui.$('#toast').textContent, /needs-recovery/, 'the marker is not shown to people');
  await ui.click(ui.byText('#confirm button', 'Recover'));
  await tick(50);
  assert.deepEqual(ui.called('recover_archive')[0][1], { path: '/x/half.zip' });
  assert.match(ui.$('#toast').textContent, /exactly as it was/);
  assert.match(ui.$('#screen-archive').textContent, /no search index yet/, 'the ZIP opens after recovery');
});

test('settings expose memory, battery and processor options and can free memory', async () => {
  let freed = false;
  const ui = await boot({ resources: () => ({ embedding_loaded: !freed, generation_loaded: false, power_source: 'battery', battery_percent: 42, low_power_mode: false }),
    unload_models: () => { freed = true; return true; }, get_settings: { ...SETTINGS, battery_aware: true, unload_after_minutes: 5, embed_per_sec: 6.2 }, set_settings: (a) => a.settings });
  await ui.click(ui.$('#nav [data-screen="settings"]'));
  await tick(50);
  assert.match(ui.$('#resources').textContent, /search by meaning/);
  assert.match(ui.$('#resources').textContent, /on battery \(42%\)/);
  assert.equal(ui.$('#s-unload_after_minutes').value, '5');
  assert.ok(ui.$('#s-battery_aware').checked);
  await ui.click(ui.$('#free-memory')); await tick(50);
  assert.equal(ui.called('unload_models').length, 1);
  assert.match(ui.$('#resources').textContent, /no models/);
  ui.$('#s-unload_after_minutes').value = '0'; ui.$('#s-battery_aware').checked = false;
  await ui.click(ui.byText('#screen-settings button', 'Save settings'));
  const saved = ui.called('set_settings')[0][1].settings;
  assert.equal(saved.unload_after_minutes, 0);
  assert.equal(saved.battery_aware, false);
  assert.equal(saved.embed_per_sec, 6.2, 'the learned speed is not lost when saving');
});

test('damaged and newer-format indexes are explained, not hidden', async () => {
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive('damaged') });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  assert.match(ui.$('#screen-archive').textContent, /damaged/i);
  assert.match(ui.$('#screen-archive').textContent, /catalog\.sqlite was modified/);
  assert.ok(ui.byText('#screen-archive button', 'Build search index'));
});

test('asking streams text, then shows verified sources and the evidence rating', async () => {
  let release;
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), ask: () => new Promise((r) => { release = () => r(answer()); }) });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  ui.w.document.querySelector('#nav button[data-screen="ask"]').click(); await tick();
  const ta = ui.$('#question'); ta.value = 'How many days of leave?';
  await ui.click(ui.$('#send'));
  assert.equal(ui.$('#send').disabled, true); assert.equal(ui.$('#stop').hidden, false);
  ui.listeners['ask-status']({ payload: 'Loading the model.' });
  assert.match(ui.$('.a .status').textContent, /Loading the model/);
  ui.listeners['ask-token']({ payload: 'Staff ' }); ui.listeners['ask-token']({ payload: 'receive' });
  assert.equal(ui.$('.streaming').textContent, 'Staff receive');
  release(); await tick(50);
  const card = ui.$('.a');
  assert.match(card.textContent, /Strong evidence/);
  assert.ok(card.textContent.includes('<b>bold</b>'), 'model output is literal text');
  assert.equal(ui.$$('.a b').length, 0);
  assert.match(card.textContent, /verified in the file/);
  assert.match(card.textContent, /no such source/);
  assert.match(card.textContent, /Full-time staff receive 27 days/);
  assert.equal(ui.$('#send').disabled, false);
  // follow-up sends the previous question for retrieval
  ui.$('#question').value = 'And managers?';
  ui.$('#send').click(); await tick();
  assert.deepEqual(ui.called('ask')[1][1], { question: 'And managers?', previous: 'How many days of leave?' });
  release(); await tick(50);
  assert.equal(ui.$$('.q').length, 2);
});

test('weak and abstained answers are labelled plainly', async () => {
  const weak = answer({ abstained: false, evidence: { ...answer().evidence, level: 'weak', label: 'Weak evidence', reasons: ['1 citation(s) could not be verified'] } });
  const none = answer({ abstained: true, text: '', evidence: { ...answer().evidence, level: 'insufficient', label: 'Insufficient evidence', reasons: ['the model found no answer in the retrieved sources'] }, citations: [] });
  let n = 0;
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), ask: () => (n++ === 0 ? weak : none) });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  ui.$('#nav button[data-screen="ask"]').click(); await tick();
  for (const q of ['first question', 'second question']) { ui.$('#question').value = q; ui.$('#send').click(); await tick(50); }
  const cards = ui.$$('.a');
  assert.match(cards[0].textContent, /Weak evidence/);
  assert.equal(cards[0].querySelector('details').open, true, 'reasons are expanded for weak answers');
  assert.match(cards[1].textContent, /do not contain enough information/);
  assert.match(cards[1].textContent, /Insufficient evidence/);
});

test('copy answer puts text and verified sources on the clipboard', async () => {
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), ask: answer() });
  let copied = '';
  Object.defineProperty(ui.w.navigator, 'clipboard', { value: { writeText: async (t) => { copied = t; } } });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  ui.$('#nav button[data-screen="ask"]').click(); await tick();
  ui.$('#question').value = 'q?'; ui.$('#send').click(); await tick(50);
  await ui.click(ui.byText('.a button', 'Copy answer'));
  assert.match(copied, /Staff receive 27 days/);
  assert.match(copied, /Source: policy\.txt \(document\)/);
  assert.doesNotMatch(copied, /unknown/);
  assert.match(copied, /Evidence: Strong evidence/);
});

test('errors from the backend are shown, not swallowed', async () => {
  const ui = await boot({ pick_zip: '/x.zip', open_archive: new Error('cannot open this ZIP: bad header') });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  assert.match(ui.$('#toast').textContent, /cannot open this ZIP: bad header/);
  assert.equal(ui.$('#toast .error') !== null, true);
});

/** The button with `label` inside the Models table row that mentions `model`. */
const rowButton = (ui, model, label) => ui.$$('#screen-models tr').find((r) => r.textContent.includes(model))?.querySelectorAll('button') && [...ui.$$('#screen-models tr').find((r) => r.textContent.includes(model)).querySelectorAll('button')].find((b) => b.textContent.includes(label));

test('downloads need explicit confirmation of the exact size', async () => {
  const plan = { items: [{ id: 'qwen3-1.7b-q4_k_m', name: 'Qwen3 1.7B (Q4_K_M)', bytes: 1107e6, license: 'apache-2.0', source: 'huggingface.co/unsloth/Qwen3-1.7B-GGUF' }], bytes_to_download: 1107e6, free_bytes: 40e9 };
  const ui = await boot({ download_plan: plan, download: true });
  ui.$('#nav button[data-screen="models"]').click(); await tick(50);
  assert.doesNotMatch(ui.$('#screen-models').textContent, /First-time setup/, 'nothing to set up: an embedding model and a generation model are installed');
  assert.match(ui.$('#screen-models').textContent, /Qwen3 1\.7B/);
  assert.match(ui.$('#screen-models').textContent, /Comfortable/);
  assert.match(ui.$('#screen-models').textContent, /Tight/);
  // declining downloads nothing
  await ui.click(rowButton(ui, 'Qwen3 1.7B', 'Download'));
  assert.match(ui.$('#confirm').textContent, /Download 1\.11 GB\?/);
  assert.match(ui.$('#confirm').textContent, /huggingface\.co\/unsloth/);
  await ui.click(ui.byText('#confirm button', 'Cancel'));
  assert.equal(ui.called('download').length, 0);
  // accepting sends exactly the number that was shown
  await ui.click(rowButton(ui, 'Qwen3 1.7B', 'Download'));
  await ui.click(ui.byText('#confirm button', 'Download'));
  assert.deepEqual(ui.called('download')[0][1], { ids: ['qwen3-1.7b-q4_k_m'], confirmedBytes: 1107e6 });
  ui.listeners['download-progress']?.({ payload: { model: 'qwen3-1.7b-q4_k_m', file: 'm.gguf', overall_done: 5e8, overall_total: 1107e6 } });
  await tick();
});

test('removing a model asks first', async () => {
  const ui = await boot({ remove_model: 1, });
  ui.$('#nav button[data-screen="models"]').click(); await tick(50);
  await ui.click(rowButton(ui, 'Qwen3 4B', 'Remove'));
  assert.match(ui.$('#confirm').textContent, /Remove Qwen3 4B\?/);
  await ui.click(ui.byText('#confirm button', 'Cancel'));
  assert.equal(ui.called('remove_model').length, 0);
});

test('settings are saved as typed values and validated server-side', async () => {
  const ui = await boot({ set_settings: (a) => a.settings });
  ui.$('#nav button[data-screen="settings"]').click(); await tick(50);
  ui.$('#s-max_sources').value = '5'; ui.$('#s-performance').value = 'maximum'; ui.$('#s-embed_by_default').checked = false;
  await ui.click(ui.byText('#screen-settings button', 'Save settings'));
  const sent = ui.called('set_settings')[0][1].settings;
  assert.equal(sent.max_sources, 5); assert.equal(sent.performance, 'maximum'); assert.equal(sent.embed_by_default, false);
  assert.equal(typeof sent.context_tokens, 'number');
  assert.match(ui.$('#screen-settings').textContent, /No account, no analytics, no tracking/);
  assert.match(ui.$('#screen-settings').textContent, /Clear cache/);
});

test('keyboard: Ctrl+number switches screens, aria-current follows, Esc stops asking', async () => {
  const ui = await boot();
  for (const [key, screen] of [['3', 'ask'], ['4', 'models'], ['5', 'settings'], ['1', 'home']]) {
    ui.w.document.dispatchEvent(new ui.w.KeyboardEvent('keydown', { key, ctrlKey: true, bubbles: true })); await tick(50);
    assert.equal(ui.$('#nav [aria-current="page"]').dataset.screen, screen);
    assert.equal(ui.$$('.screen').filter((s) => !s.hidden).length, 1);
  }
  assert.ok(ui.$$('#nav button').every((b) => b.tagName === 'BUTTON'), 'navigation is real buttons');
  assert.equal(ui.w.document.documentElement.lang, 'en');
});

test('first run explains what is required and what will be downloaded', async () => {
  const fresh = JSON.parse(JSON.stringify(MODELS));
  fresh.models.forEach((m) => { m.status = 'not_installed'; m.active = false; });
  const plan = { items: [{ id: 'multilingual-e5-small-int8', name: 'multilingual-e5-small (int8)', bytes: 135e6, license: 'mit', source: 'huggingface.co/Xenova/multilingual-e5-small' }, { id: 'qwen3-1.7b-q4_k_m', name: 'Qwen3 1.7B (Q4_K_M)', bytes: 1107e6, license: 'apache-2.0', source: 'huggingface.co/unsloth/Qwen3-1.7B-GGUF' }], bytes_to_download: 1242e6, free_bytes: 40e9 };
  const ui = await boot({ models: fresh, download_plan: plan, download: true });
  ui.$('#nav button[data-screen="models"]').click(); await tick(50);
  const banner = ui.$('#screen-models .banner').textContent;
  assert.match(banner, /First-time setup/);
  assert.match(banner, /Required for search by meaning/);
  assert.match(banner, /Recommended for answers/);
  assert.equal(ui.called('download').length, 0, 'nothing is downloaded just by opening the screen');
  await ui.click(ui.byText('.banner button', 'Download these'));
  assert.deepEqual(ui.called('download_plan')[0][1], { ids: ['multilingual-e5-small-fp16', 'qwen3-1.7b-q4_k_m'] }, 'the recommended embedding variant is offered');
  assert.match(ui.$('#confirm').textContent, /Download 1\.24 GB\?/);
  assert.match(ui.$('#confirm').textContent, /license mit/);
  assert.match(ui.$('#confirm').textContent, /license apache-2\.0/);
  await ui.click(ui.byText('#confirm button', 'Cancel'));
  assert.equal(ui.called('download').length, 0);
});

test('home guides a new user when no models are installed', async () => {
  const fresh = JSON.parse(JSON.stringify(MODELS));
  fresh.models.forEach((m) => { m.status = 'not_installed'; m.active = false; });
  const ui = await boot({ models: fresh });
  assert.match(ui.$('#screen-home').textContent, /Needs setup/);
  assert.match(ui.$('#screen-home').textContent, /not installed/);
});

test('the Finder right-click item is offered only where supported and toggles', async () => {
  let installed = false;
  const ui = await boot({ finder_action_status: () => ({ supported: true, installed, menu_title: 'Create KnowZIP' }), finder_action_set: (a) => { installed = a.enabled; return null; }, resources: { embedding_loaded: false, generation_loaded: false, power_source: 'mains', battery_percent: null, low_power_mode: false } });
  await ui.click(ui.$('#nav [data-screen="settings"]')); await tick(50);
  assert.match(ui.$('#finder-action').textContent, /Adds "Create KnowZIP"/);
  await ui.click(ui.$('#finder-toggle')); await tick(50);
  assert.deepEqual(ui.called('finder_action_set')[0][1], { enabled: true });
  assert.match(ui.$('#finder-action').textContent, /Installed/);
  assert.match(ui.$('#finder-help').textContent, /Relaunch/, 'tells people what to do if the item is not in the menu yet');
  await ui.click(ui.$('#finder-toggle')); await tick(50);
  assert.deepEqual(ui.called('finder_action_set')[1][1], { enabled: false });
  const other = await boot({ finder_action_status: () => ({ supported: false, installed: false, menu_title: 'x' }) });
  await other.click(other.$('#nav [data-screen="settings"]')); await tick(50);
  assert.equal(other.$('#finder-action').hidden, true);
});

test('the knowzip command can be installed from Settings, with a PATH hint when needed', async () => {
  let state = { supported: true, installed: false, stale: false, link: null, path_hint: null };
  const ui = await boot({ cli_tool_status: () => state, cli_tool_set: (a) => { state = a.enabled ? { supported: true, installed: true, stale: false, link: '/Users/me/.local/bin/knowzip', path_hint: 'export PATH="$HOME/.local/bin:$PATH"' } : { supported: true, installed: false, stale: false, link: null, path_hint: null }; return state; } });
  await ui.click(ui.$('#nav [data-screen="settings"]')); await tick(50);
  assert.match(ui.$('#cli-tool').textContent, /no administrator password/);
  assert.equal(ui.$('#cli-remove'), null);
  await ui.click(ui.$('#cli-install')); await tick(50);
  assert.deepEqual(ui.called('cli_tool_set')[0][1], { enabled: true });
  assert.match(ui.$('#cli-tool').textContent, /Installed at \/Users\/me\/\.local\/bin\/knowzip/);
  assert.equal(ui.$('#cli-tool pre').textContent, 'export PATH="$HOME/.local/bin:$PATH"');
  await ui.click(ui.$('#cli-remove')); await tick(50);
  assert.deepEqual(ui.called('cli_tool_set')[1][1], { enabled: false });
  assert.match(ui.$('#cli-tool').textContent, /Adds a "knowzip" command/);
  const win = await boot({ cli_tool_status: () => ({ supported: false, installed: false, stale: false, link: null, path_hint: null }) });
  await win.click(win.$('#nav [data-screen="settings"]')); await tick(50);
  assert.equal(win.$('#cli-tool').hidden, true);
});

test('acceleration choices show what this build and computer can use, and save the choice', async () => {
  const opt = (id, label, built_in, detected, selected, note) => ({ id, label, built_in, detected, selected, in_use: selected && id === 'cpu', note });
  const ui = await boot({
    acceleration: { in_process: true, generation_built: ['Metal'], generation_detected: ['Metal', 'Vulkan'], embedding: [
      opt('cpu', 'Processor', true, true, true, 'Works everywhere. The default.'), opt('coreml', 'Apple Neural Engine and GPU (Core ML)', true, true, false, 'Measured: no faster with the current model.'),
      opt('cuda', 'NVIDIA GPU (CUDA)', false, false, false, 'Needs an NVIDIA GPU.'), opt('directml', 'Windows GPU (DirectML)', false, false, false, 'Needs Windows.')] },
    resources: { embedding_loaded: false, generation_loaded: false, power_source: 'mains', battery_percent: null, low_power_mode: false },
    set_settings: (a) => a.settings,
  });
  await ui.click(ui.$('#nav [data-screen="settings"]')); await tick(80);
  const sel = ui.$('#s-embed_accel');
  assert.equal(sel.value, 'cpu');
  const opts = [...sel.options].map((o) => [o.value, o.disabled]);
  assert.deepEqual(opts, [['cpu', false], ['coreml', false], ['cuda', true], ['directml', true]], 'options this build or computer cannot use are disabled');
  assert.match(sel.options[2].textContent, /not in this build/);
  assert.match(ui.$('#accel').textContent, /Works everywhere/);
  assert.match(ui.$('#accel').textContent, /Answers can use Metal/);
  assert.match(ui.$('#accel').textContent, /also has Vulkan, which this build cannot use/);
  sel.value = 'coreml'; sel.dispatchEvent(new ui.w.Event('change'));
  assert.match(ui.$('#accel').textContent, /no faster with the current model/);
  await ui.click(ui.byText('#screen-settings button', 'Save settings'));
  assert.equal(ui.called('set_settings')[0][1].settings.embed_accel, 'coreml');
});

test('extracting asks where to, shows progress, and never offers to overwrite', async () => {
  let resolveIt;
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), pick_folder: '/Users/me/Downloads', reveal_path: null,
    extract_archive: () => new Promise((r) => { resolveIt = () => r({ folder: '/Users/me/Downloads/docs', files: 2, bytes: 510, skipped_links: ['link.txt'] }); }) });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  await ui.click(ui.$('#extract-all'));
  assert.deepEqual(ui.called('extract_archive')[0][1], { parent: '/Users/me/Downloads', only: null });
  ui.listeners['extract-progress']({ payload: [1, 2] });
  assert.match(ui.$('#extract-status').textContent, /Extracting file 1 of 2/);
  assert.equal(ui.$('#extract-status [role="progressbar"]').getAttribute('aria-valuenow'), '50');
  await ui.click(ui.byText('#extract-status button', 'Cancel'));
  assert.equal(ui.called('cancel_work').length, 1);
  resolveIt(); await tick(50);
  assert.match(ui.$('#extract-status').textContent, /Extracted 2 files/);
  assert.match(ui.$('#extract-status').textContent, /\/Users\/me\/Downloads\/docs/);
  assert.match(ui.$('#extract-status').textContent, /1 link inside the ZIP was not recreated/);
  await ui.click(ui.$('#reveal'));
  assert.deepEqual(ui.called('reveal_path')[0][1], { path: '/Users/me/Downloads/docs' });
});

test('a single file can be extracted from its preview; failures are announced', async () => {
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), pick_folder: '/out', preview: { path: 'policy.txt', size: 500, kind: 'text', text: 'hello', truncated: false, summary: null, outline: [] },
    extract_archive: () => { throw 'Extraction stopped: disk full. Nothing was kept.'; } });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  await ui.click(ui.byText('.file', 'policy.txt'));
  await ui.click(ui.$('#extract-one'));
  assert.deepEqual(ui.called('extract_archive')[0][1], { parent: '/out', only: ['policy.txt'] });
  assert.equal(ui.$('#extract-status [role="alert"]').textContent, 'Extraction stopped: disk full. Nothing was kept.');
});

const FRESH = { ...SETTINGS, onboarded: false, recent: [] };
const NO_EMBED = { ...MODELS, models: MODELS.models.map((m) => (m.kind === 'embedding' ? { ...m, status: 'not_installed' } : m.kind === 'generation' ? { ...m, status: 'not_installed', active: false } : m)) };

test('first run shows the setup, walks through the steps, and remembers it was shown', async () => {
  let saved = null;
  const ui = await boot({ get_settings: FRESH, models: NO_EMBED, set_settings: (a) => { saved = a.settings; return a.settings; },
    finder_action_status: { supported: true, installed: false, menu_title: 'Create KnowZIP' }, cli_tool_status: { supported: true, installed: false, stale: false, link: null, path_hint: null } });
  await tick(50);
  assert.equal(ui.$('#screen-setup').hidden, false, 'setup is shown on first run');
  assert.match(ui.$('#setup-progress').textContent, /Step 1 of 5/);
  assert.match(ui.$('#screen-setup').textContent, /never sent anywhere/);
  assert.equal(ui.w.document.activeElement.id, 'h-setup', 'focus moves to the step heading');
  await ui.click(ui.$('#setup-next')); await tick(30);
  assert.match(ui.$('#screen-setup').textContent, /Search by meaning/);
  assert.match(ui.$('#screen-setup').textContent, /multilingual-e5-small \(fp16\): 252 MB/, 'the recommended variant is offered');
  assert.equal(ui.called('download').length, 0, 'nothing downloads without consent');
  await ui.click(ui.$('#setup-next')); await tick(30);
  assert.match(ui.$('#setup-progress').textContent, /Step 3 of 5/);
  assert.match(ui.$('#screen-setup').textContent, /Qwen3 1\.7B/);
  await ui.click(ui.$('#setup-next')); await tick(60);
  assert.ok(ui.$('#setup-finder') && ui.$('#setup-cli'), 'easy-access options are offered where supported');
  await ui.click(ui.$('#setup-back')); await tick(30);
  assert.match(ui.$('#setup-progress').textContent, /Step 3 of 5/);
  await ui.click(ui.$('#setup-next')); await tick(30); await ui.click(ui.$('#setup-next')); await tick(30);
  assert.match(ui.$('#setup-progress').textContent, /Step 5 of 5/);
  assert.match(ui.$('#screen-setup').textContent, /Not installed \(keyword search only\)/);
  await ui.click(ui.$('#setup-home')); await tick(50);
  assert.equal(saved.onboarded, true);
  assert.equal(ui.$('#screen-home').hidden, false);
});

test('setup downloads a model only after the usual size-and-license confirmation', async () => {
  let installed = false;
  const ui = await boot({ get_settings: FRESH, models: () => (installed ? MODELS : NO_EMBED), set_settings: (a) => a.settings,
    download_plan: { items: [{ name: 'multilingual-e5-small (fp16)', bytes: 252e6, license: 'mit', source: 'huggingface.co' }], bytes_to_download: 252e6, free_bytes: 40e9 },
    download: () => { installed = true; return null; } });
  await tick(50);
  await ui.click(ui.$('#setup-next')); await tick(30);
  await ui.click(ui.$('#setup-get-embedding')); await tick(30);
  assert.ok(ui.$('#confirm').open, 'asks first');
  assert.match(ui.$('#confirm').textContent, /Download 252 MB\?/);
  assert.match(ui.$('#confirm').textContent, /license mit/);
  assert.equal(ui.called('download').length, 0);
  await ui.click(ui.byText('#confirm button', 'Download')); await tick(80);
  assert.deepEqual(ui.called('download')[0][1], { ids: ['multilingual-e5-small-fp16'], confirmedBytes: 252e6 });
  assert.match(ui.$('#screen-setup').textContent, /Installed/);
});

test('skipping setup is remembered; a launch with a file skips the wizard; it can be run again', async () => {
  let saved = null;
  const ui = await boot({ get_settings: FRESH, set_settings: (a) => { saved = a.settings; return a.settings; } });
  await tick(50);
  await ui.click(ui.$('#setup-skip')); await tick(50);
  assert.equal(saved.onboarded, true);
  assert.equal(ui.$('#screen-home').hidden, false);
  const launched = await boot({ get_settings: FRESH, take_pending_open: ['/Users/me/docs.zip'], open_archive: archive(), set_settings: (a) => a.settings });
  await tick(80);
  assert.equal(launched.$('#screen-setup').hidden, true, 'no wizard in front of a file the person just opened');
  assert.equal(launched.$('#nav [aria-current="page"]').dataset.screen, 'archive');
  const again = await boot({ resources: { embedding_loaded: false, generation_loaded: false, power_source: 'mains', battery_percent: null, low_power_mode: false } });
  await again.click(again.$('#nav [data-screen="settings"]')); await tick(60);
  await again.click(again.$('#rerun-setup')); await tick(40);
  assert.match(again.$('#setup-progress').textContent, /Step 1 of 5/);
});

test('embedding variants: the recommended one is offered, either installed one can be chosen for new indexes', async () => {
  const both = { ...MODELS, models: MODELS.models.map((m) => (m.id === 'multilingual-e5-small-fp16' ? { ...m, status: 'installed', preferred: true } : m.id === 'multilingual-e5-small-int8' ? { ...m, preferred: false } : m)) };
  const ui = await boot({ models: both, use_model: null });
  ui.$('#nav button[data-screen="models"]').click(); await tick(60);
  assert.match(rowButton(ui, '(fp16)', 'Verify') ? ui.$$('#screen-models tr').find((r) => r.textContent.includes('(fp16)')).textContent : '', /used for new indexes/);
  assert.equal(rowButton(ui, '(fp16)', 'Use'), undefined, 'the one already used has no Use button');
  await ui.click(rowButton(ui, '(int8)', 'Use for new indexes'));
  assert.deepEqual(ui.called('use_model')[0][1], { id: 'multilingual-e5-small-int8' });
});

// ------------------------------------------------------------ accessibility
const axeSource = require('axe-core').source;

/** Run axe-core inside the page; returns the violations (contrast is checked separately: jsdom has no layout). */
async function axeViolations(ui) {
  ui.w.eval(axeSource);
  const res = await ui.w.axe.run(ui.w.document, { rules: { 'color-contrast': { enabled: false } }, resultTypes: ['violations'] });
  return res.violations.map((v) => `${v.id} (${v.impact}): ${v.nodes.map((n) => n.target.join(' ')).slice(0, 3).join(' | ')}`);
}

test('accessibility audit (axe) of every screen', async () => {
  const models = { ...MODELS, models: MODELS.models.map((m) => (m.id === 'multilingual-e5-small-fp16' ? { ...m, status: 'installed', preferred: true } : m)) };
  const common = { models, open_archive: archive(), pick_zip: '/x.zip', plan_selection: PLAN(), estimate_build: EST(), pick_files: ['/a/x.txt'],
    acceleration: { in_process: true, generation_built: ['Metal'], generation_detected: ['Metal'], embedding: [{ id: 'cpu', label: 'Processor', built_in: true, detected: true, selected: true, in_use: false, note: 'Works everywhere.' }] },
    resources: { embedding_loaded: false, generation_loaded: false, power_source: 'mains', battery_percent: null, low_power_mode: false },
    finder_action_status: { supported: true, installed: false, menu_title: 'Create KnowZIP' }, cli_tool_status: { supported: true, installed: false, stale: false, link: null, path_hint: null } };
  const problems = {};
  const note = async (name, ui) => { const v = await axeViolations(ui); if (v.length) problems[name] = v; };

  const ui = await boot(common);
  await note('home', ui);
  await ui.click(ui.byText('button', 'Open a ZIP')); await tick(50);
  await note('archive', ui);
  ui.$('#nav [data-screen="ask"]').click(); await tick(40); await note('ask', ui);
  ui.$('#nav [data-screen="models"]').click(); await tick(60); await note('models', ui);
  ui.$('#nav [data-screen="settings"]').click(); await tick(80); await note('settings', ui);
  ui.$('#nav [data-screen="home"]').click(); await tick(30);
  await ui.click(ui.byText('button', 'Create a KnowZIP')); await tick(60);
  await ui.click(ui.$('#add-files')); await tick(60); await note('create', ui);
  const fresh = await boot({ ...common, get_settings: FRESH, models: NO_EMBED }); await tick(60);
  await note('setup (step 1)', fresh);
  await fresh.click(fresh.$('#setup-next')); await tick(40); await note('setup (step 2)', fresh);
  const dlg = await boot(common);
  ui.w.document.querySelector('#confirm');
  await dlg.click(dlg.byText('button', 'Open a ZIP')); await tick(40);
  assert.deepEqual(problems, {}, 'axe found accessibility problems');
});

test('after navigating, focus moves to the new screen heading so it is announced', async () => {
  const ui = await boot({ resources: { embedding_loaded: false, generation_loaded: false, power_source: 'mains', battery_percent: null, low_power_mode: false } });
  for (const screen of ['models', 'settings', 'archive', 'home']) {
    ui.$(`#nav [data-screen="${screen}"]`).click(); await tick(120);
    const a = ui.w.document.activeElement;
    assert.equal(a.tagName, 'H1', `${screen}: focus is on the heading`);
    assert.ok(ui.$('#screen-' + screen).contains(a));
  }
  assert.ok(ui.$('.skip'), 'skip link present');
  assert.ok(ui.$('nav[aria-label="Main"]') && ui.$('main#main'), 'landmarks');
  assert.equal(ui.$('#nav kbd').getAttribute('aria-hidden'), 'true', 'shortcut hints are not read as part of button names');
});

test('a confirmation dialog is labelled, and errors are announced as alerts', async () => {
  const ui = await boot({ remove_model: 1 });
  ui.$('#nav button[data-screen="models"]').click(); await tick(60);
  await ui.click(rowButton(ui, 'Qwen3 4B', 'Remove'));
  const dlg = ui.$('#confirm');
  assert.ok(dlg.open);
  assert.equal(dlg.getAttribute('aria-labelledby'), 'confirm-title');
  assert.ok(ui.$('#confirm-title').textContent.length > 0);
  assert.ok(ui.$('#confirm button[autofocus]'), 'a default button is focused when it opens');
  const v = await axeViolations(ui);
  assert.equal(v.join('; '), '', 'dialog has no accessibility problems');
  const bad = await boot({ pick_zip: '/x.zip', open_archive: new Error('cannot open this ZIP: broken') });
  await bad.click(bad.byText('button', 'Open a ZIP')); await tick(40);
  assert.equal(bad.$('#toast [role="alert"]').textContent, 'cannot open this ZIP: broken');
});

// ------------------------------------------------------------------ contrast
function luminance([r, g, b]) {
  const f = (c) => { c /= 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
}
const ratio = (a, b) => { const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const hex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
function tokens(css, scope) {
  const block = scope === 'dark' ? css.match(/prefers-color-scheme: dark\)\s*\{\s*:root\s*\{([^}]*)\}/)[1] : css.match(/:root\s*\{([^}]*)\}/)[1];
  return Object.fromEntries([...block.matchAll(/--([\w-]+):\s*(#[0-9a-fA-F]{6})/g)].map((m) => [m[1], hex(m[2])]));
}

test('text colours meet WCAG AA contrast (4.5:1) in the light and dark themes', () => {
  const css = fs.readFileSync(path.join(UI, 'style.css'), 'utf8');
  const light = tokens(css, 'light');
  const t = { light, dark: { ...light, ...tokens(css, 'dark') } };
  const pairs = [['ink', 'bg'], ['ink', 'panel'], ['muted', 'bg'], ['muted', 'panel'], ['muted', 'info-soft'], ['accent', 'panel'], ['accent', 'bg'], ['accent', 'accent-soft'], ['accent-ink', 'accent'],
    ['good', 'good-soft'], ['warn', 'warn-soft'], ['bad', 'bad-soft'], ['ink', 'warn-soft'], ['ink', 'bad-soft'], ['ink', 'good-soft'], ['ink', 'info-soft'], ['bad', 'panel'], ['accent', 'info-soft']];
  const failures = [];
  for (const theme of ['light', 'dark']) for (const [fg, bg] of pairs) {
    const r = ratio(t[theme][fg], t[theme][bg]);
    if (r < 4.5) failures.push(`${theme}: ${fg} on ${bg} = ${r.toFixed(2)}`);
  }
  assert.deepEqual(failures, [], 'low-contrast colour pairs');
});

test('a place and name are suggested next to the originals, so one click is enough, and can be changed', async () => {
  const ui = await boot({ take_pending_open: ['/Users/me/Docs'], plan_selection: PLAN(), estimate_build: EST(), suggest_target: '/Users/me/Docs.zip', pick_save: '/Users/me/Desktop/mine.zip', create_archive: () => archive('ready') });
  await tick(80);
  assert.equal(ui.$('#screen-create').hidden, false);
  assert.equal(ui.$('#target-path').textContent, '/Users/me/Docs.zip');
  assert.match(ui.$('#screen-create').textContent, /Suggested: next to your originals/);
  assert.equal(ui.$('#go').disabled, false, 'no extra step needed');
  assert.deepEqual(ui.called('suggest_target')[0][1], { sources: ['/Users/me/Docs'], existingZip: false });
  await ui.click(ui.$('#pick-target')); await tick(40);
  assert.equal(ui.$('#target-path').textContent, '/Users/me/Desktop/mine.zip');
  assert.doesNotMatch(ui.$('#screen-create').textContent, /Suggested: next to/, 'a chosen name is not described as a suggestion');
  await ui.click(ui.$('#go'));
  assert.deepEqual(ui.called('create_archive')[0][1], { sources: ['/Users/me/Docs'], target: '/Users/me/Desktop/mine.zip', embed: true });
});

// ------------------------------------------------------- Ask: choosing the ZIP
const zipDto = (path, status = 'ready') => ({ ...archive(status), path, name: path.split('/').pop() });
const askHandlers = (extra = {}) => ({
  get_settings: { ...SETTINGS, recent: ['/z/A.zip', '/z/B.zip', '/other/B.zip'] },
  open_archive: (a) => zipDto(a.path), pick_zip: '/z/C.zip',
  ask: (a) => answer({ question: a.question, text: `Answer to: ${a.question} [S1]` }), ...extra,
});
const gotoAsk = async (ui, path = '/z/A.zip') => { await ui.click(ui.byText('#screen-home button', path.split('/').pop())); ui.$('#nav [data-screen="ask"]').click(); await tick(60); };
const askQuestion = async (ui, q) => { const t = ui.$('#question'); t.value = q; await ui.click(ui.$('#send')); await tick(80); };

test('the Ask screen says which ZIP it is about and lets you pick another, with same-named ZIPs told apart', async () => {
  const ui = await boot(askHandlers());
  await ui.click(ui.byText('#screen-home button', 'A.zip')); ui.$('#nav [data-screen="ask"]').click(); await tick(60);
  const sel = ui.$('#ask-zip');
  assert.equal(sel.value, '/z/A.zip');
  assert.equal(sel.getAttribute('aria-label'), 'ZIP to ask about');
  assert.match(ui.$('#screen-ask').textContent, /Searchable/);
  const labels = [...sel.options].map((o) => o.textContent);
  assert.deepEqual(labels, ['A.zip', 'B.zip (z)', 'B.zip (other)', 'Open another ZIP…'], 'same file names show their folder');
  assert.match(ui.$('#screen-ask').textContent, /Each ZIP keeps its own conversation/);
  assert.match(ui.$('#question').getAttribute('aria-label'), /about A\.zip/);
});

test('switching ZIPs keeps each one\'s conversation, and says what changed', async () => {
  const ui = await boot(askHandlers());
  await gotoAsk(ui, '/z/A.zip');
  await askQuestion(ui, 'first question for A');
  assert.match(ui.$('#thread').textContent, /first question for A/);
  const sel = ui.$('#ask-zip'); sel.value = '/z/B.zip'; sel.dispatchEvent(new ui.w.Event('change')); await tick(120);
  assert.deepEqual(ui.called('open_archive').map((c) => c[1].path), ['/z/A.zip', '/z/B.zip']);
  assert.equal(ui.$('#ask-zip').value, '/z/B.zip');
  assert.doesNotMatch(ui.$('#thread').textContent, /first question for A/, 'B starts with a clean conversation');
  assert.match(ui.$('#toast').textContent, /Now asking about B\.zip/);
  assert.equal(ui.w.document.activeElement.id, 'ask-zip', 'focus stays on the picker');
  await askQuestion(ui, 'question for B');
  assert.match(ui.$('#ask-zip').options[1].textContent, /\(1 question\)/, 'the picker shows which ZIPs have a conversation');
  const back = ui.$('#ask-zip'); back.value = '/z/A.zip'; back.dispatchEvent(new ui.w.Event('change')); await tick(120);
  assert.match(ui.$('#thread').textContent, /first question for A/, 'A\'s conversation is back');
  assert.doesNotMatch(ui.$('#thread').textContent, /question for B/);
  assert.equal(ui.called('ask').length, 2);
});

test('Open another ZIP from the picker, and a failure to open leaves things as they were', async () => {
  let failC = false;
  const ui = await boot(askHandlers({ open_archive: (a) => { if (a.path === '/z/C.zip' && failC) throw 'cannot open this ZIP: damaged'; return zipDto(a.path); } }));
  await gotoAsk(ui, '/z/A.zip');
  let sel = ui.$('#ask-zip'); sel.value = '__open__'; sel.dispatchEvent(new ui.w.Event('change')); await tick(120);
  assert.equal(ui.called('pick_zip').length, 1);
  assert.equal(ui.$('#ask-zip').value, '/z/C.zip', 'the newly opened ZIP is now the selected one');
  failC = true;
  sel = ui.$('#ask-zip'); sel.value = '/z/A.zip'; sel.dispatchEvent(new ui.w.Event('change')); await tick(100);
  failC = true;
  const bad = await boot(askHandlers({ open_archive: (a) => { if (a.path === '/z/B.zip') throw 'cannot open this ZIP: damaged'; return zipDto(a.path); } }));
  await gotoAsk(bad, '/z/A.zip');
  const s2 = bad.$('#ask-zip'); s2.value = '/z/B.zip'; s2.dispatchEvent(new bad.w.Event('change')); await tick(120);
  assert.equal(bad.$('#ask-zip').value, '/z/A.zip', 'still on the ZIP that works');
  assert.match(bad.$('#toast [role="alert"]').textContent, /damaged/);
  await askQuestion(bad, 'still works');
  assert.match(bad.$('#thread').textContent, /still works/);
});

test('the picker is locked while a question is being answered, and a conversation can be cleared', async () => {
  let release;
  const ui = await boot(askHandlers({ ask: () => new Promise((r) => { release = () => r(answer()); }) }));
  await gotoAsk(ui, '/z/A.zip');
  assert.equal(ui.$('#clear-thread'), null, 'nothing to clear yet');
  ui.$('#question').value = 'slow one'; await ui.click(ui.$('#send')); await tick(30);
  assert.equal(ui.$('#ask-zip').disabled, true, 'cannot switch mid-answer');
  release(); await tick(80);
  assert.equal(ui.$('#ask-zip').disabled, false);
  await ui.click(ui.$('#clear-thread'));
  assert.doesNotMatch(ui.$('#thread').textContent, /slow one/);
  assert.match(ui.$('#thread').textContent, /Ask a question in plain language/);
  assert.equal(ui.$('#clear-thread'), null);
});

test('with no ZIP open, Ask still offers the recent ones; an unindexed ZIP explains itself', async () => {
  const ui = await boot(askHandlers({ open_archive: (a) => zipDto(a.path, a.path === '/z/B.zip' ? 'none' : 'ready') }));
  ui.$('#nav [data-screen="ask"]').click(); await tick(60);
  assert.match(ui.$('#screen-ask').textContent, /Choose a ZIP above/);
  const sel = ui.$('#ask-zip'); assert.equal(sel.value, '');
  sel.value = '/z/B.zip'; sel.dispatchEvent(new ui.w.Event('change')); await tick(120);
  assert.match(ui.$('#screen-ask').textContent, /needs a search index/);
  assert.match(ui.$('#screen-ask').textContent, /Not indexed/);
  assert.equal(ui.$('#ask-zip').value, '/z/B.zip', 'the picker stays so another ZIP can be chosen');
});


test('settings: the largest-file limit offers only what this computer can handle, and saves it', async () => {
  let saved = null;
  const ui = await boot({
    file_limit_info: { automatic_mb: 256, safe_max_mb: 830, total_ram_text: '8.6 GB', choices_mb: [100, 256, 512, 830] },
    set_settings: (a) => { saved = a.settings; return a.settings; },
  });
  await ui.click(ui.$('#nav [data-screen="settings"]'));
  await tick(50);
  const sel = ui.$('#s-max_file_mb');
  assert.ok(sel, 'the control is shown');
  assert.deepEqual([...sel.options].map((o) => o.textContent), ['Automatic (256 MB on this computer)', '100 MB', '256 MB', '512 MB', '830 MB']);
  assert.match(ui.$('#screen-settings').textContent, /8\.6 GB.*830 MB/);
  sel.value = '512';
  await ui.click(ui.byText('#screen-settings button', 'Save settings'));
  assert.equal(saved.max_file_mb, 512);
  ui.$('#s-max_file_mb').value = '';
  await ui.click(ui.byText('#screen-settings button', 'Save settings'));
  assert.equal(saved.max_file_mb, null);
});


test('settings: a saved limit that is not in the list is kept when something else is saved', async () => {
  let saved = null;
  const ui = await boot({
    get_settings: { ...SETTINGS, max_file_mb: 3000 },
    file_limit_info: { automatic_mb: 256, safe_max_mb: 830, total_ram_text: '8.6 GB', choices_mb: [100, 256] },
    set_settings: (a) => { saved = a.settings; return a.settings; },
  });
  await ui.click(ui.$('#nav [data-screen="settings"]'));
  await tick(50);
  const sel = ui.$('#s-max_file_mb');
  assert.equal(sel.value, '3000');
  assert.match(sel.selectedOptions[0].textContent, /3 GB \(more than this computer can handle; 830 MB is used\)/);
  ui.$('#s-unload_after_minutes').value = '9';
  await ui.click(ui.byText('#screen-settings button', 'Save settings'));
  assert.equal(saved.max_file_mb, 3000);
  assert.equal(saved.unload_after_minutes, 9);
});


test('asking: the draft is labelled, and the model\'s no-answer marker is never shown as text', async () => {
  let release;
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), ask: () => new Promise((r) => { release = () => r(answer({ abstained: true, text: '', evidence: { ...answer().evidence, level: 'insufficient', label: 'Insufficient evidence' } })); }) });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  ui.w.document.querySelector('#nav button[data-screen="ask"]').click(); await tick();
  ui.$('#question').value = 'Who is nobody?';
  await ui.click(ui.$('#send'));
  const tok = (t) => ui.listeners['ask-token']({ payload: t });
  tok('Sta');
  assert.match(ui.$('.a .status').textContent, /Draft, still being checked/);
  assert.equal(ui.$('.streaming').hidden, false, 'ordinary text is shown');
  // the marker arrives in pieces: it must never flash
  ui.$('.streaming').textContent = ''; ui.$('.streaming').hidden = false;
  for (const piece of ['INSUFF', 'ICIENT_', 'EVIDENCE']) { tok(piece); assert.equal(ui.$('.streaming').hidden, true, piece); }
  // ...and a marker after some other text is hidden too
  ui.$('.streaming').textContent = 'Hmm. '; tok('insufficient_evidence');
  assert.equal(ui.$('.streaming').hidden, true);
  release(); await tick(50);
  const card = ui.$('.a');
  assert.match(card.textContent, /Insufficient evidence/);
  assert.match(card.textContent, /do not contain enough information/);
  assert.ok(!card.textContent.includes('INSUFFICIENT_EVIDENCE'));
});

test('asking: text that is not backed by the files is labelled "Not verified"', async () => {
  const ui = await boot({ pick_zip: '/x.zip', open_archive: archive(), ask: () => answer({ text: 'The dog is called Snowball.', evidence: { ...answer().evidence, level: 'insufficient', label: 'Insufficient evidence' } }) });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  ui.w.document.querySelector('#nav button[data-screen="ask"]').click(); await tick();
  ui.$('#question').value = 'What is the dog called?';
  await ui.click(ui.$('#send')); await tick(50);
  const card = ui.$('.a');
  assert.match(card.textContent, /Not verified: none of this is backed by your files/);
  assert.match(card.textContent, /Snowball/);
});

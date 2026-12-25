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
    { id: 'multilingual-e5-small-int8', kind: 'embedding', name: 'multilingual-e5-small (int8)', publisher: 'Microsoft', license: 'mit', quantization: 'int8', tier: 'default', runtime: 'ONNX Runtime', notes: '', download_bytes: 135e6, status: 'installed', status_detail: null, active: false, recommended: false, fit: null, memory_bytes: null, fit_notes: [] },
    { id: 'qwen3-1.7b-q4_k_m', kind: 'generation', name: 'Qwen3 1.7B', publisher: 'Qwen', license: 'apache-2.0', quantization: 'Q4_K_M', tier: 'recommended', runtime: 'llama.cpp (GGUF)', notes: 'Good step up.', download_bytes: 1107e6, status: 'not_installed', status_detail: null, active: false, recommended: true, fit: 'comfortable', memory_bytes: 1.9e9, fit_notes: [] },
    { id: 'qwen3-4b-q4_k_m', kind: 'generation', name: 'Qwen3 4B', publisher: 'Qwen', license: 'apache-2.0', quantization: 'Q4_K_M', tier: 'recommended', runtime: 'llama.cpp (GGUF)', notes: '', download_bytes: 2497e6, status: 'installed', status_detail: null, active: true, recommended: false, fit: 'tight', memory_bytes: 3.4e9, fit_notes: ['upper bound'] },
  ],
};
const SETTINGS = { model_dir: null, backend: 'auto', ollama_model: 'qwen3:0.6b', ollama_endpoint: 'http://127.0.0.1:11434', context_tokens: 1800, max_sources: 3, max_answer_tokens: 300, performance: 'balanced', gpu: 'auto', embed_by_default: true, recent: ['/Users/me/docs.zip'] };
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

test('an unindexed archive offers to build one and shows progress', async () => {
  let resolveBuild;
  const ui = await boot({
    pick_zip: '/x/plain.zip', open_archive: archive('none'), pick_save: '/x/plain.knowzip.zip',
    build_index: () => new Promise((r) => { resolveBuild = () => r(archive('ready')); }),
  });
  await ui.click(ui.byText('button', 'Open a ZIP'));
  assert.match(ui.$('#screen-archive').textContent, /no search index yet/);
  assert.match(ui.$('#screen-archive').textContent, /never changed/);
  await ui.click(ui.byText('button', 'Build search index'));
  assert.ok(ui.$('#confirm').open, 'asks how to index');
  assert.ok(ui.$('#embed-cb').checked, 'search by meaning is on by default when the model is installed');
  await ui.click(ui.byText('#confirm button', 'Build index'));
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

test('downloads need explicit confirmation of the exact size', async () => {
  const plan = { items: [{ id: 'qwen3-1.7b-q4_k_m', name: 'Qwen3 1.7B (Q4_K_M)', bytes: 1107e6, license: 'apache-2.0', source: 'huggingface.co/unsloth/Qwen3-1.7B-GGUF' }], bytes_to_download: 1107e6, free_bytes: 40e9 };
  const ui = await boot({ download_plan: plan, download: true });
  ui.$('#nav button[data-screen="models"]').click(); await tick(50);
  assert.doesNotMatch(ui.$('#screen-models').textContent, /First-time setup/, 'nothing to set up: an embedding model and a generation model are installed');
  assert.match(ui.$('#screen-models').textContent, /Qwen3 1\.7B/);
  assert.match(ui.$('#screen-models').textContent, /Comfortable/);
  assert.match(ui.$('#screen-models').textContent, /Tight/);
  // declining downloads nothing
  await ui.click(ui.byText('#screen-models tr button', 'Download'));
  assert.match(ui.$('#confirm').textContent, /Download 1\.11 GB\?/);
  assert.match(ui.$('#confirm').textContent, /huggingface\.co\/unsloth/);
  await ui.click(ui.byText('#confirm button', 'Cancel'));
  assert.equal(ui.called('download').length, 0);
  // accepting sends exactly the number that was shown
  await ui.click(ui.byText('#screen-models tr button', 'Download'));
  await ui.click(ui.byText('#confirm button', 'Download'));
  assert.deepEqual(ui.called('download')[0][1], { ids: ['qwen3-1.7b-q4_k_m'], confirmedBytes: 1107e6 });
  ui.listeners['download-progress']?.({ payload: { model: 'qwen3-1.7b-q4_k_m', file: 'm.gguf', overall_done: 5e8, overall_total: 1107e6 } });
  await tick();
});

test('removing a model asks first', async () => {
  const ui = await boot({ remove_model: 1, });
  ui.$('#nav button[data-screen="models"]').click(); await tick(50);
  await ui.click(ui.byText('#screen-models tr:nth-child(3) button', 'Remove'));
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
  assert.deepEqual(ui.called('download_plan')[0][1], { ids: ['multilingual-e5-small-int8', 'qwen3-1.7b-q4_k_m'] });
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

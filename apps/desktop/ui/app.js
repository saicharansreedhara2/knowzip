'use strict';
/* KnowZIP UI. Archive contents, file names and model output are untrusted:
   they are only ever inserted with textContent / createTextNode (see h()),
   never as HTML. */

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// ------------------------------------------------------------------ helpers
const $ = (sel, root = document) => root.querySelector(sel);

function h(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (v === true) e.setAttribute(k, '');
    else e.setAttribute(k, v);
  }
  for (const kid of kids.flat(Infinity)) if (kid != null && kid !== false) e.append(kid);
  return e;
}
const clear = (el) => { el.replaceChildren(); return el; };

function fmtBytes(n) {
  if (n == null) return '';
  if (n >= 1e9) return (n / 1e9).toFixed(2) + ' GB';
  if (n >= 1e6) return Math.round(n / 1e6) + ' MB';
  if (n >= 1e3) return Math.round(n / 1e3) + ' KB';
  return n + ' bytes';
}
function fmtTime(sec) {
  if (!isFinite(sec) || sec < 0) return '';
  if (sec < 90) return Math.max(1, Math.round(sec)) + ' s';
  return Math.round(sec / 60) + ' min';
}
const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

function toast(msg, isError = false) {
  const t = h('div', { class: isError ? 'error' : '', role: isError ? 'alert' : null }, msg);
  $('#toast').append(t);
  setTimeout(() => t.remove(), isError ? 9000 : 3500);
}
async function call(cmd, args) {
  try { return await invoke(cmd, args); }
  catch (e) { toast(String(e), true); throw e; }
}

/** Render "text with [matched] terms" with <mark>, safely. */
function highlighted(snippet) {
  const out = []; const re = /\[([^\]]+)\]/g; let last = 0, m;
  while ((m = re.exec(snippet))) {
    if (m.index > last) out.push(snippet.slice(last, m.index));
    out.push(h('mark', {}, m[1])); last = re.lastIndex;
  }
  if (last < snippet.length) out.push(snippet.slice(last));
  return out;
}

// ----------------------------------------------------------------- dialogs
function confirmDialog({ title, body, ok = 'OK', cancel = 'Cancel', danger = false }) {
  return new Promise((resolve) => {
    const dlg = $('#confirm');
    clear(dlg).append(
      h('h2', { id: 'confirm-title' }, title), h('div', { class: 'small', style: null }, body),
      h('menu', {},
        h('button', { class: 'btn', onclick: () => dlg.close('cancel') }, cancel),
        h('button', { class: 'btn primary' + (danger ? ' danger' : ''), onclick: () => dlg.close('ok'), autofocus: true }, ok)));
    dlg.onclose = () => resolve(dlg.returnValue === 'ok');
    dlg.showModal();
  });
}

// -------------------------------------------------------------------- state
const S = {
  screen: 'home', archive: null, selected: null, thread: [], asking: false,
  models: null, settings: null, working: false, preview: null, build: null,
  // Each ZIP keeps its own conversation while the app is open (in memory only; nothing is saved to disk).
  threads: {}, switching: false,
};
/** Make `dto` the current ZIP and bring back its own conversation. */
function useArchive(dto, { fresh = false } = {}) {
  S.archive = dto;
  if (fresh || !S.threads[dto.path]) S.threads[dto.path] = [];
  S.thread = S.threads[dto.path];
  S.selected = null; S.preview = null;
}

/** After a screen change, put keyboard and screen-reader focus on the new screen's heading so it is announced. */
function focusHeading(name) {
  const root = $('#screen-' + name);
  const go = () => { const hd = root && root.querySelector('h1'); if (hd) { hd.setAttribute('tabindex', '-1'); hd.focus({ preventScroll: true }); } };
  go();
  // screens that fill in after loading data get their heading a moment later
  if (root && !root.querySelector('h1')) setTimeout(go, 60);
}

// --------------------------------------------------------------- navigation
function show(name) {
  S.screen = name;
  for (const b of document.querySelectorAll('#nav button')) {
    if (b.dataset.screen === name) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current');
  }
  for (const s of document.querySelectorAll('.screen')) s.hidden = s.id !== 'screen-' + name;
  ({ home: renderHome, archive: renderArchive, ask: renderAsk, models: renderModels, settings: renderSettings, create: renderBuild, setup: renderSetup })[name]();
  $('#main').scrollTop = 0;
  focusHeading(name);
}
document.querySelectorAll('#nav button').forEach((b) => b.addEventListener('click', () => show(b.dataset.screen)));

document.addEventListener('keydown', (e) => {
  const mod = e.metaKey || e.ctrlKey;
  if (mod && e.key.toLowerCase() === 'o') { e.preventDefault(); openZip(); }
  else if (mod && '12345'.includes(e.key) && e.key) { e.preventDefault(); show(['home', 'archive', 'ask', 'models', 'settings'][+e.key - 1]); }
  else if (mod && e.key.toLowerCase() === 'k') { e.preventDefault(); const t = $('#question') || $('#content-search'); if (t) t.focus(); }
  else if (e.key === 'Escape' && S.asking) cancelAsk();
});

// --------------------------------------------------------------------- home
async function renderHome() {
  const root = clear($('#screen-home'));
  root.append(h('h1', { id: 'h-home' }, 'KnowZIP'), h('p', { class: 'sub' }, 'Ask questions about the files in a ZIP. Answers come from your own documents, with sources you can check. Nothing leaves this computer.'));
  root.append(h('div', { class: 'row' },
    h('button', { class: 'btn primary', onclick: openZip }, 'Open a ZIP…'),
    h('button', { class: 'btn', onclick: () => startCreate([]) }, 'Create a KnowZIP from files or folders…')));
  root.append(h('p', { class: 'small muted' }, 'Tip: drop a ZIP, files or folders onto this window.'));

  const status = h('div', { class: 'card' }, h('h2', {}, 'Models'), h('p', { class: 'muted' }, 'Checking…'));
  root.append(status);
  S.settings = S.settings || await call('get_settings');
  const recent = S.settings.recent || [];
  root.append(h('h2', {}, 'Recent'));
  if (!recent.length) root.append(h('p', { class: 'muted' }, 'Archives you open will show up here.'));
  else root.append(h('ul', { class: 'list card' }, recent.map((p) => h('li', {}, h('button', { class: 'file', onclick: () => loadArchive(p) },
    h('span', { class: 'name' }, p.split(/[\\/]/).pop()), h('span', { class: 'size small' }, p))))));

  try {
    const m = S.models = await call('models');
    const embOk = embeddingState(m).ok;
    const gens = m.models.filter((x) => x.kind === 'generation');
    const active = gens.find((x) => x.active);
    clear(status).append(h('h2', {}, 'Models'),
      h('p', {}, h('span', { class: 'badge ' + (embOk ? 'good' : 'warn') }, embOk ? 'Ready' : 'Needs setup'), ' Search by meaning: ', embOk ? 'installed' : 'not installed'),
      h('p', {}, h('span', { class: 'badge ' + (active ? 'good' : 'accent') }, active ? 'Ready' : 'Optional'), ' Answers: ', active ? active.name + ' (' + active.quantization + ')' : 'using a local Ollama server if one is running, otherwise you will see matching passages only'),
      h('button', { class: 'btn', onclick: () => show('models') }, 'Manage models'));
  } catch { clear(status).append(h('p', { class: 'muted' }, 'Model status is unavailable.')); }
}

async function openZip() {
  const p = await call('pick_zip');
  if (p) loadArchive(p);
}

async function loadArchive(path, { stay = false } = {}) {
  try {
    useArchive(await invoke('open_archive', { path }));
    show(stay ? S.screen : 'archive');
    return true;
  } catch (e) {
    const msg = String(e);
    if (msg.startsWith('[needs-recovery]')) { recoverFlow(path, msg.replace('[needs-recovery] ', '')); return false; }
    toast(msg, true);
  }
}

/** A leftover journal means an in-place update was interrupted: offer to put the file right. */
async function recoverFlow(path, why) {
  const ok = await confirmDialog({ title: 'This ZIP needs recovery', body: why + ' Recovering restores the file to a correct state: it keeps a finished update, or puts the original back exactly.', ok: 'Recover', cancel: 'Not now' });
  if (!ok) return;
  try {
    toast(await invoke('recover_archive', { path }));
    loadArchive(path);
  } catch (e) { toast(String(e), true); }
}

// -------------------------------------------------------------- build / index
let buildStart = 0, embedStart = 0;
function progressView() {
  const wrap = h('div', { class: 'card', role: 'group', 'aria-label': 'Progress' });
  const text = h('div', {}, 'Starting…'); const bar = h('div', { class: 'progress', role: 'progressbar', 'aria-label': 'Build progress', 'aria-valuemin': '0', 'aria-valuemax': '100', 'aria-valuenow': '0' }, h('div', {}));
  const eta = h('div', { class: 'small muted' }); const cancel = h('button', { class: 'btn', onclick: () => invoke('cancel_work') }, 'Cancel');
  wrap.append(text, bar, eta, cancel);
  return { wrap, update(p) {
    const labels = { discovery: 'Finding files…', indexing: `Reading file ${p.done + 1} of ${p.total}: ${p.current || ''}`, embedding: `Preparing search by meaning: ${p.done} of ${p.total} passages`, packaging: 'Packaging the new ZIP…', verifying: 'Checking the result…' };
    text.textContent = labels[p.stage] || p.stage;
    const frac = p.stage === 'indexing' || p.stage === 'embedding' ? (p.total ? p.done / p.total : 0) : (p.stage === 'verifying' ? 1 : 0.02);
    bar.firstChild.style.width = Math.round(frac * 100) + '%'; bar.setAttribute('aria-valuenow', String(Math.round(frac * 100)));
    if (p.stage === 'embedding') {
      if (!embedStart) embedStart = Date.now();
      const el = (Date.now() - embedStart) / 1000;
      eta.textContent = p.done > 20 ? `About ${fmtTime(el / p.done * (p.total - p.done))} left` : '';
    } else eta.textContent = '';
  } };
}

async function runBuild(job) {
  if (S.working) return;
  S.working = true; embedStart = 0;
  const root = clear($('#screen-archive'));
  root.append(h('h1', { id: 'h-archive' }, 'Building the search index'), h('p', { class: 'sub' }, 'Your original files are not changed.'));
  const pv = progressView(); root.append(pv.wrap);
  const un = await listen('index-progress', (e) => pv.update(e.payload));
  try {
    useArchive(await job(), { fresh: true }); // a new or rebuilt index: older answers no longer apply
    toast('Done. You can now search and ask questions.');
  } catch { /* shown */ }
  finally { un(); S.working = false; renderArchive(); }
}

// -------------------------------------------------------------- build panel
const baseName = (p) => p.split(/[\\/]/).filter(Boolean).pop() || p;
const dirOf = (p) => p.replace(/[\\/][^\\/]*$/, '');

/** Start the "create from files and folders" flow, optionally with items already chosen. */
async function startCreate(paths) {
  S.settings = S.settings || await call('get_settings');
  S.models = S.models || await call('models').catch(() => null);
  S.build = { kind: 'create', sources: [...new Set(paths)], embed: S.settings.embed_by_default, inPlace: false, target: null, plan: null, planError: null, est: null, estError: null, token: 0 };
  show('create');
  refreshBuild();
}

/** Start the "add a search index to this ZIP" flow. */
async function startIndex() {
  S.settings = S.settings || await call('get_settings');
  S.models = S.models || await call('models').catch(() => null);
  S.build = { kind: 'index', zip: S.archive.path, name: S.archive.name, sources: [S.archive.path], embed: S.settings.embed_by_default, inPlace: false, target: null, plan: null, planError: null, est: null, estError: null, token: 0 };
  show('create');
  refreshBuild();
}

const isInstalled = (x) => ['installed', 'present', 'imported'].includes(x.status);
/** Search by meaning can use any installed embedding variant; `offer` is the one to suggest installing. */
function embeddingState(m) {
  const all = m ? m.models.filter((x) => x.kind === 'embedding') : [];
  return { all, ok: all.some(isInstalled), offer: all.find((x) => x.preferred) || all[0] || null, used: all.find((x) => x.preferred && isInstalled(x)) || all.find(isInstalled) || null };
}
const embeddingReady = () => embeddingState(S.models).ok;

function addSources(paths) {
  const b = S.build; if (!b || b.kind !== 'create') return;
  const before = b.sources.length;
  for (const p of paths) if (!b.sources.includes(p)) b.sources.push(p);
  if (b.sources.length === before) return;
  refreshBuild(); renderBuild();
}

/** Recompute the layout preview and the estimate; stale answers are ignored. */
async function refreshBuild() {
  const b = S.build; if (!b) return;
  const token = ++b.token;
  b.plan = b.est = null; b.planError = b.estError = null;
  if (b.targetSuggested) b.target = null; // a suggestion follows what is chosen; a name the person picked stays
  if (!b.sources.length) { drawBuildDetails(); return; }
  const target = b.inPlace ? null : b.target;
  const jobs = [];
  if (b.kind === 'create') {
    jobs.push(invoke('plan_selection', { sources: b.sources, target }).then((r) => { if (token === b.token) b.plan = r; }, (e) => { if (token === b.token) b.planError = String(e); }));
  }
  jobs.push(invoke('estimate_build', { sources: b.sources, embed: b.embed && embeddingReady(), inPlace: b.inPlace, target }).then((r) => { if (token === b.token) b.est = r; }, (e) => { if (token === b.token) b.estError = String(e); }));
  await Promise.all(jobs);
  // One click should be enough: suggest a place and name next to the originals (changeable).
  if (token === b.token && !b.target && !b.inPlace) {
    try { const t = await invoke('suggest_target', { sources: b.sources, existingZip: b.kind === 'index' }); if (t && token === b.token && !b.target) { b.target = t; b.targetSuggested = true; } } catch { /* the person can still choose */ }
  }
  if (token === b.token && S.screen === 'create') drawBuildDetails();
}

function renderBuild() {
  const root = clear($('#screen-create'));
  const b = S.build;
  if (!b) { root.append(h('h1', { id: 'h-create' }, 'Create a KnowZIP'), h('div', { class: 'empty' }, h('button', { class: 'btn primary', onclick: () => startCreate([]) }, 'Choose files or folders…'))); return; }
  if (S.working) return;
  const isCreate = b.kind === 'create';
  root.append(h('h1', { id: 'h-create' }, isCreate ? 'Create a KnowZIP' : 'Build a search index'),
    h('p', { class: 'sub' }, isCreate ? 'Choose files and folders. Your originals are not changed; a new ZIP is written.' : `For ${b.name}. Your original ZIP is changed only if you choose to update it in place.`));

  if (isCreate) {
    const list = h('ul', { class: 'list', id: 'sources', 'aria-label': 'Chosen files and folders' });
    const drawSources = () => {
      clear(list).append(...b.sources.map((p) => h('li', { class: 'row spread' }, h('span', {}, h('strong', { class: 'name' }, baseName(p)), ' ', h('span', { class: 'small muted mono' }, dirOf(p))),
        h('button', { class: 'btn', 'aria-label': 'Remove ' + baseName(p), onclick: () => { b.sources = b.sources.filter((x) => x !== p); b.token++; refreshBuild(); renderBuild(); } }, 'Remove'))));
      if (!b.sources.length) list.append(h('li', { class: 'empty' }, 'Nothing chosen yet. Add files or folders, or drop them onto this window.'));
    };
    drawSources();
    root.append(h('div', { class: 'card' }, h('div', { class: 'row' },
      h('button', { class: 'btn primary', id: 'add-files', onclick: async () => { addSources(await call('pick_files')); } }, 'Add files…'),
      h('button', { class: 'btn', id: 'add-folders', onclick: async () => { addSources(await call('pick_folders')); } }, 'Add folders…'),
      b.sources.length ? h('button', { class: 'btn', onclick: () => { b.sources = []; b.token++; refreshBuild(); renderBuild(); } }, 'Clear') : null), list));
  } else {
    const canInPlace = S.archive && S.archive.knowledge.status === 'none';
    const mode = (inPlace, id, title, text, disabled) => h('div', { class: 'field' }, h('label', { for: id, style: null }, h('input', { type: 'radio', name: 'mode', id, checked: b.inPlace === inPlace, disabled, onchange: () => { b.inPlace = inPlace; refreshBuild(); renderBuild(); } }), ' ', title), h('div', { class: 'hint' }, text));
    root.append(h('div', { class: 'card', role: 'radiogroup', 'aria-label': 'Where the index is saved' },
      mode(false, 'mode-new', 'Save as a new ZIP (recommended)', 'Your original ZIP stays exactly as it is. The new file holds a copy of your files plus the index, so it needs about as much disk space as the original.', false),
      mode(true, 'mode-inplace', 'Update this ZIP itself', canInPlace
        ? 'Changes the original file. It needs almost no extra space and is quick, and your files inside are not rewritten. If anything goes wrong, the file is put back exactly as it was.'
        : 'Not available: this ZIP already has an index, or its index is damaged. Save a new ZIP instead.', !canInPlace)));
  }

  const ready = embeddingReady();
  root.append(h('div', { class: 'card' }, h('div', { class: 'field row' },
    h('input', { type: 'checkbox', id: 'embed-cb', checked: b.embed && ready, disabled: !ready, onchange: (e) => { b.embed = e.target.checked; refreshBuild(); } }),
    h('label', { for: 'embed-cb', style: null }, 'Include search by meaning')),
    h('div', { class: 'hint small muted' }, 'Keyword search is always included. Search by meaning also finds passages that use different words than your question, and works across languages, but it takes much longer to build.'),
    !ready ? h('p', { class: 'small muted' }, 'The embedding model is not installed. Install it in Models to turn this on.') : null));

  root.append(h('div', { id: 'build-details', 'aria-live': 'polite' }));
  root.append(h('div', { id: 'build-actions' }));
  drawBuildDetails();
}

function drawBuildDetails() {
  const box = $('#build-details'), actions = $('#build-actions'); const b = S.build;
  if (!box || !b) return;
  clear(box); clear(actions);
  const isCreate = b.kind === 'create';

  // Layout preview
  if (isCreate && b.planError) box.append(h('div', { class: 'banner bad' }, b.planError));
  if (isCreate && b.plan) {
    const p = b.plan;
    box.append(h('div', { class: 'card', id: 'layout' }, h('h2', {}, `The new ZIP will contain ${plural(p.total_files, 'file', 'files')} (${p.total_size})`),
      h('ul', { class: 'small' }, p.top_level.map((t) => h('li', {}, h('span', { class: 'mono' }, t.name), t.name.endsWith('/') ? ` (${plural(t.files, 'file', 'files')})` : ''))),
      h('details', {}, h('summary', {}, 'Show every file'), h('ul', { class: 'small' }, p.files.map((f) => h('li', {}, h('span', { class: 'mono' }, f.path), ' ', h('span', { class: 'muted' }, f.size))),
        p.files_hidden ? h('li', { class: 'muted' }, `and ${p.files_hidden} more`) : null)),
      p.renamed.length ? h('div', { class: 'banner warn small' }, h('strong', {}, 'Renamed to avoid overwriting a file with the same name:'), h('ul', {}, p.renamed.map((r) => h('li', {}, h('span', { class: 'mono' }, r.from), ' became ', h('span', { class: 'mono' }, r.to))))) : null,
      p.duplicates_ignored ? h('p', { class: 'small muted' }, `${plural(p.duplicates_ignored, 'file was', 'files were')} chosen more than once and will be stored once.`) : null,
      p.skipped_total ? h('details', {}, h('summary', {}, `${plural(p.skipped_total, 'item', 'items')} left out`), h('ul', { class: 'small' }, p.skipped.map((u) => h('li', {}, h('span', { class: 'mono' }, u.path), ': ', u.reason)))) : null));
  }

  // Estimate
  if (b.estError && b.sources.length) box.append(h('div', { class: 'banner bad' }, b.estError));
  if (b.est) {
    const e = b.est;
    box.append(h('div', { class: 'card', id: 'estimate' }, h('h2', {}, 'What to expect'),
      h('dl', { class: 'facts' },
        h('dt', {}, 'Index added'), h('dd', {}, e.index_text),
        h('dt', {}, b.inPlace ? 'Size after updating' : 'Size of the new ZIP'), h('dd', {}, e.output_text),
        h('dt', {}, 'Time'), h('dd', {}, e.time_text + (b.embed && embeddingReady() ? ` (${e.time_keyword_text} without search by meaning)` : '')),
        h('dt', {}, 'Disk space needed'), h('dd', {}, e.required_text + (e.free_text ? ` (${e.free_text} free)` : ' (free space unknown)'))),
      ...e.notes.map((n) => h('div', { class: 'banner small ' + (/Not enough/.test(n) ? 'bad' : 'warn') }, n))));
  }

  // Where to save, and go
  const needsTarget = !b.inPlace;
  if (needsTarget) {
    const def = isCreate ? (b.sources.length === 1 ? baseName(b.sources[0]).replace(/\.zip$/i, '') : 'KnowZIP') + '.zip' : b.name.replace(/\.zip$/i, '') + '.knowzip.zip';
    box.append(h('div', { class: 'card' }, h('div', { class: 'row' }, h('strong', {}, 'Save the new ZIP as'),
      h('button', { class: 'btn', id: 'pick-target', onclick: async () => { const t = await call('pick_save', { defaultName: def }); if (t) { b.target = t; b.targetSuggested = false; refreshBuild(); drawBuildDetails(); } } }, b.target ? 'Change…' : 'Choose…')),
      h('p', { class: 'mono small', id: 'target-path' }, b.target || 'Not chosen yet'),
      b.target && b.targetSuggested ? h('p', { class: 'small muted' }, 'Suggested: next to your originals. Choose Change to save somewhere else or use another name.') : null));
  }
  const ok = b.sources.length && b.est && !b.estError && b.est.enough_space && (!isCreate || (b.plan && !b.planError)) && (!needsTarget || b.target);
  actions.append(h('div', { class: 'row' },
    h('button', { class: 'btn primary', id: 'go', disabled: !ok, onclick: startBuild }, b.inPlace ? 'Update this ZIP' : (isCreate ? 'Create KnowZIP' : 'Build index')),
    h('button', { class: 'btn', onclick: () => { S.build = null; show(S.archive ? 'archive' : 'home'); } }, 'Cancel')));
  if (b.est && !b.est.enough_space) actions.append(h('p', { class: 'small', style: null }, 'There is not enough free disk space where the result would be saved. Choose another location or free up space.'));
}

async function startBuild() {
  const b = S.build; if (!b || S.working) return;
  const embed = b.embed && embeddingReady();
  if (b.inPlace) {
    const ok = await confirmDialog({ title: 'Update this ZIP itself?', body: 'This changes the original file. Your files inside it are not rewritten, and KnowZIP saves what it needs to put the file back exactly as it was if anything goes wrong or the computer loses power. Keep the file where it is and avoid using it in other programs until this finishes.', ok: 'Update this ZIP', cancel: 'Cancel' });
    if (!ok) return;
  }
  S.build = null;
  show('archive'); S.archive = b.kind === 'index' && b.inPlace ? null : S.archive;
  if (b.kind === 'create') runBuild(() => call('create_archive', { sources: b.sources, target: b.target, embed }));
  else if (b.inPlace) runBuild(() => call('build_index_in_place', { source: b.zip, embed }));
  else runBuild(() => call('build_index', { source: b.zip, target: b.target, embed }));
}

// ------------------------------------------------------------------ archive
function renderArchive() {
  const root = clear($('#screen-archive'));
  if (S.working) return;
  const a = S.archive;
  if (!a) {
    root.append(h('h1', { id: 'h-archive' }, 'Archive'), h('div', { class: 'empty' }, h('p', {}, 'No ZIP is open.'),
      h('button', { class: 'btn primary', onclick: openZip }, 'Open a ZIP…')));
    return;
  }
  const k = a.knowledge;
  const badge = { ready: ['good', 'Searchable'], none: ['warn', 'Not indexed'], incompatible: ['warn', 'Newer index format'], damaged: ['bad', 'Index damaged'] }[k.status];
  root.append(h('div', { class: 'row spread' }, h('div', {}, h('h1', { id: 'h-archive' }, a.name), h('p', { class: 'sub' }, `${plural(a.file_count, 'file', 'files')} · ${fmtBytes(a.size_bytes)} zipped · ${fmtBytes(a.uncompressed_bytes)} unpacked`)),
    h('div', { class: 'row' }, h('span', { class: 'badge ' + badge[0] }, badge[1]), h('button', { class: 'btn', id: 'extract-all', onclick: () => extractFlow(null) }, 'Extract all files…'))));
  root.append(h('div', { id: 'extract-status', 'aria-live': 'polite' }));

  if (k.status === 'ready') {
    root.append(h('p', { class: 'muted small' }, `${plural(k.documents, 'document', 'documents')} indexed · ${plural(k.chunks, 'passage', 'passages')} · ${plural(k.entities || 0, 'name or date', 'names and dates')} · `,
      k.semantic.in_archive ? (k.semantic.available ? 'search by meaning is on' : 'search by meaning is off') : 'keyword search only', ' · ',
      h('button', { class: 'link', onclick: () => show('ask') }, 'Ask a question')));
    if (k.semantic.note) root.append(h('div', { class: 'banner warn small' }, k.semantic.note));
    if (k.unsupported.length) root.append(h('details', {}, h('summary', {}, `${plural(k.unsupported.length, 'file', 'files')} cannot be searched (still in the ZIP)`),
      h('ul', {}, k.unsupported.map((u) => h('li', { class: 'small' }, h('span', { class: 'mono' }, u.path), ': ', u.reason)))));
  } else {
    const embedHint = 'By default your original ZIP is not changed: KnowZIP writes a new file.';
    root.append(h('div', { class: 'banner ' + (k.status === 'damaged' ? 'bad' : 'warn') },
      h('strong', {}, { none: 'This ZIP has no search index yet.', incompatible: 'This ZIP was indexed by a newer KnowZIP.', damaged: 'The search index in this ZIP is damaged.' }[k.status]),
      k.problems.length ? h('ul', { class: 'small' }, k.problems.map((p) => h('li', {}, p))) : null,
      h('p', { class: 'small' }, `To ask questions, build an index. ${a.file_count} files, ${fmtBytes(a.uncompressed_bytes)} unpacked. ${embedHint}`),
      h('button', { class: 'btn primary', onclick: startIndex }, 'Build search index…')));
  }

  const left = h('div', {}); const right = h('div', { id: 'preview-pane' });
  root.append(h('div', { class: 'split' }, left, right));
  const filter = h('input', { type: 'text', id: 'file-filter', placeholder: 'Filter file names', 'aria-label': 'Filter file names' });
  const list = h('ul', { class: 'list card', 'aria-label': 'Files' });
  const draw = () => {
    const q = filter.value.toLowerCase();
    clear(list).append(...a.entries.filter((e) => e.path.toLowerCase().includes(q)).map((e) => h('li', {}, h('button', { class: 'file', 'aria-pressed': S.selected === e.path ? 'true' : 'false', onclick: () => selectFile(e.path) },
      h('span', { class: 'name' }, e.path), h('span', { class: 'size small' }, fmtBytes(e.size))))));
    if (!list.children.length) list.append(h('li', { class: 'empty' }, 'No files match.'));
  };
  filter.addEventListener('input', draw);
  const searchRow = k.status === 'ready' ? searchBox() : null;
  left.append(...[searchRow, h('div', { class: 'field' }, filter), list].filter(Boolean));
  draw();
  drawPreview(right);
}

function searchBox() {
  const wrap = h('div', { class: 'field' });
  const input = h('input', { type: 'text', id: 'content-search', placeholder: 'Search inside the documents', 'aria-label': 'Search inside the documents' });
  const results = h('div', { 'aria-live': 'polite' });
  const run = async () => {
    const query = input.value.trim(); if (!query) { clear(results); return; }
    try {
      const hits = await call('search', { query, mode: 'hybrid' });
      clear(results).append(hits.length ? h('ul', { class: 'list card' }, hits.map((hit) => h('li', {}, h('button', { class: 'file', onclick: () => selectFile(hit.path) },
        h('span', { class: 'name' }, h('strong', {}, hit.path), ' ', h('span', { class: 'muted small' }, hit.location + (hit.found_by.length ? ' · ' + hit.found_by.join(' + ') : '')), h('br'), h('span', { class: 'small' }, highlighted(hit.snippet)))))))
        : h('p', { class: 'muted' }, 'Nothing found.'));
    } catch { /* toast */ }
  };
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') run(); });
  wrap.append(h('div', { class: 'row' }, input, h('button', { class: 'btn', onclick: run }, 'Search')), results);
  return wrap;
}

async function selectFile(path) {
  S.selected = path;
  try { S.preview = await call('preview', { entry: path }); } catch { S.preview = null; }
  const pane = $('#preview-pane'); if (pane) drawPreview(pane);
  document.querySelectorAll('.file').forEach((b) => b.setAttribute('aria-pressed', b.querySelector('.name')?.textContent === path ? 'true' : 'false'));
}
function drawPreview(pane) {
  clear(pane);
  const p = S.preview;
  if (!p) { pane.append(h('div', { class: 'card empty' }, 'Select a file to preview it.')); return; }
  pane.append(h('div', { class: 'card' }, h('div', { class: 'row spread' }, h('strong', { class: 'name' }, p.path), h('span', { class: 'muted small' }, fmtBytes(p.size))),
    p.summary ? h('div', { class: 'banner small', 'aria-label': 'Summary' }, h('strong', {}, 'Summary: '), p.summary, p.outline && p.outline.length > 1 ? h('div', { class: 'muted' }, 'Sections: ' + p.outline.slice(0, 8).join(' · ')) : null) : null,
    h('div', { class: 'row' }, h('button', { class: 'btn', id: 'extract-one', onclick: () => extractFlow([p.path]) }, 'Extract this file…')),
    p.kind === 'text' ? h('pre', { class: 'preview', tabindex: 0, 'aria-label': 'File preview' }, p.text) : h('p', { class: 'muted' }, 'This file is not plain text, so there is no preview. It is still in the ZIP and extracts normally.'),
    p.truncated ? h('p', { class: 'small muted' }, 'Showing the first 200 KB.') : null));
}

// ------------------------------------------------------------------ extract
let extracting = false;
/** Copy files out of the open ZIP into a NEW folder the person chooses the location of. `only` = file names, or null for everything. */
async function extractFlow(only) {
  if (extracting || !S.archive) return;
  const parent = await call('pick_folder', { title: only ? 'Choose where to put the extracted file' : 'Choose where to put the extracted files' });
  if (!parent) return;
  const box = $('#extract-status'); if (!box) return;
  extracting = true;
  const text = h('div', {}, 'Starting…'); const bar = h('div', { class: 'progress', role: 'progressbar', 'aria-label': 'Extraction progress', 'aria-valuemin': '0', 'aria-valuemax': '100', 'aria-valuenow': '0' }, h('div', {}));
  clear(box).append(h('div', { class: 'card' }, text, bar, h('button', { class: 'btn', onclick: () => invoke('cancel_work') }, 'Cancel')));
  const un = await listen('extract-progress', (e) => {
    const [done, total] = e.payload; const pct = total ? Math.round(done / total * 100) : 0;
    text.textContent = `Extracting file ${done} of ${total}…`; bar.firstChild.style.width = pct + '%'; bar.setAttribute('aria-valuenow', String(pct));
  });
  try {
    const r = await invoke('extract_archive', { parent, only });
    clear(box).append(h('div', { class: 'banner good', role: 'status' },
      h('strong', {}, `Extracted ${plural(r.files, 'file', 'files')} (${fmtBytes(r.bytes)}).`), ' ', h('span', { class: 'mono small' }, r.folder), ' ',
      h('button', { class: 'btn', id: 'reveal', onclick: () => call('reveal_path', { path: r.folder }) }, 'Show in folder'),
      r.skipped_links.length ? h('p', { class: 'small' }, `${plural(r.skipped_links.length, 'link', 'links')} inside the ZIP ${r.skipped_links.length === 1 ? 'was' : 'were'} not recreated, for safety.`) : null));
  } catch (e) {
    clear(box).append(h('div', { class: 'banner warn', role: 'alert' }, String(e)));
  } finally { un(); extracting = false; }
}

// ---------------------------------------------------------------------- ask
let streamEl = null, unToken = null, unStatus = null, statusEl = null;
/** Names of ZIPs the picker offers: the open one first, then recent ones. Same names get their folder added. */
function askChoices() {
  const seen = new Set(); const paths = [];
  for (const p of [S.archive && S.archive.path, ...((S.settings && S.settings.recent) || [])]) if (p && !seen.has(p)) { seen.add(p); paths.push(p); }
  const base = (p) => p.split(/[\\/]/).pop();
  const counts = {}; for (const p of paths) counts[base(p)] = (counts[base(p)] || 0) + 1;
  return paths.map((p) => {
    const parts = p.split(/[\\/]/).filter(Boolean);
    return { path: p, label: counts[base(p)] > 1 ? `${base(p)} (${parts.slice(-2, -1)[0] || ''})` : base(p), asked: (S.threads[p] || []).length };
  });
}

/** The "which ZIP am I asking about" control at the top of Ask. */
function zipPicker() {
  const a = S.archive;
  const choices = askChoices();
  const sel = h('select', { id: 'ask-zip', 'aria-label': 'ZIP to ask about', disabled: S.asking || S.switching },
    choices.map((c) => h('option', { value: c.path, selected: !!a && c.path === a.path }, c.label + (c.asked ? ` (${plural(c.asked, 'question', 'questions')})` : ''))),
    h('option', { value: '__open__' }, 'Open another ZIP…'));
  if (!a) { sel.insertBefore(h('option', { value: '', disabled: true }, 'Choose a ZIP…'), sel.firstChild); sel.selectedIndex = 0; }
  sel.addEventListener('change', async () => {
    const v = sel.value;
    if (v === '__open__') { sel.value = a ? a.path : ''; const p = await call('pick_zip'); if (p) switchAsk(p); return; }
    if (!a || v !== a.path) switchAsk(v);
  });
  const status = a ? h('span', { class: 'badge ' + (a.knowledge.status === 'ready' ? 'good' : 'warn') }, a.knowledge.status === 'ready' ? 'Searchable' : 'Not indexed') : null;
  return h('div', { class: 'zip-picker' },
    h('label', { for: 'ask-zip' }, 'ZIP to ask about'),
    h('div', { class: 'row' }, sel, status, S.switching ? h('span', { class: 'small muted', role: 'status' }, 'Opening…') : null,
      S.thread.length && !S.asking ? h('button', { class: 'link', id: 'clear-thread', onclick: () => { S.thread.length = 0; renderAsk(); } }, 'Clear this conversation') : null),
    h('div', { class: 'hint small muted' }, choices.length > 1 || !a ? 'Each ZIP keeps its own conversation until you quit KnowZIP.' : 'Open other ZIPs from here; each keeps its own conversation until you quit KnowZIP.'));
}

/** Switch the ZIP Ask is about, keeping the conversation of the one we leave. */
async function switchAsk(path) {
  if (S.asking || S.switching) return;
  S.switching = true; renderAsk();
  try {
    const ok = await loadArchive(path, { stay: true });
    if (ok) toast(`Now asking about ${S.archive.name}.`);
    S.settings = await call('get_settings').catch(() => S.settings);
  } finally { S.switching = false; renderAsk(); $('#ask-zip')?.focus(); }
}

function renderAsk() {
  const root = clear($('#screen-ask'));
  root.append(h('h1', { id: 'h-ask' }, 'Ask'));
  const a = S.archive;
  root.append(zipPicker());
  if (!a) { root.append(h('div', { class: 'empty' }, h('p', {}, 'Choose a ZIP above, or open one, to ask questions about it.'), h('button', { class: 'btn primary', onclick: openZip }, 'Open a ZIP…'))); return; }
  if (a.knowledge.status !== 'ready') {
    root.append(h('div', { class: 'banner warn' }, 'This ZIP needs a search index before you can ask questions. ', h('button', { class: 'link', onclick: () => show('archive') }, 'Build one')));
    return;
  }
  root.append(h('p', { class: 'sub' }, `${plural(a.knowledge.documents, 'document', 'documents')} indexed. Answers are checked against the files, and each source can be opened.`));
  const thread = h('div', { class: 'thread', id: 'thread', 'aria-live': 'polite' });
  root.append(thread);
  for (const t of S.thread) drawTurn(thread, t);
  if (!S.thread.length) thread.append(h('div', { class: 'empty' }, 'Ask a question in plain language, for example “How many days of leave do staff get?”.'));

  const ta = h('textarea', { id: 'question', rows: 2, placeholder: S.thread.length ? 'Ask a follow-up question…' : 'Type your question…', 'aria-label': `Your question about ${a.name}` });
  const send = h('button', { class: 'btn primary', id: 'send', onclick: () => submit(ta) }, 'Ask');
  const stop = h('button', { class: 'btn', id: 'stop', hidden: true, onclick: cancelAsk }, 'Stop');
  ta.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); submit(ta); } });
  root.append(h('div', { class: 'askbar' }, ta, h('div', { class: 'row spread', style: null }, h('span', { class: 'small muted' }, 'Enter to ask · Shift+Enter for a new line · Esc to stop'), h('span', { class: 'row' }, stop, send))));
  setBusy(S.asking);
}
/** Redraw the ZIP picker (its question counts and buttons change as answers arrive). */
function refreshPicker() {
  const old = $('.zip-picker');
  if (old && S.screen === 'ask') old.replaceWith(zipPicker());
}
function setBusy(b) {
  refreshPicker();
  const send = $('#send'), stop = $('#stop');
  if (send) send.disabled = b; if (stop) stop.hidden = !b;
}
function cancelAsk() { invoke('cancel_ask'); }

function drawTurn(thread, t) {
  thread.querySelector('.empty')?.remove();
  thread.append(h('div', { class: 'q' }, t.q));
  const card = h('div', { class: 'a' });
  thread.append(card);
  if (t.answer) fillAnswer(card, t.answer); else if (t.error) card.append(h('p', {}, t.error)); else {
    card.append(h('div', { class: 'small muted status' }, 'Thinking…'), h('div', { class: 'text streaming' }));
    streamEl = card.querySelector('.streaming'); statusEl = card.querySelector('.status');
  }
}

const NO_ANSWER_MARKER = 'INSUFFICIENT_EVIDENCE';

async function submit(ta) {
  const q = ta.value.trim();
  if (!q || S.asking) return;
  const previous = S.thread.length ? S.thread[S.thread.length - 1].q : null;
  ta.value = '';
  const turn = { q, answer: null, error: null };
  S.thread.push(turn);
  S.asking = true; setBusy(true);
  const thread = $('#thread'); drawTurn(thread, turn);
  const card = thread.lastElementChild;
  card.scrollIntoView({ block: 'end', behavior: 'auto' });
  let draftStarted = false;
  unToken = await listen('ask-token', (e) => {
    if (!streamEl) return;
    streamEl.textContent += e.payload;
    if (!draftStarted) { draftStarted = true; if (statusEl) statusEl.textContent = 'Draft, still being checked against your files…'; }
    // The model's "no answer" marker (see INSUFFICIENT in crates/answer/src/prompt.rs) is not an answer:
    // hold the text back while it could still be turning into the marker, and hide it once it has.
    const t = streamEl.textContent.trim().toUpperCase();
    streamEl.hidden = t.length > 0 && (t.includes(NO_ANSWER_MARKER) || NO_ANSWER_MARKER.startsWith(t));
  });
  unStatus = await listen('ask-status', (e) => { if (statusEl) statusEl.textContent = e.payload; });
  try {
    turn.answer = await call('ask', { question: q, previous });
    clear(card); fillAnswer(card, turn.answer);
  } catch (e) { turn.error = String(e); clear(card).append(h('p', {}, turn.error)); }
  finally { unToken?.(); unStatus?.(); streamEl = null; statusEl = null; S.asking = false; setBusy(false); card.scrollIntoView({ block: 'nearest' }); $('#question')?.focus(); }
}

const LEVEL_CLASS = { strong: 'good', moderate: 'accent', weak: 'warn', insufficient: 'bad' };
function fillAnswer(card, a) {
  const ev = a.evidence;
  const head = h('div', { class: 'row' }, h('span', { class: 'badge ' + LEVEL_CLASS[ev.level], title: 'How well the answer is backed by your files. This is not a probability.' }, ev.label),
    h('span', { class: 'small muted' }, a.used_model ? 'Written by ' + (a.model || 'a local model') : 'Matching passages (no answer was generated)'));
  card.append(head);

  if (a.abstained || (!a.text && a.used_model)) card.append(h('p', { class: 'text' }, 'The files do not contain enough information to answer this.'));
  else if (a.text && ev.level === 'insufficient') card.append(h('p', { class: 'small muted' }, 'Not verified: none of this is backed by your files, so do not rely on it.'), h('div', { class: 'text muted' }, a.text));
  else if (a.text) card.append(h('div', { class: 'text' }, a.text));
  else if (!a.sources.length) card.append(h('p', { class: 'text' }, 'Nothing in this ZIP matches that question.'));
  else card.append(h('p', { class: 'small muted' }, 'These passages match your question:'));

  card.append(h('details', { open: ev.level === 'weak' || ev.level === 'insufficient' }, h('summary', {}, 'Why this rating'),
    h('ul', { class: 'small' }, ev.reasons.map((r) => h('li', {}, r)), ev.conflicts.map((c) => h('li', {}, 'Conflict: ' + c)))));

  if (a.citations.length) {
    const box = h('div', {}, h('h2', {}, 'Sources'));
    for (const c of a.citations) {
      const tag = { verified: ['good', 'verified in the file'], unsupported: ['bad', 'not supported by this file'], unknown: ['bad', 'no such source'] }[c.support];
      box.append(h('div', { class: 'cite' }, h('div', { class: 'row' }, h('strong', {}, `[S${c.n}]`), c.path ? h('button', { class: 'link mono', onclick: () => openSource(c.path) }, c.path) : null,
        c.location ? h('span', { class: 'muted small' }, c.location) : null, h('span', { class: 'badge ' + tag[0] }, tag[1]), c.matched_by_verification ? h('span', { class: 'badge', title: 'The model did not cite this itself; KnowZIP found the passage that supports the statement.' }, 'matched by KnowZIP') : null),
        c.passage ? h('blockquote', { class: 'small' }, c.passage) : null));
    }
    card.append(box);
  }
  if (a.sources.length) card.append(h('details', {}, h('summary', {}, `All ${a.sources.length} passages the model was shown`),
    a.sources.map((s) => h('div', { class: 'cite' }, h('div', { class: 'row' }, h('strong', {}, `[S${s.n}]`), h('button', { class: 'link mono', onclick: () => openSource(s.path) }, s.path), h('span', { class: 'muted small' }, s.location)), h('blockquote', { class: 'small' }, s.text)))));

  const meta = `Type: ${a.query_type} · found in ${Math.round(a.retrieve_ms)} ms` + (a.first_token_ms != null ? ` · first word after ${Math.round(a.first_token_ms)} ms` : '');
  card.append(h('div', { class: 'row spread' }, h('span', { class: 'small muted' }, meta),
    h('button', { class: 'btn', onclick: () => copyAnswer(a) }, 'Copy answer')));
}

async function openSource(path) {
  if (!S.archive?.entries.some((e) => e.path === path)) { toast('That file is not in this ZIP.', true); return; }
  show('archive'); await selectFile(path);
}

async function copyAnswer(a) {
  const lines = [a.text || '(no answer)', ''];
  const seen = new Set();
  for (const c of a.citations.filter((x) => x.support === 'verified')) {
    const key = c.path + c.location; if (seen.has(key)) continue; seen.add(key);
    lines.push(`Source: ${c.path}${c.location ? ' (' + c.location + ')' : ''}`);
  }
  lines.push(`Evidence: ${a.evidence.label}`);
  try { await navigator.clipboard.writeText(lines.join('\n')); toast('Copied.'); } catch { toast('Could not copy to the clipboard.', true); }
}

// ------------------------------------------------------------------- models
let unDl = null;
async function renderModels() {
  const root = clear($('#screen-models'));
  root.append(h('h1', { id: 'h-models' }, 'Models'), h('p', { class: 'sub' }, 'Models are downloaded once and shared by every ZIP. Nothing is downloaded until you confirm the size.'));
  let m;
  try { m = S.models = await call('models'); } catch { return; }
  const hw = m.hardware;
  root.append(h('div', { class: 'card' }, h('h2', {}, 'This computer'), h('p', { class: 'small' }, hw.summary + ' · ' + fmtBytes(hw.free_disk_bytes) + ' free on the model disk' + (hw.accelerators.length ? ' · ' + hw.accelerators.join(', ') : '')),
    h('p', { class: 'small muted' }, `Memory available for a model: ${fmtBytes(hw.model_budget_bytes)} (${hw.budget_explanation}). Stored in ${m.folder}`)));

  const es = embeddingState(m);
  const emb = es.offer;
  const rec = m.models.find((x) => x.recommended && x.kind === 'generation');
  const haveGen = m.models.some((x) => x.kind === 'generation' && ['installed', 'present', 'imported'].includes(x.status));
  const embNeeded = emb && !es.ok;
  if (embNeeded || (!haveGen && rec)) {
    const ids = [embNeeded ? emb.id : null, !haveGen && rec ? rec.id : null].filter(Boolean);
    root.append(h('div', { class: 'banner' }, h('strong', {}, 'First-time setup'),
      h('ul', { class: 'small' }, embNeeded ? h('li', {}, `Required for search by meaning: ${emb.name} (${fmtBytes(emb.download_bytes)})`) : null,
        !haveGen && rec ? h('li', {}, `Recommended for answers on this computer: ${rec.name} ${rec.quantization} (${fmtBytes(rec.download_bytes)})`) : null),
      h('div', { class: 'row' }, h('button', { class: 'btn primary', onclick: () => startDownload(ids) }, 'Download these…'), h('span', { class: 'small muted' }, 'You can also choose models yourself below.'))));
  }
  if (!m.native_backend) root.append(h('div', { class: 'banner small' }, 'This build of KnowZIP cannot run downloaded models itself yet. It will use a local Ollama server for answers if one is running; downloaded models are stored and verified for when the built-in runtime is available.'));

  const dl = h('div', { id: 'dl-progress' }); root.append(dl);
  const table = h('table', {}, h('thead', {}, h('tr', {}, ['Model', 'Size', 'License', 'Fit on this computer', 'Status', 'Actions'].map((x) => h('th', { scope: 'col' }, x)))));
  const body = h('tbody', {}); table.append(body);
  const fitText = { comfortable: ['good', 'Comfortable'], fits: ['accent', 'Fits'], tight: ['warn', 'Tight'], too_large: ['bad', 'Too large'] };
  const statusText = { not_installed: 'Not installed', partial: 'Partly downloaded', present: 'Present (not verified)', installed: 'Installed', corrupt: 'Corrupt', imported: 'Imported' };
  for (const r of m.models) {
    const installed = ['installed', 'present', 'imported'].includes(r.status);
    const actions = h('div', { class: 'row' });
    if (!installed) actions.append(h('button', { class: 'btn', onclick: () => startDownload([r.id]) }, r.status === 'partial' ? 'Resume' : 'Download…'));
    if (installed && !r.active && !r.preferred) actions.append(h('button', { class: 'btn', onclick: () => useModel(r.id) }, r.kind === 'embedding' ? 'Use for new indexes' : 'Use'));
    if (installed && r.status !== 'imported') actions.append(h('button', { class: 'btn', onclick: () => verifyModel(r.id) }, 'Verify'));
    if (installed || r.status === 'corrupt') actions.append(h('button', { class: 'btn danger', onclick: () => removeModel(r) }, 'Remove'));
    body.append(h('tr', {},
      h('td', {}, h('strong', {}, r.name), ' ', h('span', { class: 'muted small' }, r.quantization), r.active || (r.preferred && installed) ? h('span', { class: 'badge good' }, r.kind === 'embedding' ? ' used for new indexes' : ' active') : null, r.recommended || (r.kind === 'embedding' && r.preferred && !installed) ? h('span', { class: 'badge accent' }, ' recommended') : null,
        h('div', { class: 'small muted' }, r.publisher + ' · ' + r.runtime), r.notes ? h('div', { class: 'small muted' }, r.notes) : null),
      h('td', {}, fmtBytes(r.download_bytes)), h('td', {}, r.license),
      h('td', {}, r.fit ? [h('span', { class: 'badge ' + fitText[r.fit][0] }, fitText[r.fit][1]), h('div', { class: 'small muted' }, 'about ' + fmtBytes(r.memory_bytes) + ' of memory'), r.fit_notes.map((n) => h('div', { class: 'small muted' }, n))] : h('span', { class: 'muted' }, 'n/a')),
      h('td', {}, statusText[r.status], r.status_detail ? h('div', { class: 'small muted' }, r.status_detail) : null), h('td', {}, actions)));
  }
  root.append(h('div', { class: 'card', style: null }, table));
  root.append(h('div', { class: 'row' }, h('button', { class: 'btn', onclick: importGguf }, 'Import your own GGUF model…'),
    h('span', { class: 'small muted' }, 'Imported models are not verified against any publisher and their license is unknown.')));
}

async function startDownload(ids, { host, after = renderModels } = {}) {
  let plan;
  try { plan = await call('download_plan', { ids }); } catch { return; }
  if (plan.bytes_to_download === 0) { toast('Already downloaded.'); return; }
  const enough = plan.free_bytes > plan.bytes_to_download * 1.05;
  const ok = await confirmDialog({
    title: 'Download ' + fmtBytes(plan.bytes_to_download) + '?',
    body: h('div', {}, h('ul', {}, plan.items.map((i) => h('li', {}, `${i.name}: ${fmtBytes(i.bytes)}, license ${i.license}, from ${i.source}`))),
      h('p', {}, `Free space on this disk: ${fmtBytes(plan.free_bytes)}. Each file is checked against its published checksum before it is installed, and an interrupted download can be resumed.`),
      !enough ? h('p', { class: 'small', style: null }, 'There may not be enough free space.') : null),
    ok: 'Download',
  });
  if (!ok) return;
  const box = clear(host || $('#dl-progress'));
  const text = h('div', {}, 'Starting…'), bar = h('div', { class: 'progress' }, h('div', {}));
  bar.setAttribute('role', 'progressbar'); bar.setAttribute('aria-label', 'Download progress'); bar.setAttribute('aria-valuemin', '0'); bar.setAttribute('aria-valuemax', '100'); bar.setAttribute('aria-valuenow', '0');
  box.append(h('div', { class: 'card' }, text, bar, h('button', { class: 'btn', onclick: () => invoke('cancel_download') }, 'Pause')));
  unDl = await listen('download-progress', (e) => {
    const p = e.payload; text.textContent = `${p.model}: ${p.file}  ${fmtBytes(p.overall_done)} of ${fmtBytes(p.overall_total)}`;
    const pct = Math.round(100 * p.overall_done / Math.max(1, p.overall_total));
    bar.firstChild.style.width = pct + '%'; bar.setAttribute('aria-valuenow', String(pct));
  });
  try { await call('download', { ids, confirmedBytes: plan.bytes_to_download }); toast('Downloaded and verified.'); S.settings = null; }
  catch (e) { if (!String(e).includes('cancelled')) toast(String(e), true); else toast('Paused. You can resume later.'); }
  finally { unDl?.(); after(); }
}
async function verifyModel(id) { try { const p = await call('verify_model', { id }); toast(p.length ? 'Problem: ' + p.join('; ') : 'Verified: files match their published checksums.', p.length > 0); renderModels(); } catch {} }
async function useModel(id) { try { await call('use_model', { id }); toast('Now using this model.'); renderModels(); } catch {} }
async function removeModel(r) {
  if (await confirmDialog({ title: `Remove ${r.name}?`, body: `This frees ${fmtBytes(r.download_bytes)}. You can download it again later.`, ok: 'Remove', danger: true })) {
    try { await call('remove_model', { id: r.id }); renderModels(); } catch {}
  }
}
async function importGguf() {
  const file = await call('pick_gguf'); if (!file) return;
  const suggested = file.split(/[\\/]/).pop().replace(/\.gguf$/i, '');
  const input = h('input', { type: 'text', id: 'imp-name', value: suggested, 'aria-label': 'Model name' });
  const dlg = $('#confirm');
  const name = await new Promise((resolve) => {
    clear(dlg).append(h('h2', { id: 'confirm-title' }, 'Import model'), h('p', { class: 'small' }, 'KnowZIP copies the file into its model folder. It checks that it is a GGUF file but cannot verify who made it or what license applies.'), input,
      h('menu', {}, h('button', { class: 'btn', onclick: () => dlg.close('cancel') }, 'Cancel'), h('button', { class: 'btn primary', onclick: () => dlg.close('ok') }, 'Import')));
    dlg.onclose = () => resolve(dlg.returnValue === 'ok' ? input.value.trim() : null); dlg.showModal();
  });
  if (!name) return;
  try { await call('import_gguf', { file, name }); toast('Imported.'); renderModels(); } catch {}
}

// ----------------------------------------------------------------- settings
const fmtMb = (mb) => (mb >= 1000 ? `${+(mb / 1000).toFixed(1)} GB` : `${mb} MB`);
async function renderSettings() {
  const root = clear($('#screen-settings'));
  root.append(h('h1', { id: 'h-settings' }, 'Settings'));
  const s = S.settings = await call('get_settings');
  let m; try { m = S.models || await call('models'); } catch { m = null; }
  let fl = null; try { fl = await call('file_limit_info'); } catch { fl = null; }
  const num = (key, min, max, step = 1) => h('input', { type: 'number', id: 's-' + key, value: s[key], min, max, step });
  const sel = (key, opts) => h('select', { id: 's-' + key }, opts.map(([v, l]) => h('option', { value: v, selected: s[key] === v }, l)));
  const field = (label, control, hint) => h('div', { class: 'field' }, h('label', { for: control.id }, label), control, hint ? h('div', { class: 'hint' }, hint) : null);
  const folder = h('span', { class: 'mono', id: 's-folder' }, s.model_dir || (m ? m.folder : 'default folder'));
  const form = h('div', { class: 'card' },
    h('h2', {}, 'Models'),
    h('div', { class: 'field' }, h('label', {}, 'Model storage folder'), h('div', { class: 'row' }, folder,
      h('button', { class: 'btn', onclick: async () => { const p = await call('pick_folder', { title: 'Choose where models are stored' }); if (p) { s.model_dir = p; folder.textContent = p; } } }, 'Change…'),
      h('button', { class: 'btn', onclick: () => { s.model_dir = null; folder.textContent = 'default folder'; } }, 'Use default')),
      h('div', { class: 'hint' }, 'Models are large. Moving this does not move files already downloaded.')),
    field('Where answers are generated', sel('backend', [['auto', 'Automatic'], ['native', 'Built-in (models downloaded by KnowZIP)'], ['ollama', 'Ollama on this computer']]), m && !m.native_backend ? 'This build has no built-in runtime, so Automatic uses Ollama.' : null),
    field('Ollama model name', h('input', { type: 'text', id: 's-ollama_model', value: s.ollama_model })),
    field('Ollama address', h('input', { type: 'text', id: 's-ollama_endpoint', value: s.ollama_endpoint }), 'Only addresses on this computer are accepted, so your documents are never sent elsewhere.'),
    h('h2', {}, 'Performance'),
    field('Processor use', sel('performance', [['efficient', 'Efficient (quiet: one core while indexing)'], ['balanced', 'Balanced (two cores while indexing)'], ['maximum', 'Maximum (all cores)']]), 'Applies to building indexes and to answers. Spinning idle threads are always off, because they only wasted battery.'),
    h('div', { class: 'field row' }, h('input', { type: 'checkbox', id: 's-battery_aware', checked: s.battery_aware }), h('label', { for: 's-battery_aware', style: null }, 'Use one processor core for indexing while on battery power or in low power mode')),
    fl ? field('Largest file to make searchable',
      h('select', { id: 's-max_file_mb' }, [h('option', { value: '', selected: s.max_file_mb == null }, `Automatic (${fmtMb(fl.automatic_mb)} on this computer)`),
        ...fl.choices_mb.map((c) => h('option', { value: String(c), selected: s.max_file_mb === c }, fmtMb(c))),
        // A saved value that is not in the list (set on another computer, or the list changed) stays selected, so saving something else does not reset it.
        ...(s.max_file_mb != null && !fl.choices_mb.includes(s.max_file_mb) ? [h('option', { value: String(s.max_file_mb), selected: true }, `${fmtMb(s.max_file_mb)}${s.max_file_mb > fl.safe_max_mb ? ' (more than this computer can handle; ' + fmtMb(fl.safe_max_mb) + ' is used)' : ''}`)] : [])]),
      `Bigger files are still stored in the ZIP, they just cannot be searched. A big file needs several times its size in memory (a JSON file about 7 times). This computer has ${fl.total_ram_text}, so the most it can safely handle is about ${fmtMb(fl.safe_max_mb)}.`) : null,
    field('Free models from memory after (minutes without use)', num('unload_after_minutes', 0, 720), '0 keeps the models loaded until you quit. They reload automatically the next time they are needed.'),
    h('div', { class: 'field', id: 'accel' }),
    h('div', { class: 'field', id: 'resources' }),
    field('Graphics processor', sel('gpu', [['auto', 'Use it when available (Metal on Mac)'], ['cpuonly', 'Processor only']]), 'The Apple Neural Engine is not used yet.'),
    field('Passages shown to the model', num('max_sources', 1, 8), 'Three worked best with small models: more passages made answers slower without making them more accurate.'),
    field('Context size (tokens of source text)', num('context_tokens', 400, 16000, 100)),
    field('Longest answer (tokens)', num('max_answer_tokens', 32, 2000, 10)),
    h('div', { class: 'field row' }, h('input', { type: 'checkbox', id: 's-embed_by_default', checked: s.embed_by_default }), h('label', { for: 's-embed_by_default', style: null }, 'Include search by meaning when building an index')),
    h('div', { class: 'row' }, h('button', { class: 'btn primary', onclick: save }, 'Save settings')));
  async function save() {
    const v = (id) => $('#s-' + id);
    const next = { ...s, backend: v('backend').value, ollama_model: v('ollama_model').value, ollama_endpoint: v('ollama_endpoint').value, performance: v('performance').value, gpu: v('gpu').value,
      max_sources: +v('max_sources').value, context_tokens: +v('context_tokens').value, max_answer_tokens: +v('max_answer_tokens').value, embed_by_default: v('embed_by_default').checked,
      embed_accel: v('embed_accel') ? v('embed_accel').value : s.embed_accel, max_file_mb: v('max_file_mb') ? (v('max_file_mb').value ? +v('max_file_mb').value : null) : s.max_file_mb, battery_aware: v('battery_aware').checked, unload_after_minutes: +v('unload_after_minutes').value };
    try { S.settings = await call('set_settings', { settings: next }); S.models = null; toast('Saved.'); renderSettings(); } catch {}
  }
  root.append(form);
  const drawResources = async () => {
    const box = $('#resources'); if (!box) return;
    try {
      const r = await call('resources');
      const power = { mains: 'plugged in', battery: 'on battery' + (r.battery_percent != null ? ` (${r.battery_percent}%)` : ''), unknown: 'power source unknown' }[r.power_source];
      clear(box).append(h('div', { class: 'small' }, h('strong', {}, 'In memory now: '),
        [r.embedding_loaded ? 'search by meaning' : null, r.generation_loaded ? 'answer model' : null].filter(Boolean).join(' and ') || 'no models', ' · this computer is ' + power + (r.low_power_mode ? ', low power mode on' : '') + ' '),
        h('button', { class: 'btn', id: 'free-memory', disabled: !r.embedding_loaded && !r.generation_loaded, onclick: async () => { const freed = await call('unload_models'); toast(freed ? 'Models freed from memory.' : 'Nothing to free, or a job is still using them.'); drawResources(); } }, 'Free memory now'));
    } catch { /* toast shown */ }
  };
  drawResources();
  const drawAccel = async () => {
    const box = $('#accel'); if (!box) return;
    try {
      const a = await call('acceleration');
      const usable = (o) => o.built_in && o.detected;
      const sel = h('select', { id: 's-embed_accel' }, a.embedding.map((o) => h('option', { value: o.id, selected: o.selected, disabled: !usable(o) && !o.selected },
        o.label + (!o.built_in ? ' (not in this build)' : !o.detected ? ' (not found on this computer)' : ''))));
      const active = a.embedding.find((o) => o.in_use);
      const picked = () => a.embedding.find((o) => o.id === sel.value);
      const note = h('div', { class: 'hint' });
      const showNote = () => { const o = picked(); note.textContent = o ? o.note : ''; };
      sel.addEventListener('change', showNote); showNote();
      const gen = a.in_process
        ? (a.generation_built.length ? `Answers can use ${a.generation_built.join(' and ')} in this build.` : 'Answers run on the processor in this build.')
        : 'This build does not run answer models itself.';
      const missing = a.generation_detected.filter((d) => !a.generation_built.includes(d));
      clear(box).append(h('label', { for: 's-embed_accel' }, 'Search by meaning runs on'), sel, note,
        active && active.id !== sel.value ? h('div', { class: 'hint' }, `Currently loaded on: ${active.label}. A change applies the next time the model loads.`) : null,
        h('div', { class: 'hint' }, gen + (missing.length ? ` This computer also has ${missing.join(' and ')}, which this build cannot use: a build made for it is needed.` : '') + ' Anything unavailable falls back to the processor.'));
    } catch { /* toast shown */ }
  };
  drawAccel();

  root.append(h('div', { class: 'card' }, h('h2', {}, 'First-run setup'), h('p', { class: 'small' }, 'Go through the welcome steps again: models, answers and easy access.'), h('button', { class: 'btn', id: 'rerun-setup', onclick: () => { setupState.step = 0; show('setup'); } }, 'Run setup again')));
  const finderBox = h('div', { class: 'card', id: 'finder-action' });
  root.append(finderBox);
  const drawFinder = async () => {
    try {
      const f = await call('finder_action_status');
      if (!f.supported) { finderBox.hidden = true; return; }
      clear(finderBox).append(h('h2', {}, 'Finder right-click menu'),
        h('p', { class: 'small' }, f.installed ? `Installed. In Finder, right-click files or folders and choose Quick Actions, then "${f.menu_title}".` : `Adds "${f.menu_title}" to Finder's right-click menu (under Quick Actions), so you can start a new KnowZIP from the files you selected. It only opens KnowZIP with those files; nothing runs until you choose it.`),
        h('button', { class: 'btn', id: 'finder-toggle', onclick: async () => { try { await call('finder_action_set', { enabled: !f.installed }); } finally { drawFinder(); } } }, f.installed ? 'Remove from Finder' : 'Add to Finder'),
        f.installed ? h('p', { class: 'small muted', id: 'finder-help' }, 'Not in the menu yet? Right-click again, or relaunch Finder (hold Option, right-click the Finder icon in the Dock, choose Relaunch). If it is listed but switched off, tick it in System Settings, Privacy and Security, Extensions, Finder.') : null,
        h('p', { class: 'small muted' }, 'You can also drag files, folders or a ZIP onto the KnowZIP window or its Dock icon, or use Open With on a ZIP.'));
    } catch { finderBox.hidden = true; }
  };
  drawFinder();

  const cliBox = h('div', { class: 'card', id: 'cli-tool' });
  root.append(cliBox);
  const drawCli = async () => {
    try {
      const c = await call('cli_tool_status');
      if (!c.supported) { cliBox.hidden = true; return; }
      const set = async (enabled) => { try { await call('cli_tool_set', { enabled }); } finally { drawCli(); } };
      clear(cliBox).append(h('h2', {}, 'Command line'),
        h('p', { class: 'small' }, c.installed
          ? (c.stale ? `The command at ${c.link} points to an older or moved copy of KnowZIP. Reinstall to fix it.` : `Installed at ${c.link}. Open a new Terminal window and type: knowzip --help`)
          : 'Adds a "knowzip" command to Terminal, so you can build, index, search and ask from the command line. It is only a link to this app: nothing else is installed and no administrator password is needed.'),
        c.installed && c.path_hint ? h('div', { class: 'banner small' }, 'This folder is not searched by default. Add this line to your shell start-up file (for example ~/.zshrc), then open a new Terminal window:', h('pre', { class: 'mono' }, c.path_hint)) : null,
        h('div', { class: 'row' },
          h('button', { class: 'btn', id: 'cli-install', onclick: () => set(true) }, c.installed ? (c.stale ? 'Reinstall' : 'Reinstall') : 'Install the command'),
          c.installed ? h('button', { class: 'btn', id: 'cli-remove', onclick: () => set(false) }, 'Remove') : null));
    } catch { cliBox.hidden = true; }
  };
  drawCli();

  root.append(h('div', { class: 'card' }, h('h2', {}, 'Privacy'),
    h('ul', { class: 'small' },
      h('li', {}, 'Your documents, questions and answers are processed on this computer only.'),
      h('li', {}, 'No account, no analytics, no tracking.'),
      h('li', {}, 'The only internet use is downloading models from Hugging Face, and only after you confirm the download. A local Ollama server, if you use one, runs on this computer.'),
      h('li', {}, 'Files inside a ZIP are never opened or run, and links inside them are never followed.'))));

  const cacheBox = h('div', { class: 'card' }, h('h2', {}, 'Cache'));
  root.append(cacheBox);
  const drawCache = async () => {
    const c = await call('cache_info');
    clear(cacheBox).append(h('h2', {}, 'Cache'), h('p', { class: 'small' }, `${plural(c.partial_files, 'unfinished download', 'unfinished downloads')} (${fmtBytes(c.partial_download_bytes)}) · ${plural(c.recent_archives, 'recent archive', 'recent archives')} remembered`),
      h('button', { class: 'btn', onclick: async () => { if (await confirmDialog({ title: 'Clear cache?', body: 'Unfinished downloads are deleted (finished models are kept) and the recent list is emptied.', ok: 'Clear' })) { await call('clear_cache'); S.settings = null; drawCache(); } } }, 'Clear cache…'));
  };
  drawCache();
  root.append(h('div', { class: 'card small muted' }, 'KnowZIP 0.1.0 · built-in model runtime: ' + (m ? (m.native_backend ? 'yes' : 'no') : 'unknown')));
}

// ------------------------------------------------------------- first-run setup
const SETUP_STEPS = ['Welcome', 'Search by meaning', 'Answers', 'Easy access', 'Ready'];
const setupState = { step: 0 };

async function finishSetup() {
  S.settings = await call('get_settings');
  if (!S.settings.onboarded) S.settings = await call('set_settings', { settings: { ...S.settings, onboarded: true } });
}
async function leaveSetup(to) { try { await finishSetup(); } catch { /* shown */ } show(to); }

async function renderSetup() {
  const root = clear($('#screen-setup'));
  const i = setupState.step, total = SETUP_STEPS.length;
  const m = S.models = await call('models').catch(() => S.models);
  const next = () => { setupState.step = Math.min(total - 1, setupState.step + 1); renderSetup(); };
  const back = () => { setupState.step = Math.max(0, setupState.step - 1); renderSetup(); };
  root.append(h('p', { class: 'small muted', id: 'setup-progress' }, `Step ${i + 1} of ${total}: ${SETUP_STEPS[i]}`),
    h('h1', { id: 'h-setup', tabindex: '-1' }, ['Welcome to KnowZIP', 'Search by meaning', 'Answers to your questions', 'Open files faster', 'You are ready'][i]));
  const body = h('div', { class: 'card' }); root.append(body);
  const dl = h('div', { id: 'setup-dl', 'aria-live': 'polite' });
  const es = embeddingState(m);
  const emb = es.offer, embOk = es.ok;
  const gens = m ? m.models.filter((x) => x.kind === 'generation') : [];
  const haveGen = gens.some((x) => ['installed', 'present', 'imported'].includes(x.status));
  const rec = m && m.models.find((x) => x.recommended);

  if (i === 0) {
    body.append(h('p', {}, 'KnowZIP lets you ask questions about the files inside a ZIP and get answers with sources you can check.'),
      h('ul', {}, h('li', {}, 'Everything runs on this computer. Your files, questions and answers are never sent anywhere.'),
        h('li', {}, 'No account and no tracking.'),
        h('li', {}, 'The only internet use is downloading models, and only after you see the size and say yes.'),
        h('li', {}, 'Your original files and ZIPs are not changed unless you explicitly choose to.')),
      h('p', { class: 'small muted' }, 'This takes about a minute. You can skip any step and change everything later in Settings and Models.'));
  } else if (i === 1) {
    body.append(h('p', {}, 'Keyword search always works. Search by meaning also finds passages that use different words than your question, and works across languages. It needs a small model.'),
      embOk ? h('p', {}, h('span', { class: 'badge good' }, 'Installed'), ' ', es.used.name, ' is ready.')
        : (emb ? h('div', {}, h('p', {}, `${emb.name}: ${fmtBytes(emb.download_bytes)}, license ${emb.license}.`), emb.notes ? h('p', { class: 'small muted' }, emb.notes.split('. ').slice(0, 2).join('. ') + '.') : null, h('button', { class: 'btn primary', id: 'setup-get-embedding', onclick: () => startDownload([emb.id], { host: dl, after: renderSetup }) }, 'Download…'),
          h('p', { class: 'small muted' }, 'You will be asked to confirm before anything downloads. Skip this step to use keyword search only.')) : h('p', { class: 'muted' }, 'Model information is unavailable right now.')), dl);
  } else if (i === 2) {
    const active = gens.find((x) => x.active);
    body.append(h('p', {}, 'To write answers, KnowZIP can run a language model on this computer. Without one, you still see the matching passages from your files, and you can use a local Ollama server if you have one.'),
      haveGen ? h('p', {}, h('span', { class: 'badge good' }, 'Ready'), ' ', active ? `${active.name} (${active.quantization}) is selected.` : 'A model is installed.')
        : (rec && m.native_backend ? h('div', {}, h('p', {}, h('strong', {}, rec.name), ` ${rec.quantization}: ${fmtBytes(rec.download_bytes)}, license ${rec.license}. Recommended for this computer (about ${fmtBytes(rec.memory_bytes)} of memory).`),
          h('button', { class: 'btn primary', id: 'setup-get-answer', onclick: () => startDownload([rec.id], { host: dl, after: renderSetup }) }, 'Download…'),
          h('p', { class: 'small muted' }, 'Larger models are in Models. Skip this step to see passages only, or use Ollama.'))
          : h('p', { class: 'muted' }, m && !m.native_backend ? 'This build uses a local Ollama server for answers when one is running, and otherwise shows passages only.' : 'No model is recommended for this computer. You can still see matching passages.')), dl);
  } else if (i === 3) {
    body.append(h('p', {}, 'You can also drag a ZIP, files or folders onto the KnowZIP window or its icon, and use Open With on a ZIP.'));
    const options = h('div', { id: 'setup-access' }); body.append(options);
    (async () => {
      const [f, c] = await Promise.all([invoke('finder_action_status').catch(() => null), invoke('cli_tool_status').catch(() => null)]);
      const toggle = (label, hint, state, cmd, id) => h('div', { class: 'field row' }, h('input', { type: 'checkbox', id, checked: state.installed, onchange: async (e) => { try { await invoke(cmd, { enabled: e.target.checked }); } catch (er) { toast(String(er), true); e.target.checked = !e.target.checked; } } }), h('label', { for: id, style: null }, label), h('div', { class: 'hint small muted' }, hint));
      if (f && f.supported) options.append(toggle('Add "Create KnowZIP" to the Finder right-click menu', 'Right-click files or folders, then Quick Actions.', f, 'finder_action_set', 'setup-finder'));
      if (c && c.supported) options.append(toggle('Add the "knowzip" command to Terminal', 'A link to this app. No administrator password needed.', c, 'cli_tool_set', 'setup-cli'));
      if (!options.children.length) options.append(h('p', { class: 'muted small' }, 'Nothing to set up on this computer. Drag and drop works everywhere.'));
    })();
  } else {
    const rows = [['Search by meaning', embOk ? 'Ready' : 'Not installed (keyword search only)'], ['Answers', haveGen ? 'Local model ready' : 'Passages only, or Ollama if running']];
    body.append(h('p', {}, 'Setup is done. Here is where things stand:'), h('dl', { class: 'facts' }, rows.flatMap(([k, v]) => [h('dt', {}, k), h('dd', {}, v)])),
      h('p', { class: 'small muted' }, 'You can change any of this in Settings and Models, and run this setup again from Settings.'),
      h('div', { class: 'row' }, h('button', { class: 'btn primary', id: 'setup-open', onclick: async () => { await finishSetup().catch(() => {}); openZip(); } }, 'Open a ZIP…'),
        h('button', { class: 'btn', id: 'setup-create', onclick: async () => { await finishSetup().catch(() => {}); startCreate([]); } }, 'Create a KnowZIP…'),
        h('button', { class: 'btn', id: 'setup-home', onclick: () => leaveSetup('home') }, 'Go to Home')));
  }
  root.append(h('div', { class: 'row spread' },
    h('button', { class: 'link', id: 'setup-skip', onclick: () => leaveSetup('home') }, i === total - 1 ? '' : 'Skip setup'),
    h('div', { class: 'row' }, i > 0 ? h('button', { class: 'btn', id: 'setup-back', onclick: back }, 'Back') : null,
      i < total - 1 ? h('button', { class: 'btn primary', id: 'setup-next', onclick: next }, i === 0 ? 'Get started' : 'Next') : null)));
  const heading = $('#h-setup'); if (heading) heading.focus({ preventScroll: true });
}

// --------------------------------------------------- dropped and opened items
/** Files arrive by drag and drop, "Open With", the Dock icon, or the command line. */
function handleIncoming(paths) {
  if (!Array.isArray(paths) || !paths.length) return;
  if (S.working) { toast('Wait for the current job to finish first.'); return; }
  if (S.screen === 'create' && S.build) {
    if (S.build.kind === 'create') addSources(paths); else toast('Drop files on the Home screen to start a new ZIP.');
    return;
  }
  if (paths.length === 1 && /\.zip$/i.test(paths[0])) { loadArchive(paths[0]); return; }
  startCreate(paths);
}

async function wireIncoming() {
  const over = (on) => document.body.classList.toggle('dragging', on);
  await listen('tauri://drag-enter', () => over(true));
  await listen('tauri://drag-leave', () => over(false));
  await listen('tauri://drag-drop', (e) => { over(false); handleIncoming(e.payload && e.payload.paths); });
  await listen('open-paths', async () => { try { handleIncoming(await invoke('take_pending_open')); } catch { /* ignore */ } });
  try { handleIncoming(await invoke('take_pending_open')); } catch { /* nothing was opened at launch */ }
}

// --------------------------------------------------------------------- boot
show('home');
(async () => {
  await wireIncoming();
  try {
    S.settings = await call('get_settings');
    // First run: show the setup, unless the app was just opened with a file to work on.
    if (!S.settings.onboarded && S.screen === 'home' && !S.archive && !S.build) { setupState.step = 0; show('setup'); }
  } catch { /* shown */ }
})();

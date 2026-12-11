// Inventory pipeline console: a thin view over `invrep serve`.
// Every number on screen comes from the engine's JSON; nothing is computed here
// except layout. Text from data is set with textContent, never parsed as HTML.

import { t, fmt, fmtMs, fmtClock, getLang, setLang } from './i18n.js';

// ---------------------------------------------------------------- DOM kit

const $ = (id) => document.getElementById(id);

function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value == null || value === false) continue;
    if (key === 'class') el.className = value;
    else if (key === 'dataset') Object.assign(el.dataset, value);
    else el.setAttribute(key, value === true ? '' : value);
  }
  for (const child of children.flat(Infinity)) {
    if (child == null || child === false) continue;
    el.append(child instanceof Node ? child : String(child));
  }
  return el;
}

function svg(tag, attrs = {}) {
  const el = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [key, value] of Object.entries(attrs)) el.setAttribute(key, value);
  return el;
}

/** Coalesce repeated calls into one per animation frame. */
function perFrame(fn) {
  let queued = false;
  return () => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      fn();
    });
  };
}

// --------------------------------------------------------------------- api

async function api(path, body) {
  let res;
  try {
    res = await fetch(
      path,
      body === undefined
        ? {}
        : { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) },
    );
  } catch {
    throw new Error(t('error.network'));
  }
  const data = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
  if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
  return data;
}

// ------------------------------------------------------------------- state

const state = {
  config: null,
  run: null,
  ranAt: null,
  error: null,
  running: false,
  runStarted: 0,
  screen: 'pipeline',
  qualityKey: null,
  quality: new Map(),
  sort: { key: null, dir: 1 },
  panelCard: null,
  panelOpener: null,
};

// Severity of each profile flag. Status colours always ship with an icon + label.
const SEVERITY = { mixed: 'critical', negative: 'critical', duplicate: 'serious', null: 'warning', outlier: 'info', empty: 'info' };
const RANK = { good: 0, info: 1, warning: 2, serious: 3, critical: 4 };
const ICON = { good: '✓', info: 'i', warning: '!', serious: '!', critical: '✕' };
const TYPES = ['int', 'float', 'text', 'null'];

function worst(flags = []) {
  let result = 'good';
  for (const f of flags) {
    const sev = SEVERITY[f.kind];
    if (sev !== 'info' && RANK[sev] > RANK[result]) result = sev;
  }
  return result;
}

const sevIcon = (sev) => h('span', { class: 'sev-icon', 'aria-hidden': 'true' }, ICON[sev]);

function issueChip(flag, table) {
  const sev = SEVERITY[flag.kind];
  return h(
    'button',
    {
      type: 'button',
      class: `chip sev-${sev}`,
      dataset: { issue: flag.kind, column: flag.column ?? '', table },
      'data-tip': t(`help.${flag.kind}`),
      'aria-description': t(`help.${flag.kind}`),
    },
    sevIcon(sev),
    h('span', {}, t(`issue.${flag.kind}`)),
    h('span', { class: 'chip-count' }, fmt(flag.count)),
  );
}

// ------------------------------------------------------------- top bar

function applyStatic() {
  document.querySelectorAll('[data-i18n]').forEach((el) => {
    el.textContent = t(el.dataset.i18n);
  });
  document.querySelectorAll('[data-i18n-aria]').forEach((el) => {
    el.setAttribute('aria-label', t(el.dataset.i18nAria));
  });
  document.title = t('app.title');
  document.querySelectorAll('.lang button').forEach((b) => {
    b.setAttribute('aria-pressed', String(b.dataset.lang === getLang()));
  });
  $('pipeline-lead').textContent = t('pipeline.lead', {
    config: state.config?.config ?? 'data/config/pipeline.json',
  });
}

function renderStatus() {
  const btn = $('btn-run');
  btn.classList.toggle('is-running', state.running);
  btn.disabled = state.running || !state.config;
  btn.querySelector('.btn-label').textContent = t(state.running ? 'action.running' : 'action.run');
  const status = $('run-status');
  status.setAttribute('aria-busy', String(state.running));
  if (state.running) {
    status.textContent = t('status.running', { time: fmtMs(performance.now() - state.runStarted) });
  } else if (state.ranAt && state.run) {
    status.textContent = t('status.ranAt', { clock: fmtClock(state.ranAt), time: fmtMs(state.run.elapsed_ms) });
  } else {
    status.textContent = t('status.never');
  }
  $('btn-save').disabled = !state.run || state.running;
}

function renderError() {
  const box = $('pipe-error');
  if (!state.error) {
    box.hidden = true;
    return;
  }
  box.replaceChildren(
    h('span', { class: 'sev sev-critical' }, sevIcon('critical')),
    h('div', {}, h('strong', {}, t('error.title')), h('pre', {}, state.error)),
  );
  box.hidden = false;
}

function toast(text) {
  const el = $('toast');
  el.textContent = text;
  el.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => {
    el.hidden = true;
  }, 2800);
}

// ------------------------------------------------------------ run pipeline

function renderSources() {
  const list = $('source-list');
  list.replaceChildren(
    ...state.config.sources.map((s) =>
      h(
        'label',
        { class: 'check' },
        h('input', { type: 'checkbox', value: String(s.index), checked: true }),
        h('span', {}, s.name),
        h('small', { class: 'mono' }, s.format.toUpperCase()),
      ),
    ),
  );
}

const selectedSources = () =>
  [...document.querySelectorAll('#source-list input:checked')].map((i) => Number(i.value));

async function runPipeline() {
  if (state.running || !state.config) return;
  const sources = selectedSources();
  if (!sources.length) {
    state.error = t('pipeline.pickOne');
    renderError();
    return;
  }
  state.running = true;
  state.runStarted = performance.now();
  state.error = null;
  renderError();
  renderStatus();
  const ticker = setInterval(renderStatus, 100);
  try {
    state.run = await api('/api/run', { sources, dedup: $('opt-dedup').checked });
    state.ranAt = new Date();
    state.quality.clear();
  } catch (e) {
    state.error = e.message;
  } finally {
    clearInterval(ticker);
    state.running = false;
  }
  renderStatus();
  renderError();
  renderPipeline();
  if (state.screen === 'quality') showQuality(state.qualityKey);
  if (!$('panel').hidden) renderPanel();
}

async function saveOutputs() {
  try {
    const result = await api('/api/save', {});
    toast(t('status.saved', { files: result.saved.join(', ') }));
  } catch (e) {
    state.error = e.message;
    renderError();
  }
}

// ------------------------------------------------------------ pipeline view

function tile(label, value, sub, extra = {}) {
  const tag = extra.dataset ? 'button' : 'div';
  return h(
    tag,
    { class: 'tile', type: tag === 'button' ? 'button' : null, ...extra },
    h('div', { class: 'tile-label' }, label),
    h('div', { class: 'tile-value' }, value),
    sub && h('div', { class: 'tile-sub' }, sub),
  );
}

function renderPipeline() {
  const run = state.run;
  const tiles = $('pipe-tiles');
  if (!run) {
    tiles.replaceChildren();
  } else {
    const issues = run.sources.reduce((sum, s) => sum + s.profile.issues, 0);
    const sev = worst(run.sources.flatMap((s) => s.profile.flags));
    tiles.replaceChildren(
      tile(t('tile.time'), fmtMs(run.elapsed_ms)),
      tile(t('tile.rows'), `${fmt(run.merge.rows_in)} → ${fmt(run.merge.rows_out)}`, t('unit.sources', { n: run.sources.length })),
      tile(t('tile.removed'), fmt(run.merge.removed), run.merge.dedup ? null : t('card.dedupOff')),
      tile(
        t('tile.issues'),
        h('span', { class: `sev sev-${sev}` }, sevIcon(sev), h('span', {}, fmt(issues))),
        issues ? null : t('card.noIssues'),
      ),
      tile(t('tile.facts'), fmt(run.facts.count)),
    );
  }
  renderFlow();
}

function card({ id, step, title, metric, sub, ms, foot, waiting }) {
  return h(
    'button',
    {
      type: 'button',
      class: `card${waiting ? ' waiting' : ''}${state.panelCard === id ? ' selected' : ''}`,
      dataset: { card: id },
      'aria-disabled': waiting ? 'true' : null,
    },
    h('span', { class: 'card-step' }, t(`step.${step}`)),
    title && h('span', { class: 'card-title', title }, title),
    waiting
      ? [h('span', { class: 'skeleton w60' }), h('span', { class: 'skeleton w40' })]
      : [metric, sub && h('span', { class: 'card-sub', title: sub }, sub)],
    h('span', { class: 'card-foot' }, foot ?? h('span'), ms == null ? null : h('span', { class: 'card-ms' }, fmtMs(ms))),
  );
}

const metric = (text, sev) =>
  sev
    ? h('span', { class: `card-metric sev sev-${sev}` }, sevIcon(sev), h('span', {}, text))
    : h('span', { class: 'card-metric' }, text);

function unitSummary(mapping) {
  const units = Object.entries(mapping.unit_map ?? {}).filter(([, factor]) => factor !== 1);
  return units.length ? t('card.units', { list: units.map(([u, f]) => `${u}×${fmt(f)}`).join(', ') }) : '';
}

function laneCards(src) {
  const waiting = !src.ingest;
  const key = src.key ?? String(src.index);
  const fileCard = card({
    id: `${key}:file`,
    step: 'file',
    title: src.name,
    metric: h('span', { class: 'card-sub mono', title: src.file }, src.file),
    foot: h('span', { class: 'fmt-badge' }, src.format),
  });
  if (waiting) {
    return [fileCard, ...['ingest', 'profile', 'normalize'].map((step) => card({ id: `${key}:${step}`, step, waiting: true }))];
  }
  const p = src.profile;
  const sev = worst(p.flags);
  const mapping = src.normalize.mapping;
  const mapped = t('card.mapped', { n: Object.keys(mapping.columns).length });
  const units = unitSummary(mapping);
  return [
    fileCard,
    card({
      id: `${key}:ingest`,
      step: 'ingest',
      metric: metric(t('unit.rows', { n: src.ingest.rows })),
      sub: t('unit.columns', { n: src.ingest.columns }),
      ms: src.ingest.ms,
    }),
    card({
      id: `${key}:profile`,
      step: 'profile',
      metric: metric(p.issues ? t('unit.issues', { n: p.issues }) : t('card.noIssues'), sev),
      sub: p.outliers ? t('unit.outliers', { n: p.outliers }) : null,
      ms: p.ms,
    }),
    card({
      id: `${key}:normalize`,
      step: 'normalize',
      metric: metric(t('unit.rows', { n: src.normalize.rows })),
      sub: units ? `${mapped} · ${units}` : mapped,
      ms: src.normalize.ms,
    }),
  ];
}

function mergeCard(run) {
  if (!run) return card({ id: 'merge', step: 'merge', waiting: true });
  const m = run.merge;
  return card({
    id: 'merge',
    step: 'merge',
    title: `${fmt(m.rows_in)} → ${fmt(m.rows_out)}`,
    metric: metric(t('unit.rows', { n: m.rows_out })),
    sub: m.dedup ? t('card.removed', { n: m.removed }) : t('card.dedupOff'),
    ms: m.ms,
  });
}

function factsCard(run) {
  if (!run) return card({ id: 'facts', step: 'facts', waiting: true });
  const f = run.facts;
  const lead = f.headline[0];
  return card({
    id: 'facts',
    step: 'facts',
    title: f.plan ? t('card.withPlan') : t('card.noPlan'),
    metric: metric(t('unit.facts', { n: f.count })),
    sub: lead ? `${fmt(lead.value)} · ${lead.label}` : null,
    ms: f.ms,
  });
}

function place(el, row, column, span = 1) {
  el.style.gridRow = `${row} / span ${span}`;
  el.style.gridColumn = String(column);
  if (span > 1) el.classList.add('joined');
  return el;
}

function renderFlow() {
  const flow = $('flow');
  const run = state.run;
  const lanes = run ? run.sources : state.config?.sources ?? [];
  const cards = [];
  lanes.forEach((src, i) => {
    laneCards(src).forEach((el, column) => cards.push(place(el, i + 1, column + 1)));
  });
  const span = Math.max(1, lanes.length);
  cards.push(place(mergeCard(run), 1, 5, span), place(factsCard(run), 1, 6, span));
  flow.replaceChildren($('flow-lines'), ...cards);
  scheduleLines();
}

/** Connectors between cards, measured after layout so they follow any width. */
function drawLines() {
  const flow = $('flow');
  const lines = $('flow-lines');
  const box = flow.getBoundingClientRect();
  if (!box.width) return;
  const edge = (id) => {
    const el = flow.querySelector(`[data-card="${CSS.escape(id)}"]`);
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return { left: r.left - box.left, right: r.right - box.left, mid: r.top - box.top + r.height / 2 };
  };
  const paths = [];
  const link = (from, to) => {
    const a = edge(from);
    const b = edge(to);
    if (!a || !b) return;
    const x1 = a.right + 2;
    const x2 = b.left - 4;
    const bend = (x2 - x1) / 2;
    paths.push(`M${x1},${a.mid} C${x1 + bend},${a.mid} ${x2 - bend},${b.mid} ${x2},${b.mid}`);
  };
  flow.querySelectorAll('[data-card$=":file"]').forEach((el) => {
    const key = el.dataset.card.slice(0, -':file'.length);
    ['file', 'ingest', 'profile', 'normalize'].reduce((prev, step) => {
      if (prev) link(`${key}:${prev}`, `${key}:${step}`);
      return step;
    }, null);
    link(`${key}:normalize`, 'merge');
  });
  link('merge', 'facts');

  lines.setAttribute('width', box.width);
  lines.setAttribute('height', box.height);
  const marker = svg('marker', { id: 'arrow', viewBox: '0 0 8 8', refX: '6', refY: '4', markerWidth: '7', markerHeight: '7', orient: 'auto' });
  marker.append(svg('path', { d: 'M0,0 L8,4 L0,8 z', class: 'arrow' }));
  const defs = svg('defs');
  defs.append(marker);
  lines.replaceChildren(defs, ...paths.map((d) => svg('path', { d, 'marker-end': 'url(#arrow)' })));
}
const scheduleLines = perFrame(drawLines);

// ------------------------------------------------------------- side panel

function openPanel(id, opener) {
  state.panelCard = id;
  state.panelOpener = opener;
  $('panel').hidden = false;
  document.querySelectorAll('.card.selected').forEach((c) => c.classList.remove('selected'));
  opener?.classList.add('selected');
  renderPanel();
  $('panel-title').focus();
}

function closePanel() {
  $('panel').hidden = true;
  document.querySelectorAll('.card.selected').forEach((c) => c.classList.remove('selected'));
  state.panelCard = null;
  state.panelOpener?.focus();
}

const kv = (pairs) => h('dl', { class: 'kv' }, pairs.map(([k, v]) => [h('dt', {}, k), h('dd', {}, v)]));

function miniTable(headers, rows) {
  return h(
    'table',
    { class: 'mini' },
    h('thead', {}, h('tr', {}, headers.map((x) => h('th', {}, x)))),
    h('tbody', {}, rows.map((cells) => h('tr', {}, cells.map((c) => (c instanceof Node && c.tagName === 'TD' ? c : h('td', {}, c)))))),
  );
}

async function ensureQuality(key) {
  if (!state.quality.has(key)) state.quality.set(key, await api(`/api/quality?table=${encodeURIComponent(key)}`));
  return state.quality.get(key);
}

async function renderPanel() {
  const run = state.run;
  const id = state.panelCard;
  if (!run || !id) return;
  const [key, step] = id.includes(':') ? id.split(':') : [null, id];
  const src = key == null ? null : run.sources.find((s) => s.key === key);
  if (key != null && !src) {
    closePanel();
    return;
  }
  $('panel-kicker').textContent = t(`step.${step}`);
  $('panel-title').textContent = src ? src.name : step === 'merge' ? t('table.canonical') : t('step.facts');
  const body = $('panel-body');
  const openQuality = (tableKey) =>
    h('p', {}, h('a', { class: 'btn link', href: `#quality/${tableKey}` }, `${t('action.openQuality')} →`));

  if (step === 'file') {
    body.replaceChildren(
      kv([
        [t('panel.file'), h('code', {}, src.file)],
        [t('panel.format'), src.format.toUpperCase()],
        [t('panel.map'), h('code', {}, src.map)],
      ]),
      openQuality(key),
    );
  } else if (step === 'ingest') {
    body.replaceChildren(
      kv([
        [t('quality.rows'), fmt(src.ingest.rows)],
        [t('quality.columns'), fmt(src.ingest.columns)],
      ]),
      h('p', { class: 'muted' }, t('drawer.loading')),
    );
    try {
      const q = await ensureQuality(key);
      if (state.panelCard !== id) return;
      body.replaceChildren(
        kv([
          [t('quality.rows'), fmt(q.rows)],
          [t('quality.columns'), fmt(q.columns)],
        ]),
        h('h3', {}, t('panel.columns')),
        miniTable(
          [t('col.name'), t('panel.type'), t('panel.sample')],
          q.column_quality.map((c) => [
            h('td', { class: 'col-name' }, c.name),
            c.inferred_type,
            h('td', { class: 'muted' }, (c.sample ?? []).map((v) => String(v)).join(', ')),
          ]),
        ),
      );
    } catch (e) {
      body.append(h('p', {}, e.message));
    }
  } else if (step === 'profile') {
    const flags = src.profile.flags;
    body.replaceChildren(
      h('h3', {}, t('panel.flags')),
      flags.length
        ? h(
            'ul',
            { class: 'flag-list' },
            flags.map((f) =>
              h(
                'li',
                {},
                issueChip(f, key),
                h('span', { class: 'col-name' }, f.column ?? ''),
                h('span', { class: 'flag-help' }, t(`help.${f.kind}`)),
              ),
            ),
          )
        : h('p', { class: `sev sev-good` }, sevIcon('good'), h('span', {}, t('panel.noFlags'))),
      openQuality(key),
    );
  } else if (step === 'normalize') {
    const m = src.normalize.mapping;
    const parts = [
      h('h3', {}, t('panel.mapping')),
      miniTable(
        [t('panel.from'), t('panel.to')],
        Object.entries(m.columns).map(([from, to]) => [h('td', { class: 'col-name' }, from), h('td', { class: 'col-name' }, to)]),
      ),
    ];
    if (m.unit_column) {
      parts.push(
        h('h3', {}, t('panel.units')),
        h('p', { class: 'muted' }, t('panel.unitColumn', { col: m.unit_column })),
        miniTable(
          [t('panel.unit'), t('panel.factor')],
          Object.entries(m.unit_map).map(([u, f]) => [h('td', { class: 'mono' }, u), h('td', { class: 'num' }, `× ${fmt(f)}`)]),
        ),
      );
    }
    if (Object.keys(m.category_map ?? {}).length) {
      parts.push(
        h('h3', {}, t('panel.categories')),
        miniTable([t('panel.raw'), t('panel.label')], Object.entries(m.category_map).map(([raw, label]) => [raw, label])),
      );
    }
    if (Object.keys(m.constants ?? {}).length) {
      parts.push(
        h('h3', {}, t('panel.constants')),
        miniTable([t('panel.to'), t('panel.value')], Object.entries(m.constants).map(([col, v]) => [h('td', { class: 'col-name' }, col), v])),
      );
    }
    body.replaceChildren(...parts);
  } else if (step === 'merge') {
    const mg = run.merge;
    body.replaceChildren(
      h('p', {}, t('panel.mergeNote', { rowsIn: mg.rows_in, sources: t('unit.sources', { n: run.sources.length }), rowsOut: mg.rows_out })),
      h('p', {}, mg.dedup ? t('panel.dedupOn', { n: mg.removed }) : t('panel.dedupOff')),
      h('h3', {}, t('panel.perSource')),
      miniTable(
        [t('step.file'), t('quality.rows')],
        run.sources.map((s) => [s.name, h('td', { class: 'num' }, fmt(s.normalize.rows))]),
      ),
      openQuality('canonical'),
    );
  } else if (step === 'facts') {
    const f = run.facts;
    body.replaceChildren(
      h('h3', {}, t('panel.headline')),
      miniTable(
        [t('panel.figure'), t('panel.value'), t('panel.formula')],
        f.headline.map((x) => [
          x.label,
          h('td', { class: 'num' }, fmt(x.value), x.unit ? h('span', { class: 'muted' }, ` ${x.unit}`) : null),
          h('td', { class: 'mono muted' }, x.formula),
        ]),
      ),
      h('p', {}, f.plan ? t('panel.plan', { file: f.plan }) : t('panel.noPlan')),
      h('p', { class: 'muted' }, t('panel.factsNote', { n: f.count })),
    );
  }
}

// ------------------------------------------------------- data quality view

function qualityTables(run) {
  return [
    ...run.sources.map((s) => ({ key: s.key, name: s.name, flags: s.profile.flags })),
    { key: 'canonical', name: t('table.canonical'), flags: null },
  ];
}

async function showQuality(requested) {
  const run = state.run;
  const tabs = $('quality-tabs');
  const body = $('quality-body');
  if (requested) state.qualityKey = requested; // kept for a link opened before the first run
  if (!run) {
    tabs.replaceChildren();
    $('btn-all-rows').hidden = true;
    body.replaceChildren(h('div', { class: 'empty-state' }, t('quality.empty')));
    return;
  }
  const tables = qualityTables(run);
  const key = tables.some((x) => x.key === requested) ? requested : tables[0].key;
  state.qualityKey = key;
  tabs.replaceChildren(
    ...tables.map((x) => {
      const sev = x.flags ? worst(x.flags) : null;
      return h(
        'button',
        {
          type: 'button',
          class: 'tab',
          role: 'tab',
          id: `tab-${x.key}`,
          'aria-selected': String(x.key === key),
          tabindex: x.key === key ? '0' : '-1',
          dataset: { tab: x.key },
        },
        sev && h('span', { class: `sev sev-${sev}` }, sevIcon(sev)),
        x.name,
      );
    }),
  );
  body.setAttribute('aria-labelledby', `tab-${key}`);
  $('btn-all-rows').hidden = false;
  $('btn-all-rows').dataset.table = key;
  if (!state.quality.has(key)) body.replaceChildren(h('p', { class: 'muted' }, t('drawer.loading')));
  try {
    const q = await ensureQuality(key);
    if (state.qualityKey === key && state.screen === 'quality') renderQualityBody(q);
  } catch (e) {
    body.replaceChildren(h('div', { class: 'alert', role: 'alert' }, h('pre', {}, e.message)));
  }
}

function typeMix(col, rows) {
  const counts = { ...col.type_counts, null: col.null_count };
  const present = TYPES.filter((k) => counts[k] > 0);
  const main = present.reduce((a, b) => (counts[b] > counts[a] ? b : a), present[0] ?? 'null');
  const minor = present.filter((k) => k !== main).map((k) => ` · ${fmt(counts[k])} ${t(`type.${k}`)}`).join('');
  const bar = h('span', { class: 'typebar', 'aria-hidden': 'true' });
  for (const k of present) {
    const seg = h('span', { class: `t-${k}` });
    seg.style.flex = `${counts[k] / Math.max(rows, 1)} 1 0`;
    bar.append(seg);
  }
  const tip = t('type.tip', { col: col.name, int: counts.int, float: counts.float, text: counts.text, null: counts.null });
  return h('span', { class: 'typemix', 'data-tip': tip, 'aria-label': tip }, bar, h('span', { class: 'typelabel' }, t(`type.${main}`) + minor));
}

const SORTERS = {
  name: (c) => c.name.toLowerCase(),
  nulls: (c) => c.null_count,
  distinct: (c) => c.distinct,
  issues: (c) => c.flagRank * 1e9 + c.flagCount,
};

function renderQualityBody(q) {
  const key = q.key;
  const byColumn = new Map();
  for (const f of q.flags) {
    if (f.column == null) continue;
    if (!byColumn.has(f.column)) byColumn.set(f.column, []);
    byColumn.get(f.column).push(f);
  }
  const columns = q.column_quality.map((c, index) => {
    const flags = byColumn.get(c.name) ?? [];
    const counted = flags.filter((f) => f.kind !== 'empty');
    return {
      ...c,
      index,
      flags,
      flagRank: Math.max(0, ...counted.map((f) => RANK[SEVERITY[f.kind]])),
      flagCount: counted.reduce((s, f) => s + f.count, 0),
    };
  });
  const { key: sortKey, dir } = state.sort;
  if (sortKey) {
    const get = SORTERS[sortKey];
    columns.sort((a, b) => {
      const x = get(a);
      const y = get(b);
      return (x < y ? -1 : x > y ? 1 : a.index - b.index) * dir;
    });
  }
  const flagged = columns.filter((c) => c.flags.some((f) => !['outlier', 'empty'].includes(f.kind))).length;
  const sensitive = new Set(q.sensitive);
  const dupTile =
    q.duplicate_rows > 0
      ? tile(t('quality.dups'), h('span', { class: 'sev sev-serious' }, sevIcon('serious'), h('span', {}, fmt(q.duplicate_rows))), null, {
          dataset: { issue: 'duplicate', table: key, column: '' },
        })
      : tile(t('quality.dups'), '0');

  const header = (label, sort, numeric) => {
    const th = h('th', { class: numeric ? 'num' : null, scope: 'col' });
    if (!sort) {
      th.textContent = label;
      return th;
    }
    if (state.sort.key === sort) th.setAttribute('aria-sort', state.sort.dir > 0 ? 'ascending' : 'descending');
    th.append(h('button', { type: 'button', class: 'sort-btn', dataset: { sort }, 'aria-label': t('sort.hint', { col: label }) }, label));
    return th;
  };
  const stat = (c, k) => h('td', { class: 'num' }, c.numeric_summary ? fmt(c.numeric_summary[k]) : '—');

  const table = h(
    'table',
    {},
    h(
      'thead',
      {},
      h(
        'tr',
        {},
        header(t('col.name'), 'name'),
        header(t('col.types')),
        header(t('col.nulls'), 'nulls', true),
        header(t('col.distinct'), 'distinct', true),
        header(t('col.issues'), 'issues'),
        header(t('col.min'), null, true),
        header(t('col.mean'), null, true),
        header(t('col.max'), null, true),
      ),
    ),
    h(
      'tbody',
      {},
      columns.map((c) =>
        h(
          'tr',
          {},
          h(
            'td',
            {},
            h('span', { class: 'col-name' }, c.name),
            sensitive.has(c.name) &&
              h('span', { class: 'badge-sensitive', 'data-tip': t('help.sensitive'), 'aria-description': t('help.sensitive') }, '● ', t('badge.sensitive')),
          ),
          h('td', {}, typeMix(c, q.rows)),
          h('td', { class: 'num' }, fmt(c.null_count), c.null_count ? h('span', { class: 'muted' }, ` (${fmt(c.null_pct, 1)}%)`) : null),
          h('td', { class: 'num' }, fmt(c.distinct)),
          h('td', {}, h('div', { class: 'chips' }, c.flags.map((f) => issueChip(f, key)))),
          stat(c, 'min'),
          stat(c, 'mean'),
          stat(c, 'max'),
        ),
      ),
    ),
  );

  const legend = h(
    'div',
    { class: 'legend' },
    h('span', {}, `${t('quality.legend')}:`),
    TYPES.map((k) => h('span', { class: 'legend-key' }, h('span', { class: `swatch t-${k}` }), t(`type.${k}`))),
  );

  $('quality-body').replaceChildren(
    h(
      'div',
      { class: 'tiles' },
      tile(t('quality.rows'), fmt(q.rows)),
      tile(t('quality.columns'), fmt(q.columns)),
      dupTile,
      tile(t('quality.flagged'), fmt(flagged)),
    ),
    legend,
    h('div', { class: 'table-wrap' }, table),
  );
}

// --------------------------------------------- rows drawer (virtual table)

const ROW_H = 34;
const PAGE = 200;
const drawer = { id: 0, table: null, issue: null, column: null, name: '', total: 0, columns: [], sensitive: [], csv: false, pages: new Map(), pending: new Set(), opener: null };

async function openDrawer({ table, issue, column }, opener) {
  Object.assign(drawer, {
    id: drawer.id + 1,
    table,
    issue,
    column: column || null,
    name: '',
    total: 0,
    columns: [],
    sensitive: [],
    csv: false,
    pages: new Map(),
    pending: new Set(),
    opener,
  });
  $('opt-reveal').checked = false;
  $('drawer').hidden = false;
  $('drawer-backdrop').hidden = false;
  $('vt').scrollTop = 0;
  $('vt-head').replaceChildren();
  $('vt-body').replaceChildren(h('div', { class: 'vt-note' }, t('drawer.loading')));
  renderDrawerHead();
  $('drawer-title').focus();
  if (await fetchPage(0)) {
    renderDrawerHead();
    renderRows();
  }
}

function closeDrawer() {
  $('drawer').hidden = true;
  $('drawer-backdrop').hidden = true;
  drawer.id += 1; // drop late pages
  drawer.opener?.focus();
}

async function fetchPage(page) {
  if (drawer.pages.has(page) || drawer.pending.has(page)) return false;
  const id = drawer.id;
  drawer.pending.add(page);
  const query = new URLSearchParams({ table: drawer.table, issue: drawer.issue, offset: page * PAGE, limit: PAGE });
  if (drawer.column) query.set('column', drawer.column);
  try {
    const data = await api(`/api/rows?${query}`);
    if (id !== drawer.id) return false;
    Object.assign(drawer, { total: data.total, columns: data.columns, sensitive: data.sensitive, name: data.name });
    if (data.rows.length) drawer.csv = data.rows[0].line != null;
    drawer.pages.set(page, data.rows);
    return true;
  } catch (e) {
    if (id === drawer.id) $('vt-body').replaceChildren(h('div', { class: 'vt-note' }, e.message));
    return false;
  } finally {
    drawer.pending.delete(page);
  }
}

function renderDrawerHead() {
  const issueLabel = drawer.issue === 'all' ? t('drawer.all') : t(`issue.${drawer.issue}`);
  $('drawer-title').textContent = drawer.column ? `${issueLabel} · ${drawer.column}` : issueLabel;
  $('drawer-sub').textContent = drawer.name ? t('drawer.count', { n: drawer.total, table: drawer.name }) : t('drawer.loading');
  $('drawer-help').textContent = drawer.issue === 'all' ? '' : t(`help.${drawer.issue}`);
  $('reveal-wrap').hidden = !drawer.sensitive.length;

  const meta = [t('drawer.row')];
  if (drawer.csv) meta.push(t('drawer.line'));
  if (drawer.issue === 'duplicate') meta.push(t('drawer.sameAs'));
  const vt = $('vt');
  vt.style.setProperty('--vt-cols', `repeat(${meta.length}, 84px) repeat(${drawer.columns.length}, minmax(120px, 1fr))`);
  vt.style.setProperty('--vt-width', `${meta.length * 84 + drawer.columns.length * 120}px`);
  vt.setAttribute('aria-label', $('drawer-title').textContent);
  $('vt-head').replaceChildren(
    ...meta.map((m) => h('div', { role: 'columnheader' }, m)),
    ...drawer.columns.map((c) =>
      h('div', { role: 'columnheader', class: c === drawer.column ? 'hl' : null, title: c }, c, drawer.sensitive.includes(c) ? ' ●' : ''),
    ),
  );
}

function renderRows() {
  const vt = $('vt');
  const body = $('vt-body');
  if (!drawer.total) {
    body.style.height = 'auto';
    body.replaceChildren(h('div', { class: 'vt-note' }, t('drawer.none')));
    return;
  }
  body.style.height = `${drawer.total * ROW_H}px`;
  const top = Math.max(0, vt.scrollTop - ROW_H);
  const first = Math.max(0, Math.floor(top / ROW_H) - 8);
  const last = Math.min(drawer.total, Math.ceil((top + vt.clientHeight) / ROW_H) + 8);
  for (let p = Math.floor(first / PAGE); p <= Math.floor((last - 1) / PAGE); p += 1) {
    if (!drawer.pages.has(p)) fetchPage(p).then((ok) => ok && scheduleRows());
  }
  const reveal = $('opt-reveal').checked;
  const hidden = new Set(reveal ? [] : drawer.sensitive);
  const highlight = drawer.columns.indexOf(drawer.column);
  const frag = document.createDocumentFragment();
  for (let i = first; i < last; i += 1) {
    const row = drawer.pages.get(Math.floor(i / PAGE))?.[i % PAGE];
    const el = h('div', { class: 'vt-row', role: 'row', 'aria-rowindex': String(i + 2) });
    el.style.transform = `translateY(${i * ROW_H}px)`;
    if (!row) {
      el.append(h('div', { class: 'meta' }, '…'));
    } else {
      el.append(h('div', { class: 'meta' }, fmt(row.row, 0)));
      if (drawer.csv) el.append(h('div', { class: 'meta' }, row.line == null ? '' : fmt(row.line, 0)));
      if (drawer.issue === 'duplicate') el.append(h('div', { class: 'meta' }, row.same_as == null ? '' : fmt(row.same_as, 0)));
      row.values.forEach((v, c) => {
        const name = drawer.columns[c];
        let cell;
        if (hidden.has(name)) cell = h('div', { class: 'masked', title: t('drawer.hidden') }, '•••');
        else if (v === null) cell = h('div', { class: 'null', title: t('type.null') }, '∅');
        else cell = h('div', { title: String(v) }, String(v));
        if (c === highlight) cell.classList.add('hl');
        el.append(cell);
      });
    }
    for (const cell of el.children) cell.setAttribute('role', 'cell');
    frag.append(el);
  }
  body.replaceChildren(frag);
}
const scheduleRows = perFrame(renderRows);

// ---------------------------------------------------------------- tooltip

function bindTooltip() {
  const tip = $('tooltip');
  const show = (el) => {
    tip.textContent = el.dataset.tip;
    tip.hidden = false;
    const r = el.getBoundingClientRect();
    const box = tip.getBoundingClientRect();
    const x = Math.min(Math.max(8, r.left + r.width / 2 - box.width / 2), innerWidth - box.width - 8);
    const y = r.top - box.height - 8 < 8 ? r.bottom + 8 : r.top - box.height - 8;
    tip.style.left = `${x}px`;
    tip.style.top = `${y}px`;
  };
  const track = (e) => {
    const el = e.target.closest?.('[data-tip]');
    if (el) show(el);
    else hideTooltip();
  };
  document.addEventListener('pointerover', track);
  document.addEventListener('focusin', track);
  document.addEventListener('focusout', hideTooltip);
  document.addEventListener('pointerdown', hideTooltip);
  document.addEventListener('scroll', hideTooltip, true);
}

function hideTooltip() {
  $('tooltip').hidden = true;
}

// ---------------------------------------------------------------- routing

function route() {
  hideTooltip();
  const [screen, key] = location.hash.slice(1).split('/');
  state.screen = screen === 'quality' ? 'quality' : 'pipeline';
  $('screen-pipeline').hidden = state.screen !== 'pipeline';
  $('screen-quality').hidden = state.screen !== 'quality';
  document.querySelectorAll('.sidenav a').forEach((a) => {
    if (a.dataset.screen === state.screen) a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
  });
  if (!$('panel').hidden && state.screen !== 'pipeline') closePanel();
  if (state.screen === 'quality') showQuality(key ? decodeURIComponent(key) : state.qualityKey);
  else scheduleLines();
}

function renderAll() {
  hideTooltip();
  applyStatic();
  renderStatus();
  renderError();
  renderPipeline();
  if (state.screen === 'quality') showQuality(state.qualityKey);
  if (!$('panel').hidden) renderPanel();
  if (!$('drawer').hidden && drawer.name) {
    renderDrawerHead();
    renderRows();
  }
}

// ----------------------------------------------------------------- events

function bindEvents() {
  $('btn-run').addEventListener('click', runPipeline);
  $('btn-save').addEventListener('click', saveOutputs);
  $('panel-close').addEventListener('click', closePanel);
  $('drawer-close').addEventListener('click', closeDrawer);
  $('drawer-backdrop').addEventListener('click', closeDrawer);
  $('opt-reveal').addEventListener('change', renderRows);
  $('vt').addEventListener('scroll', scheduleRows, { passive: true });
  $('controls').addEventListener('submit', (e) => e.preventDefault());
  window.addEventListener('hashchange', route);
  new ResizeObserver(scheduleLines).observe($('flow'));
  window.addEventListener('resize', scheduleRows);

  document.querySelectorAll('.lang button').forEach((b) =>
    b.addEventListener('click', () => {
      setLang(b.dataset.lang);
      renderAll();
    }),
  );

  $('flow').addEventListener('click', (e) => {
    const el = e.target.closest('[data-card]');
    if (el && !el.classList.contains('waiting')) openPanel(el.dataset.card, el);
  });

  $('quality-tabs').addEventListener('click', (e) => {
    const tab = e.target.closest('[data-tab]');
    if (tab) location.hash = `#quality/${encodeURIComponent(tab.dataset.tab)}`;
  });
  $('quality-tabs').addEventListener('keydown', (e) => {
    if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
    const tabs = [...$('quality-tabs').querySelectorAll('[role="tab"]')];
    const at = tabs.indexOf(document.activeElement);
    const next = tabs[(at + (e.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length];
    next.focus();
    next.click();
  });

  $('quality-body').addEventListener('click', (e) => {
    const sort = e.target.closest('[data-sort]');
    if (!sort) return;
    const key = sort.dataset.sort;
    state.sort = state.sort.key === key ? { key, dir: -state.sort.dir } : { key, dir: key === 'name' ? 1 : -1 };
    renderQualityBody(state.quality.get(state.qualityKey));
    document.querySelector(`[data-sort="${key}"]`)?.focus();
  });

  // Any element carrying data-issue opens the rows behind it.
  document.addEventListener('click', (e) => {
    const el = e.target.closest('[data-issue]');
    if (el) openDrawer({ table: el.dataset.table, issue: el.dataset.issue, column: el.dataset.column }, el);
  });
  $('btn-all-rows').addEventListener('click', (e) =>
    openDrawer({ table: e.currentTarget.dataset.table, issue: 'all', column: '' }, e.currentTarget),
  );

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!$('drawer').hidden) closeDrawer();
      else if (!$('panel').hidden) closePanel();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey || !$('drawer').hidden) return;
    const target = e.target;
    if (['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName) || target.isContentEditable) return;
    if (e.key === 'r' || e.key === 'R') {
      e.preventDefault();
      runPipeline();
    } else if (e.key === '1') {
      location.hash = '#pipeline';
    } else if (e.key === '2') {
      location.hash = state.qualityKey ? `#quality/${state.qualityKey}` : '#quality';
    }
  });
}

// ------------------------------------------------------------------- start

async function start() {
  setLang(getLang());
  applyStatic();
  bindEvents();
  bindTooltip();
  route();
  renderStatus();
  renderPipeline();
  try {
    state.config = await api('/api/config');
    renderSources();
    $('opt-dedup').checked = state.config.dedup;
    applyStatic();
    renderPipeline();
    await runPipeline();
  } catch (e) {
    state.error = e.message;
    renderError();
    renderStatus();
  }
}

start();

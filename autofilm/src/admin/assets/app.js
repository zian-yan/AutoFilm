'use strict';


const SVG_NS = 'http://www.w3.org/2000/svg';
const THEME_KEY = 'autofilm-theme';
const POLL_INTERVAL = 3000;
const TASK_LOG_POLL_INTERVAL = 500;
const TASK_LOG_TIMEOUT = 4000;
const MEDIAWARP_LOG_POLL_INTERVAL = 1000;
const BROWSE_TIMEOUT = 12000;

const state = {
  app: null,
  schema: null,
  config: null,
  version: 0,
  web: null,
  webVersion: 0,
  runtime: {},
  active: '',
  tab: '',
  dirty: false,
  saving: false,
  saveState: 'saved',
  savedBusiness: '',
  savedWeb: '',
  theme: 'dark',
  editorSnapshot: null,
  expanded: new Set(),
  pending: new Set(),
  pollTimer: null,
  pollKick: null,
};

const PLUGIN_POLL_INTERVAL = 1200;
const PLUGIN_LOG_PAGE_SIZE = 20;
const PLUGIN_DIRECTIONS = {
  lan: '公网 → 局域网',
  public: '局域网 → 公网',
};

// 插件页的一级入口：新增插件时在此登记，即可获得独立详情页。
const PLUGIN_CATALOG = [
  {
    id: 'strm-url-switch',
    title: 'Strm 地址切换',
    summary: '批量改写已生成的 .strm 文件地址，在公网域名与内部局域网地址之间切换',
    icon: 'refresh',
    pages: [
      { key: 'config', label: '配置与任务' },
      { key: 'result', label: '最近一次结果' },
    ],
  },
];

const pluginState = {
  loaded: false,
  loading: false,
  saving: false,
  version: 0,
  config: null,
  savedConfig: '',
  tasks: [],
  selected: new Set(),
  runtime: {},
  pollTimer: null,
  busy: false,
  error: '',
  view: 'list',
  pluginId: '',
  page: 'config',
};

function findPlugin(id) {
  return PLUGIN_CATALOG.find((plugin) => plugin.id === id) || null;
}


const byId = (id) => document.getElementById(id);

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

function deepClone(value) {
  return JSON.parse(JSON.stringify(value));
}

function emptyToNull(value) {
  const text = String(value == null ? '' : value).trim();
  return text === '' ? null : text;
}

function getPath(target, path) {
  return path.split('.').reduce((cursor, key) => (cursor == null ? undefined : cursor[key]), target);
}

function setPath(target, path, value) {
  const keys = path.split('.');
  let cursor = target;
  for (let i = 0; i < keys.length - 1; i += 1) {
    const key = keys[i];
    if (cursor[key] == null || typeof cursor[key] !== 'object') cursor[key] = {};
    cursor = cursor[key];
  }
  cursor[keys[keys.length - 1]] = value;
}

function fieldPath(section, index, key) {
  return index >= 0 ? `${section.key}[${index}].${key}` : `${section.key}.${key}`;
}


const ICON_PATHS = {
  play: ['M8.5 5.6v12.8L19 12z'],
  pencil: ['M4 20h4l10.4-10.4-4-4L4 16v4z', 'M14.4 5.6l4 4'],
  trash: ['M4 7h16', 'M9 7V4.6h6V7', 'M6.6 7l1 12.4h8.8l1-12.4', 'M10 11v5.4', 'M14 11v5.4'],
  plus: ['M12 5v14', 'M5 12h14'],
  bolt: ['M13.2 3 5.5 14h5l-1 7 8-11h-5l.7-7z'],
  refresh: ['M20 12a8 8 0 1 1-2.5-5.8', 'M19.6 4.2v5h-5'],
  save: ['M5 4.6h11l3.4 3.4v11.4H5z', 'M8.6 4.6v5h6v-5', 'M8.6 19.4v-5.2h6.8v5.2'],
  sun: [
    'M12 8.6a3.4 3.4 0 1 0 0 6.8 3.4 3.4 0 0 0 0-6.8z',
    'M12 3v2',
    'M12 19v2',
    'M3 12h2',
    'M19 12h2',
    'M5.6 5.6 7 7',
    'M17 17l1.4 1.4',
    'M18.4 5.6 17 7',
    'M7 17l-1.4 1.4',
  ],
  moon: ['M20 14.2A8.2 8.2 0 0 1 9.8 4a8.2 8.2 0 1 0 10.2 10.2z'],
  check: ['M5 12.5l4.5 4.5L19 7'],
  'chevron-up': ['M6 14.5l6-6 6 6'],
  'chevron-down': ['M6 9.5l6 6 6-6'],
  chevron: ['M9 6l6 6-6 6'],
  folder: ['M3.5 6.5h6.2l2 2.5h8.8v10h-17z'],
  home: ['M4 11.5 12 4.5l8 7', 'M6.5 10v9.5h11V10'],
  search: ['M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13z', 'M15.8 15.8 20 20'],
  alert: ['M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17z', 'M12 8v5', 'M12 16.3v.1'],
  'file-text': ['M7 3.5h7l4 4v13H7z', 'M14 3.5v4h4', 'M10 12h6', 'M10 15.5h6'],
  terminal: ['M4 5.5h16v13H4z', 'M7.5 10l2.5 2-2.5 2', 'M12.5 14h4'],
  close: ['M6 6l12 12', 'M18 6 6 18'],
  copy: ['M9.5 9.5h9v9h-9z', 'M5.5 15.5v-9h9'],
  logout: ['M14 4.5H5.5v15H14', 'M11.5 12h9', 'M17.5 8.5 21 12l-3.5 3.5'],
  back: ['M15 5l-7 7 7 7', 'M8 12h12'],
};

function icon(name, extraClass) {
  const svg = document.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('class', extraClass ? `icon ${extraClass}` : 'icon');
  svg.setAttribute('aria-hidden', 'true');
  for (const d of ICON_PATHS[name] || []) {
    const path = document.createElementNS(SVG_NS, 'path');
    path.setAttribute('d', d);
    svg.appendChild(path);
  }
  return svg;
}

function button(className, label, iconName, onClick) {
  const node = element('button', className);
  node.type = 'button';
  if (iconName) node.appendChild(icon(iconName, 'icon-sm'));
  if (label) node.appendChild(document.createTextNode(label));
  if (onClick) node.addEventListener('click', onClick);
  return node;
}

function iconButton(className, iconName, title, onClick) {
  const node = button(`icon-btn ${className}`, null, iconName, onClick);
  node.title = title;
  node.setAttribute('aria-label', title);
  return node;
}


function applyTheme(theme) {
  state.theme = theme === 'light' ? 'light' : 'dark';
  document.documentElement.dataset.theme = state.theme;
  const toggle = byId('btn-theme');
  if (toggle) {
    toggle.textContent = '';
    toggle.appendChild(icon(state.theme === 'dark' ? 'sun' : 'moon'));
    toggle.title = state.theme === 'dark' ? '切换到浅色主题' : '切换到深色主题';
    toggle.setAttribute('aria-label', toggle.title);
  }
  try {
    window.localStorage.setItem(THEME_KEY, state.theme);
  } catch (err) {
  }
}

function loadTheme() {
  let forced = null;
  try {
    forced = new URLSearchParams(window.location.search).get('theme');
  } catch (err) {
    forced = null;
  }
  if (forced === 'light' || forced === 'dark') {
    applyTheme(forced);
    return;
  }

  let saved = null;
  try {
    saved = window.localStorage.getItem(THEME_KEY);
  } catch (err) {
    saved = null;
  }
  if (saved) {
    applyTheme(saved);
    return;
  }
  const light = window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches;
  applyTheme(light ? 'light' : 'dark');
}

function toggleTheme() {
  applyTheme(state.theme === 'dark' ? 'light' : 'dark');
}


async function logout() {
  stopPolling();
  try {
    await fetch('/api/logout', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
      body: '{}',
    });
  } catch (err) {
  }
  window.location.replace('/login');
}


function allSections() {
  const sections = Array.isArray(state.schema.sections) ? state.schema.sections.slice() : [];
  if (state.schema.web_section) sections.push(state.schema.web_section);
  return sections;
}

function businessSections() {
  return allSections().filter((section) => !section.detached);
}

function topLevelSections() {
  return allSections().filter((section) => !section.parent);
}

function pageSections(section) {
  if (!section) return [];
  return [section, ...allSections().filter((item) => item.parent === section.key)];
}

function sectionData(section) {
  if (!section) return null;
  if (section.detached) {
    if (!state.web || typeof state.web !== 'object') state.web = {};
    return state.web;
  }
  return state.config ? state.config[section.key] : null;
}


function normalizeBusiness(config) {
  const next = config || {};
  for (const section of businessSections()) {
    if (section.virtual) continue;
    const value = next[section.key];
    if (section.single) {
      next[section.key] = value && typeof value === 'object' ? value : {};
    } else {
      next[section.key] = Array.isArray(value) ? value : [];
    }
  }

  for (const task of next.ani2alist_tasks || []) {
    const update = task.update || {};
    task.update = {
      mode: update.mode || 'rss',
      template: update.template == null ? null : update.template,
      keyword: update.keyword == null ? null : update.keyword,
    };
  }
  return next;
}

function normalizeWeb(web) {
  const next = web && typeof web === 'object' ? web : {};
  const section = state.schema && state.schema.web_section;
  for (const field of (section && section.fields) || []) {
    if (next[field.key] != null) continue;
    next[field.key] = emptyValueForKind(field.kind);
  }
  if (next.password == null) next.password = '';
  if (next.password_clear == null) next.password_clear = false;
  if (!Array.isArray(next.trusted_proxies)) next.trusted_proxies = [];
  if (next.https == null) next.https = false;
  return next;
}

function emptyValueForKind(kind) {
  if (kind === 'bool') return false;
  if (kind === 'list' || kind === 'libraries') return [];
  if (kind === 'number') return 0;
  return '';
}

function serializeOut(config) {
  const out = deepClone(config);
  for (const task of out.ani2alist_tasks || []) {
    const draft = task.update || {};
    const mode = draft.mode || 'rss';
    if (mode === 'latest') {
      task.update = { mode, template: emptyToNull(draft.template) };
    } else if (mode === 'keyword') {
      task.update = { mode, keyword: String(draft.keyword == null ? '' : draft.keyword).trim() };
    } else {
      task.update = { mode: 'rss' };
    }
  }
  return out;
}

function businessPayload() {
  return serializeOut(state.config);
}

function webPayload() {
  const out = deepClone(state.web || {});
  if (out.password == null) out.password = '';
  return out;
}


function toast(kind, message) {
  const node = element('div', `toast toast-${kind}`, message);
  byId('toasts').appendChild(node);
  window.setTimeout(() => {
    node.remove();
  }, kind === 'error' ? 8000 : 5000);
}

function showAlert(kind, message, details) {
  const alert = byId('alert');
  alert.className = `alert alert-${kind}`;
  alert.textContent = message;
  if (details && details.length) {
    const list = element('ul');
    for (const detail of details) list.appendChild(element('li', null, detail));
    alert.appendChild(list);
  }
}

function clearAlert() {
  const alert = byId('alert');
  alert.className = 'alert is-hidden';
  alert.textContent = '';
}


function redirectIfUnauthorized(response) {
  if (response.status !== 401) return false;
  stopPolling();
  window.location.replace('/login');
  return true;
}

async function requestState() {
  const response = await fetch('/api/state', {
    headers: { Accept: 'application/json' },
    cache: 'no-store',
  });
  if (redirectIfUnauthorized(response)) throw new Error('登录状态已失效，正在跳转到登录页…');
  if (!response.ok) throw new Error(`加载面板数据失败（HTTP ${response.status}）`);
  return response.json();
}

async function requestSave(payload) {
  const response = await fetch('/api/config', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: JSON.stringify(payload),
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}

async function requestSaveWeb(payload) {
  const response = await fetch('/api/web', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: JSON.stringify(payload),
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}

async function requestMediaWarpPreview() {
  const response = await fetch('/api/mediawarp/preview', {
    headers: { Accept: 'application/json' },
    cache: 'no-store',
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}

async function requestMediaWarpAction(action) {
  const response = await fetch(`/api/mediawarp/${action}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: '{}',
    cache: 'no-store',
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}

async function requestRun(module, id) {
  const response = await fetch('/api/run', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: JSON.stringify({ module, id }),
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}

async function requestRunAll(module) {
  const response = await fetch('/api/run-all', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: JSON.stringify({ module }),
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}

async function requestTaskLog(module, id, externalSignal) {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), TASK_LOG_TIMEOUT);
  const onExternalAbort = () => controller.abort();
  if (externalSignal) {
    if (externalSignal.aborted) controller.abort();
    else externalSignal.addEventListener('abort', onExternalAbort, { once: true });
  }
  try {
    const response = await fetch('/api/task-log', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
      body: JSON.stringify({ module, id }),
      cache: 'no-store',
      signal: controller.signal,
    });
    if (redirectIfUnauthorized(response)) return { response, data: {} };
    const data = await response.json().catch(() => ({}));
    return { response, data };
  } finally {
    window.clearTimeout(timer);
    if (externalSignal) externalSignal.removeEventListener('abort', onExternalAbort);
  }
}

async function requestMediaWarpLog(source, externalSignal) {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), TASK_LOG_TIMEOUT);
  const onExternalAbort = () => controller.abort();
  if (externalSignal) {
    if (externalSignal.aborted) controller.abort();
    else externalSignal.addEventListener('abort', onExternalAbort, { once: true });
  }
  try {
    const response = await fetch('/api/mediawarp/log', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
      body: JSON.stringify({ source }),
      cache: 'no-store',
      signal: controller.signal,
    });
    if (redirectIfUnauthorized(response)) return { response, data: {} };
    const data = await response.json().catch(() => ({}));
    return { response, data };
  } finally {
    window.clearTimeout(timer);
    if (externalSignal) externalSignal.removeEventListener('abort', onExternalAbort);
  }
}


async function requestPlugins() {
  const response = await fetch('/api/plugins', {
    headers: { Accept: 'application/json' },
    cache: 'no-store',
  });
  if (redirectIfUnauthorized(response)) throw new Error('登录状态已失效，正在跳转到登录页…');
  if (!response.ok) throw new Error(`加载插件配置失败（HTTP ${response.status}）`);
  return response.json();
}

async function requestPluginRuntime() {
  const response = await fetch('/api/plugins/runtime', {
    headers: { Accept: 'application/json' },
    cache: 'no-store',
  });
  if (redirectIfUnauthorized(response)) throw new Error('登录状态已失效，正在跳转到登录页…');
  if (!response.ok) throw new Error(`读取插件运行状态失败（HTTP ${response.status}）`);
  return response.json();
}

async function requestPluginSave(payload) {
  const response = await fetch('/api/plugins/strm-url-switch', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: JSON.stringify(payload),
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}

async function requestPluginAction(action, taskIds) {
  const response = await fetch(`/api/plugins/strm-url-switch/${action}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: JSON.stringify({ task_ids: taskIds }),
    cache: 'no-store',
  });
  if (redirectIfUnauthorized(response)) return { response, data: {} };
  const data = await response.json().catch(() => ({}));
  return { response, data };
}


function applyState(data) {
  state.app = data.app || {};
  state.schema = data.schema;
  state.version = data.version || 0;
  state.webVersion = data.web_version || 0;
  state.runtime = data.runtime || {};
  state.config = normalizeBusiness(data.config);
  state.web = normalizeWeb(data.web);
  state.savedBusiness = JSON.stringify(businessPayload());
  state.savedWeb = JSON.stringify(webPayload());
  state.dirty = false;
  state.active = activeFromHash();
  clearAlert();
  byId('app-version').textContent = state.app.version ? `v${state.app.version}` : '-';
  byId('btn-logout').classList.toggle('is-hidden', !state.app.auth_enabled);
  renderNav();
  render();
  setSaveStatus('saved');
  startPolling();
}

async function refresh() {
  try {
    applyState(await requestState());
  } catch (err) {
    showAlert('error', err.message);
  }
}


function renderNav() {
  const nav = byId('nav');
  nav.textContent = '';
  let grouped = false;
  for (const section of topLevelSections()) {
    if (section.detached && !grouped) {
      const group = element('div', 'nav-group');
      group.appendChild(element('span', 'nav-group-label', '面板自身'));
      nav.appendChild(group);
      grouped = true;
    }
    nav.appendChild(navButton(section.key, section.title));
  }
}

function navButton(key, label) {
  const node = element('button', `nav-item${state.active === key ? ' is-active' : ''}`, label);
  node.type = 'button';
  node.addEventListener('click', () => setActive(key));
  return node;
}

function defaultSectionKey() {
  const sections = topLevelSections();
  return sections.length ? sections[0].key : '';
}

function setActive(key) {
  state.active = key;
  state.tab = '';
  closeEditor(false);
  const hash = key === defaultSectionKey() ? '' : `#${encodeURIComponent(key)}`;
  if (window.location.hash !== hash) {
    window.history.replaceState(null, '', hash || window.location.pathname);
  }
  clearAlert();
  renderNav();
  render();
  window.scrollTo({ top: 0, behavior: 'smooth' });
}

function activeFromHash() {
  const key = decodeURIComponent((window.location.hash || '').replace(/^#/, '')).trim();
  if (!key) return defaultSectionKey();
  const section = allSections().find((item) => item.key === key);
  if (!section) return defaultSectionKey();
  return section.parent || key;
}

function currentSection() {
  const sections = topLevelSections();
  return sections.find((section) => section.key === state.active) || sections[0] || null;
}

function updateChrome(active) {
  const section = currentSection();
  byId('section-title').textContent = section ? section.title : '';
  const subtitle = (active && active.subtitle) || (section && section.subtitle) || '';
  byId('section-subtitle').textContent = subtitle;
}

const REF_TONE_COUNT = 6;
let refToneMap = new Map();

function render() {
  if (!state.schema) return;
  if (state.active !== 'plugins') {
    stopPluginPolling();
    closePluginLog();
  }
  closeBrowserPathMenu();
  refToneMap.clear();
  const content = byId('content');
  content.textContent = '';

  const sections = pageSections(currentSection());
  const active = sections.length > 1 ? resolveTab(sections) : null;
  if (active) {
    content.appendChild(segmentedControl(sections, active));
    renderSection(content, active, null);
  } else {
    for (const section of sections) renderSection(content, section, null);
  }
  updateChrome(active);
  renderEditorModal();
  syncLocks();
  revealOnScroll();
}

function renderSection(container, section, heading) {
  if (section.widget === 'mediawarp') {
    renderMediaWarpSection(container, section, heading);
  } else if (section.widget === 'browser') {
    renderBrowserSection(container, section, heading);
  } else if (section.widget === 'plugins') {
    renderPluginsSection(container, section, heading);
  } else if (section.single) {
    renderSingleSection(container, section, heading);
  } else {
    renderListSection(container, section, heading);
  }
}


function resolveTab(sections) {
  const hashKey = decodeURIComponent((window.location.hash || '').replace(/^#/, '')).trim();
  return (
    sections.find((section) => section.key === hashKey) ||
    sections.find((section) => section.key === state.tab) ||
    sections[0]
  );
}

function segmentedControl(sections, active) {
  const bar = element('div', 'segmented');
  bar.setAttribute('role', 'group');
  bar.setAttribute('aria-label', '页面分栏');
  for (const section of sections) {
    const current = section.key === active.key;
    const tab = element(
      'button',
      `segmented-item${current ? ' is-active' : ''}`,
      section.tab_label || section.title,
    );
    tab.type = 'button';
    tab.setAttribute('aria-pressed', current ? 'true' : 'false');
    tab.addEventListener('click', () => switchTab(section.key));
    bar.appendChild(tab);
  }
  return bar;
}

function switchTab(key) {
  const sections = pageSections(currentSection());
  if (!sections.length || key === resolveTab(sections).key) return;
  state.tab = key;
  closeEditor(false);
  clearAlert();
  const hash = sections[0].key === key ? '' : `#${encodeURIComponent(key)}`;
  if (window.location.hash !== hash) {
    window.history.replaceState(null, '', hash || window.location.pathname);
  }
  render();
}


function cardHead(title, subtitle, actions) {
  const head = element('header', 'card-head');
  const titles = element('div');
  titles.appendChild(element('h2', null, title));
  if (subtitle) titles.appendChild(element('p', 'card-sub', subtitle));
  head.appendChild(titles);
  if (actions) head.appendChild(actions);
  return head;
}


function renderSingleSection(container, section, heading) {
  const wrapper = element('section', 'card');
  const actions = element('div', 'card-actions');
  if (section.realtime) actions.appendChild(element('span', 'pill pill-live', '实时生效'));
  actions.appendChild(button('btn btn-primary btn-small', '保存', 'save', () => save()));
  wrapper.appendChild(cardHead(heading || section.item_label, '', actions));

  const body = element('div', 'card-body padded');
  const grid = element('div', 'editor-grid');
  for (const field of section.fields || []) {
    const node = renderField(section, sectionData(section), -1, field);
    if (node) grid.appendChild(node);
  }
  body.appendChild(grid);
  wrapper.appendChild(body);
  container.appendChild(wrapper);
}


const MEDIAWARP_PHASES = {
  disabled: { label: '未托管', kind: 'neutral' },
  stopped: { label: '已停止', kind: 'warn' },
  starting: { label: '重启中…', kind: 'warn' },
  running: { label: '运行中', kind: 'ok' },
  failed: { label: '异常', kind: 'danger' },
};
const MEDIAWARP_MANAGEMENT_KEYS = [
  'enable',
  'config_path',
  'binary',
  'extra_args',
  'startup_timeout_secs',
  'stop_timeout_secs',
];
let mediawarpModal = null;
let mwActiveGroup = 0;

function syncMediaWarpStatus() {
  const host = byId('mediawarp-phase');
  if (!host) return;
  const info = (state.runtime && state.runtime.mediawarp) || {};
  const phase = MEDIAWARP_PHASES[info.phase] || MEDIAWARP_PHASES.disabled;

  host.textContent = '';
  host.appendChild(
    element(
      'span',
      phase.kind === 'neutral' ? 'pill' : `pill pill-mw-${phase.kind}`,
      phase.label,
    ),
  );
  if (info.enabled) {
    host.appendChild(element('span', 'mw-status-caption', `监听端口 ${info.port || '—'}`));
  }

  const details = [
    `进程 PID：${info.pid == null ? '—' : info.pid}`,
    `可执行文件：${info.binary || '—'}`,
    `端口健康检查：${info.healthy ? '通过' : '未通过'}`,
    `累计重启：${info.restart_count || 0}`,
    `上次重启：${info.last_restart_at || '—'}`,
    `生成文件：${info.config_path || '—'}`,
    `文件与面板一致：${info.file_in_sync ? '是' : '否'}`,
  ];
  if (info.last_error) details.push(`最近错误：${info.last_error}`);
  host.title = details.join('\n');

  const restart = byId('mw-restart');
  if (restart) {
    restart.disabled = !info.enabled || info.phase === 'starting';
    restart.title = info.enabled ? '按当前已生效的配置强制重启代理服务' : '请先启用托管并保存';
  }
}


function mediaWarpTabs(groups) {
  const bar = element('div', 'segmented mw-tabs');
  bar.setAttribute('role', 'group');
  bar.setAttribute('aria-label', 'MediaWarp 配置模块');
  groups.forEach((group, index) => {
    const current = index === mwActiveGroup;
    const tab = element(
      'button',
      `segmented-item${current ? ' is-active' : ''}`,
      group.tab_label || group.title,
    );
    tab.type = 'button';
    tab.title = group.title;
    tab.setAttribute('aria-pressed', current ? 'true' : 'false');
    tab.addEventListener('click', () => activateMediaWarpGroup(index));
    bar.appendChild(tab);
  });
  return bar;
}

function activateMediaWarpGroup(index) {
  mwActiveGroup = index;
  for (const panel of document.querySelectorAll('.mw-panel')) {
    panel.hidden = Number(panel.dataset.group) !== index;
  }
  document.querySelectorAll('.mw-tabs .segmented-item').forEach((tab, i) => {
    tab.classList.toggle('is-active', i === index);
    tab.setAttribute('aria-pressed', i === index ? 'true' : 'false');
  });
}

function revealMediaWarpGroupFor(node) {
  const panel = node && node.closest ? node.closest('.mw-panel') : null;
  if (!panel || !panel.hidden) return;
  activateMediaWarpGroup(Number(panel.dataset.group));
}

function renderMediaWarpSection(container, section, heading) {
  const wrapper = element('section', 'card');
  const actions = element('div', 'card-actions mw-actions');
  const phase = element('div', 'mw-phase');
  phase.id = 'mediawarp-phase';
  actions.appendChild(phase);
  const restart = button('btn btn-ghost btn-small', '立即重启', 'refresh', () =>
    restartMediaWarp(),
  );
  restart.id = 'mw-restart';
  actions.appendChild(restart);
  actions.appendChild(
    button('btn btn-ghost btn-small', '运行日志', 'terminal', () => openMediaWarpLog()),
  );
  actions.appendChild(
    button('btn btn-ghost btn-small', '预览配置', 'file-text', () => previewMediaWarp()),
  );
  actions.appendChild(
    button('btn btn-ghost btn-small', '从文件导入', 'folder', () => importMediaWarp()),
  );
  actions.appendChild(
    button('btn btn-primary btn-small', '保存并重启', 'save', () => save()),
  );
  wrapper.appendChild(cardHead(heading || section.item_label, '', actions));

  const body = element('div', 'card-body padded');
  const data = sectionData(section) || {};
  const groups = section.groups || [];
  if (mwActiveGroup >= groups.length) mwActiveGroup = 0;
  if (groups.length > 1) body.appendChild(mediaWarpTabs(groups));

  const panels = element('div', 'mw-panels');
  groups.forEach((group, index) => {
    const panel = element('div', 'mw-panel');
    panel.dataset.group = String(index);
    panel.hidden = index !== mwActiveGroup;
    const block = element('div', 'mw-group');
    if (group.subtitle) block.appendChild(element('p', 'mw-group-sub', group.subtitle));
    const grid = element('div', 'editor-grid');
    for (const field of group.fields || []) {
      const node = renderField(section, data, -1, field);
      if (node) grid.appendChild(node);
    }
    block.appendChild(grid);
    panel.appendChild(block);
    panels.appendChild(panel);
  });
  body.appendChild(panels);
  wrapper.appendChild(body);
  container.appendChild(wrapper);
  syncMediaWarpStatus();
}

async function restartMediaWarp() {
  if (state.saving) return;
  const restart = byId('mw-restart');
  if (restart) restart.disabled = true;
  try {
    const { response, data } = await requestMediaWarpAction('restart');
    if (data.status) state.runtime.mediawarp = data.status;
    if (response.ok) {
      toast('ok', data.message || 'MediaWarp 已重启');
      clearAlert();
    } else {
      const message = data.message || `重启失败（HTTP ${response.status}）`;
      showAlert('error', message);
      toast('error', message);
    }
  } catch (err) {
    toast('error', `重启失败：${err.message}`);
  }
  syncMediaWarpStatus();
}

async function previewMediaWarp() {
  try {
    const { response, data } = await requestMediaWarpPreview();
    if (!response.ok) {
      toast('error', data.message || `读取失败（HTTP ${response.status}）`);
      return;
    }
    openMediaWarpModal('生成的 MediaWarp 配置', data.path || '', data.yaml || '');
  } catch (err) {
    toast('error', `读取失败：${err.message}`);
  }
}

function openMediaWarpModal(title, path, yaml) {
  closeMediaWarpModal();
  const mask = element('div', 'modal-mask');
  const modal = element('div', 'modal modal-editor');

  const head = element('div', 'modal-head');
  head.appendChild(element('span', 'modal-title', title));
  head.appendChild(iconButton('', 'close', '关闭', () => closeMediaWarpModal()));
  modal.appendChild(head);

  const body = element('div', 'modal-body');
  body.appendChild(element('p', 'mw-modal-path mono', path));
  body.appendChild(element('pre', 'mw-code mono', yaml));
  modal.appendChild(body);
  mask.appendChild(modal);
  document.body.appendChild(mask);

  const onKeydown = (event) => {
    if (event.key === 'Escape') closeMediaWarpModal();
  };
  window.addEventListener('keydown', onKeydown);
  mask.addEventListener('click', (event) => {
    if (event.target === mask) closeMediaWarpModal();
  });
  mediawarpModal = { mask, onKeydown };
}

function closeMediaWarpModal() {
  if (!mediawarpModal) return;
  window.removeEventListener('keydown', mediawarpModal.onKeydown);
  mediawarpModal.mask.remove();
  mediawarpModal = null;
}


let mediawarpLogClose = null;

const MW_LOG_LINE_RE = /^【([A-Z]+)】\s*(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})\s*\|\s?([\s\S]*)$/;

const MW_LOG_LEVEL_TONE = {
  WARNING: 'warn',
  WARN: 'warn',
  ERROR: 'error',
  ERRO: 'error',
  FATAL: 'error',
  PANIC: 'error',
};

const MEDIAWARP_LOG_SOURCES = [
  { value: 'service', label: '服务日志', hint: '启动、配置与错误' },
  { value: 'access', label: '访问日志', hint: '逐条请求记录，量较大' },
];

function filterLogLines(lines, keyword) {
  const needle = String(keyword == null ? '' : keyword)
    .trim()
    .toLowerCase();
  if (!needle) return lines;
  return lines.filter((line) => line.toLowerCase().includes(needle));
}

function renderMediaWarpLogLine(line) {
  const node = element('div', 'log-line');
  const matched = MW_LOG_LINE_RE.exec(line);
  if (!matched) {
    node.textContent = line;
    return node;
  }

  const [, level, time, message] = matched;
  const tone = MW_LOG_LEVEL_TONE[level];
  node.appendChild(element('span', 'log-time', `${time} `));
  node.appendChild(element('span', `log-tag${tone ? ` log-tag-${tone}` : ''}`, `[${level}] `));
  node.appendChild(document.createTextNode(message));
  return node;
}

function closeMediaWarpLog() {
  if (!mediawarpLogClose) return;
  const dispose = mediawarpLogClose;
  mediawarpLogClose = null;
  dispose();
}

function openMediaWarpLog() {
  closeMediaWarpLog();
  closeMediaWarpModal();

  let disposed = false;
  let inFlight = false;
  let source = 'service';
  let keyword = '';
  let lines = [];
  let meta = { path: '', dir: '', day: null, truncated: false, file_enabled: true, limit: 2000 };

  const logAbort = new AbortController();

  const mask = element('div', 'modal-mask');
  const modal = element('div', 'modal modal-log');

  const head = element('div', 'modal-head');
  head.appendChild(element('span', 'modal-title', 'MediaWarp 运行日志'));
  const pathLabel = element('span', 'modal-path mono', '');
  head.appendChild(pathLabel);
  head.appendChild(iconButton('', 'close', '关闭', () => closeMediaWarpLog()));
  modal.appendChild(head);

  const toolbar = element('div', 'log-toolbar');
  const tabs = element('div', 'segmented segmented-sm');
  tabs.setAttribute('role', 'group');
  tabs.setAttribute('aria-label', '日志来源');

  const switchSource = (value) => {
    if (value === source) return;
    source = value;
    lines = [];
    meta = { ...meta, path: '', day: null, truncated: false, file_enabled: true };
    for (const tab of tabs.children) {
      const active = tab.dataset.source === source;
      tab.classList.toggle('is-active', active);
      tab.setAttribute('aria-pressed', active ? 'true' : 'false');
    }
    renderLines();
    refresh();
  };

  for (const item of MEDIAWARP_LOG_SOURCES) {
    const tab = element(
      'button',
      `segmented-item${item.value === source ? ' is-active' : ''}`,
      item.label,
    );
    tab.type = 'button';
    tab.dataset.source = item.value;
    tab.title = item.hint;
    tab.setAttribute('aria-pressed', item.value === source ? 'true' : 'false');
    tab.addEventListener('click', () => switchSource(item.value));
    tabs.appendChild(tab);
  }
  toolbar.appendChild(tabs);

  const search = document.createElement('input');
  search.type = 'search';
  search.className = 'input log-search';
  search.placeholder = '输入关键词实时过滤，留空显示全部';
  search.setAttribute('aria-label', '日志关键词过滤');
  search.addEventListener('input', () => {
    keyword = search.value;
    renderLines();
  });
  toolbar.appendChild(search);

  const count = element('span', 'log-count', '加载中…');
  toolbar.appendChild(count);
  modal.appendChild(toolbar);

  const body = element('div', 'modal-body log-body');
  modal.appendChild(body);

  const foot = element('div', 'modal-foot');
  foot.appendChild(button('btn btn-ghost btn-small', '刷新', 'refresh', () => refresh()));
  foot.appendChild(button('btn btn-primary btn-small', '关闭', null, () => closeMediaWarpLog()));
  modal.appendChild(foot);

  mask.appendChild(modal);
  document.body.appendChild(mask);

  const sourceLabel = () =>
    (MEDIAWARP_LOG_SOURCES.find((item) => item.value === source) || {}).label || '该日志';

  function describePath() {
    const text = meta.path || meta.dir || '';
    pathLabel.textContent = text;
    pathLabel.title = text;
  }

  function updateCount(shown) {
    if (!lines.length) {
      count.textContent = meta.file_enabled ? '暂无日志' : '未开启文件输出';
      return;
    }
    const parts = [];
    const needle = keyword.trim();
    parts.push(needle ? `匹配 ${shown} / ${lines.length} 行` : `共 ${lines.length} 行`);
    if (meta.truncated) parts.push(`只保留最近 ${meta.limit} 行`);
    count.textContent = parts.join(' · ');
  }

  function hint(text) {
    return element('p', 'modal-hint', text);
  }

  function renderLines() {
    const atBottom = body.scrollTop + body.clientHeight >= body.scrollHeight - LOG_BOTTOM_TOLERANCE;
    const filtered = filterLogLines(lines, keyword);
    body.textContent = '';

    if (filtered.length) {
      const list = element('div', 'log-lines');
      for (const line of filtered) list.appendChild(renderMediaWarpLogLine(line));
      body.appendChild(list);
      if (atBottom) body.scrollTop = body.scrollHeight;
    } else if (!meta.file_enabled) {
      body.appendChild(
        hint(
          `${sourceLabel()}没有开启文件输出：请在「MediaWarp」页勾选对应的 file 选项并保存，服务重启后即可在这里查看。`,
        ),
      );
    } else if (!lines.length) {
      body.appendChild(
        hint('暂无日志。代理服务产生输出后，这里会自动出现内容（每秒刷新一次）。'),
      );
    } else {
      body.appendChild(
        hint(`没有包含「${keyword.trim()}」的日志行，换个关键词或清空输入框查看全部。`),
      );
    }

    updateCount(filtered.length);
    describePath();
  }

  async function refresh() {
    if (disposed || inFlight) return;
    inFlight = true;
    const requested = source;
    try {
      const { response, data } = await requestMediaWarpLog(requested, logAbort.signal);
      if (disposed || requested !== source) return;
      if (!response.ok) {
        throw new Error(data.message || `读取日志失败（HTTP ${response.status}）`);
      }
      const next = Array.isArray(data.lines) ? data.lines.map(String) : [];
      const changed =
        next.length !== lines.length || next.some((line, index) => line !== lines[index]);
      lines = next;
      meta = {
        path: data.path || '',
        dir: data.dir || '',
        day: data.day || null,
        truncated: Boolean(data.truncated),
        file_enabled: data.file_enabled !== false,
        limit: Number(data.limit) || 2000,
      };
      if (changed) {
        renderLines();
      } else {
        updateCount(filterLogLines(lines, keyword).length);
        describePath();
      }
    } catch (err) {
      if (disposed) return;
      body.textContent = '';
      body.appendChild(
        element(
          'p',
          'modal-error',
          err.name === 'AbortError' ? '读取日志超时，正在重试…' : err.message,
        ),
      );
    } finally {
      inFlight = false;
    }
  }

  const onKeydown = (event) => {
    if (event.key === 'Escape') closeMediaWarpLog();
  };
  mask.addEventListener('click', (event) => {
    if (event.target === mask) closeMediaWarpLog();
  });
  window.addEventListener('keydown', onKeydown);

  const timer = window.setInterval(refresh, MEDIAWARP_LOG_POLL_INTERVAL);
  mediawarpLogClose = () => {
    disposed = true;
    logAbort.abort();
    window.clearInterval(timer);
    window.removeEventListener('keydown', onKeydown);
    mask.remove();
  };

  renderLines();
  count.textContent = '加载中…';
  refresh();
}

async function importMediaWarp() {
  if (
    state.dirty &&
    !window.confirm('当前有未保存的改动，导入会覆盖 MediaWarp 表单（其它分区不受影响）。继续？')
  ) {
    return;
  }
  try {
    const { response, data } = await requestMediaWarpAction('import');
    if (!response.ok) {
      const message = data.message || `导入失败（HTTP ${response.status}）`;
      showAlert('error', message);
      toast('error', message);
      return;
    }
    if (!state.config) return;
    const target = state.config.mediawarp || (state.config.mediawarp = {});
    for (const [key, value] of Object.entries(data.config || {})) {
      if (!MEDIAWARP_MANAGEMENT_KEYS.includes(key)) target[key] = value;
    }
    markDirty();
    render();
    toast('ok', `已从 ${data.path || '生成文件'} 导入，请确认后点击「保存并重启」`);
  } catch (err) {
    toast('error', `导入失败：${err.message}`);
  }
}


const browserState = {
  alist: '',
  path: '/',
  parent: null,
  entries: [],
  keyword: '',
  sortKey: 'name',
  sortDesc: false,
  loading: false,
  loaded: false,
  error: '',
  seq: 0,
  running: false,
  runSeq: 0,
  scrollTop: 0,
  fromCache: false,
};

function normalizePluginConfig(config) {
  const next = config && typeof config === 'object' ? config : {};
  next.direction = next.direction === 'public' ? 'public' : 'lan';
  const concurrency = Number(next.concurrency);
  next.concurrency = Number.isFinite(concurrency) && concurrency > 0 ? Math.round(concurrency) : 4;
  next.rules = Array.isArray(next.rules)
    ? next.rules.map((rule) => ({
        public_url: String((rule && rule.public_url) || ''),
        lan_url: String((rule && rule.lan_url) || ''),
      }))
    : [];
  return next;
}

function pluginConfigPayload() {
  const config = pluginState.config || {};
  return {
    direction: config.direction === 'public' ? 'public' : 'lan',
    concurrency: Number(config.concurrency) || 0,
    rules: (config.rules || []).map((rule) => ({
      public_url: String(rule.public_url || '').trim(),
      lan_url: String(rule.lan_url || '').trim(),
    })),
  };
}

function pluginDirty() {
  return pluginState.loaded && JSON.stringify(pluginConfigPayload()) !== pluginState.savedConfig;
}

function validatePluginPayload(payload) {
  if (!payload.rules.length) return '请至少添加一条映射规则';
  for (let i = 0; i < payload.rules.length; i += 1) {
    const rule = payload.rules[i];
    if (!rule.public_url || !rule.lan_url) {
      return `第 ${i + 1} 条规则需要同时填写公网地址与局域网地址`;
    }
    if (!/^https?:\/\/\S+$/i.test(rule.public_url) || !/^https?:\/\/\S+$/i.test(rule.lan_url)) {
      return `第 ${i + 1} 条规则的地址需以 http:// 或 https:// 开头`;
    }
  }
  if (!(payload.concurrency >= 1 && payload.concurrency <= 32)) {
    return '并发数需在 1-32 之间';
  }
  return '';
}

async function loadPlugins() {
  if (pluginState.loading) return;
  pluginState.loading = true;
  pluginState.error = '';
  try {
    const data = await requestPlugins();
    pluginState.version = data.version || 0;
    pluginState.config = normalizePluginConfig(data.config);
    pluginState.savedConfig = JSON.stringify(pluginConfigPayload());
    pluginState.tasks = Array.isArray(data.task_options) ? data.task_options : [];
    pluginState.runtime = data.runtime || {};
    pluginState.loaded = true;
    if (pluginState.view === 'detail' && !findPlugin(pluginState.pluginId)) {
      pluginState.view = 'list';
      pluginState.pluginId = '';
      pluginState.page = 'config';
    }
    syncPluginSelectionWithTasks();
    if (pluginState.runtime.running) startPluginPolling();
  } catch (err) {
    pluginState.error = err.message;
    pluginState.loaded = false;
  } finally {
    pluginState.loading = false;
  }
  if (state.active === 'plugins') renderPluginPage();
}

function renderPluginPage(resetScroll = false) {
  const top = resetScroll ? 0 : window.scrollY;
  render();
  // 插件页的操作会频繁重渲染；取消入场动画，避免卡片配合毛玻璃背景产生虚化闪动。
  for (const node of document.querySelectorAll(REVEAL_SELECTOR)) {
    node.classList.remove('reveal', 'is-in');
    node.style.removeProperty('--reveal-delay');
  }
  window.scrollTo({ top });
}

function syncPluginSelectionWithTasks() {
  const ids = new Set(pluginState.tasks.map((task) => task.id));
  for (const id of Array.from(pluginState.selected)) {
    if (!ids.has(id)) pluginState.selected.delete(id);
  }
}

function pluginTaskState(task) {
  if (task.state === 'ready') return { label: '目录就绪', tone: 'ok' };
  if (task.state === 'not_dir') return { label: '不是目录', tone: 'danger' };
  return { label: '目录不存在', tone: 'warn' };
}

function pluginStat(label, value, tone) {
  const box = element('div', `plugin-stat${tone ? ` is-${tone}` : ''}`);
  box.appendChild(element('span', 'plugin-stat-value', String(value == null ? 0 : value)));
  box.appendChild(element('span', 'plugin-stat-label', label));
  return box;
}

function renderPluginsSection(container, section, heading) {
  if (!pluginState.loaded || pluginState.error) {
    const card = element('section', 'card');
    const actions = element('div', 'card-actions');
    if (pluginState.error) {
      actions.appendChild(
        button('btn btn-ghost btn-small', '重新加载', 'refresh', () => {
          pluginState.error = '';
          loadPlugins();
        }),
      );
    }
    card.appendChild(cardHead(heading || '插件', '插件需要单独加载配置与任务目录', actions));
    const body = element('div', 'card-body padded');
    body.appendChild(
      element(
        'p',
        'plugin-empty',
        pluginState.loading
          ? '正在读取插件配置…'
          : pluginState.error || '插件配置尚未加载。',
      ),
    );
    card.appendChild(body);
    container.appendChild(card);
    if (!pluginState.loaded && !pluginState.loading && !pluginState.error) loadPlugins();
    return;
  }

  if (pluginState.view !== 'detail' || !findPlugin(pluginState.pluginId)) {
    renderPluginCatalog(container, heading);
    return;
  }
  renderPluginDetail(container, findPlugin(pluginState.pluginId));
}

function pluginStatusInfo() {
  const runtime = pluginState.runtime || {};
  if (runtime.running) {
    return {
      tone: 'warn',
      text: runtime.mode === 'preview' ? '预览中…' : '运行中…',
    };
  }
  if (runtime.last) return { tone: 'ok', text: '有最近结果' };
  return { tone: '', text: '就绪' };
}

function pluginStatusPill(id) {
  const info = pluginStatusInfo();
  const pill = element(
    'span',
    `pill${info.tone ? ` pill-${info.tone}` : ''}`,
    info.text,
  );
  if (id) pill.id = id;
  return pill;
}

function renderPluginCatalog(container, heading) {
  const wrapper = element('section', 'card plugin-card plugin-catalog-card');
  const actions = element('div', 'card-actions');
  actions.appendChild(pluginStatusPill());
  wrapper.appendChild(
    cardHead(
      heading || '插件',
      '每个插件拥有独立入口；进入后可分别在配置页与结果页查看和操作。',
      actions,
    ),
  );

  const body = element('div', 'card-body padded plugin-body');
  const list = element('div', 'plugin-catalog');
  for (const plugin of PLUGIN_CATALOG) {
    const entry = element('button', 'plugin-entry');
    entry.type = 'button';

    const mark = element('span', 'plugin-entry-icon');
    mark.appendChild(icon(plugin.icon));
    entry.appendChild(mark);

    const main = element('span', 'plugin-entry-main');
    main.appendChild(element('span', 'plugin-entry-title', plugin.title));
    main.appendChild(element('span', 'plugin-entry-summary', plugin.summary));
    entry.appendChild(main);

    const info = pluginStatusInfo();
    entry.appendChild(
      element('span', `pill${info.tone ? ` pill-${info.tone}` : ''}`, info.text),
    );
    entry.appendChild(icon('chevron', 'icon-sm plugin-entry-arrow'));
    entry.addEventListener('click', () => openPlugin(plugin.id));
    list.appendChild(entry);
  }
  body.appendChild(list);
  body.appendChild(
    element(
      'p',
      'plugin-hint',
      '插件只在面板中手动触发；运行范围与任务目录由各插件在自己的页面内选择。',
    ),
  );
  wrapper.appendChild(body);
  container.appendChild(wrapper);
}

function openPlugin(id) {
  closePluginLog();
  pluginState.view = 'detail';
  pluginState.pluginId = id;
  pluginState.page = 'config';
  renderPluginPage(true);
}

function backToPluginCatalog() {
  closePluginLog();
  pluginState.view = 'list';
  pluginState.pluginId = '';
  pluginState.page = 'config';
  renderPluginPage(true);
}

function switchPluginPage(page) {
  if (!findPlugin(pluginState.pluginId) || pluginState.page === page) return;
  closePluginLog();
  pluginState.page = page;
  renderPluginPage(true);
}

function renderPluginDetailNav(plugin) {
  const nav = element('div', 'plugin-detail-nav');

  const crumbs = element('div', 'plugin-crumbs');
  crumbs.appendChild(button('btn btn-ghost btn-small', '插件列表', 'back', backToPluginCatalog));
  crumbs.appendChild(element('span', 'plugin-crumb-sep', '/'));
  crumbs.appendChild(element('span', 'plugin-crumb-current', plugin.title));
  nav.appendChild(crumbs);

  const pages = element('div', 'segmented segmented-sm plugin-pages');
  pages.setAttribute('role', 'group');
  pages.setAttribute('aria-label', '插件页面');
  for (const page of plugin.pages) {
    const current = pluginState.page === page.key;
    const tab = element('button', `segmented-item${current ? ' is-active' : ''}`, page.label);
    tab.type = 'button';
    tab.setAttribute('aria-pressed', current ? 'true' : 'false');
    tab.addEventListener('click', () => switchPluginPage(page.key));
    pages.appendChild(tab);
  }
  nav.appendChild(pages);
  return nav;
}

function renderPluginResultPage() {
  const section = element('div', 'plugin-section plugin-result');
  const head = element('div', 'plugin-result-head');
  head.appendChild(element('h4', null, '最近一次结果'));
  const logBtn = button('btn btn-ghost btn-small', null, 'file-text', () => openPluginChangeLog());
  logBtn.id = 'plugin-log-open';
  logBtn.appendChild(element('span', null, '已改写的文件'));
  head.appendChild(logBtn);
  section.appendChild(head);

  const host = element('div');
  host.id = 'plugin-result-body';
  section.appendChild(host);
  return section;
}

function renderPluginDetail(container, plugin) {
  const wrapper = element('section', 'card plugin-card');
  const actions = element('div', 'card-actions');
  actions.appendChild(pluginStatusPill('plugin-status'));

  const saveBtn = button('btn btn-ghost btn-small', '保存配置', 'save', () => savePluginConfig());
  saveBtn.id = 'plugin-save';
  actions.appendChild(saveBtn);

  const previewBtn = button('btn btn-ghost btn-small', '预览', 'search', () => triggerPlugin('preview'));
  previewBtn.id = 'plugin-preview';
  actions.appendChild(previewBtn);

  const runBtn = button('btn btn-primary btn-small', '运行插件', 'play', () => triggerPlugin('run'));
  runBtn.id = 'plugin-run';
  actions.appendChild(runBtn);

  wrapper.appendChild(cardHead(plugin.title, plugin.summary, actions));

  const body = element('div', 'card-body padded plugin-body');
  body.appendChild(renderPluginDetailNav(plugin));
  if (pluginState.page === 'result') {
    body.appendChild(renderPluginResultPage());
  } else {
    body.appendChild(renderPluginConfigBlock());
    body.appendChild(renderPluginTaskBlock());
    body.appendChild(renderPluginHint());
  }
  wrapper.appendChild(body);
  container.appendChild(wrapper);

  renderPluginReport();
  syncPluginActions();
}

function renderPluginConfigBlock() {
  const config = pluginState.config;
  const block = element('div', 'plugin-section');
  const head = element('div', 'plugin-section-head');
  head.appendChild(element('h4', null, '地址切换配置'));
  head.appendChild(
    element(
      'p',
      null,
      '规则行从左到右依次是来源地址与目标地址，方向选择决定哪一侧作为来源；规则按顺序匹配，先命中先替换。',
    ),
  );
  block.appendChild(head);

  const grid = element('div', 'plugin-config-grid');

  const directionField = element('div', 'field');
  directionField.appendChild(element('span', 'field-label', '切换方向'));
  const seg = element('div', 'segmented plugin-segmented');
  for (const value of ['lan', 'public']) {
    const current = config.direction === value;
    const item = element(
      'button',
      `segmented-item${current ? ' is-active' : ''}`,
      PLUGIN_DIRECTIONS[value],
    );
    item.type = 'button';
    item.setAttribute('aria-pressed', current ? 'true' : 'false');
    item.addEventListener('click', () => {
      if (config.direction === value) return;
      config.direction = value;
      renderPluginPage();
    });
    seg.appendChild(item);
  }
  directionField.appendChild(seg);
  directionField.appendChild(
    element(
      'span',
      'field-help',
      config.direction === 'public'
        ? '把文件里的局域网地址替换为规则中的公网地址'
        : '把文件里的公网地址替换为规则中的局域网地址',
    ),
  );
  grid.appendChild(directionField);

  const concurrencyField = element('div', 'field');
  concurrencyField.appendChild(element('span', 'field-label', '处理并发数'));
  const concurrency = document.createElement('input');
  concurrency.className = 'input';
  concurrency.type = 'number';
  concurrency.min = '1';
  concurrency.max = '32';
  concurrency.step = '1';
  concurrency.value = String(config.concurrency);
  concurrency.addEventListener('input', () => {
    config.concurrency = Number(concurrency.value) || 0;
    syncPluginActions();
  });
  concurrencyField.appendChild(concurrency);
  concurrencyField.appendChild(
    element('span', 'field-help', '同时处理的 .strm 文件数量，目录较大时可适当调高（上限 32）'),
  );
  grid.appendChild(concurrencyField);
  block.appendChild(grid);

  const publicFirst = config.direction !== 'public';
  const sourceRule = publicFirst
    ? { key: 'public_url', label: '公网地址', placeholder: 'https://pan.example.com' }
    : { key: 'lan_url', label: '局域网地址', placeholder: 'http://192.168.1.10:5244' };
  const targetRule = publicFirst
    ? { key: 'lan_url', label: '局域网地址', placeholder: 'http://192.168.1.10:5244' }
    : { key: 'public_url', label: '公网地址', placeholder: 'https://pan.example.com' };

  const rules = element('div', 'plugin-rules');
  if (!config.rules.length) {
    rules.appendChild(
      element(
        'p',
        'plugin-empty',
        `尚未配置映射规则。至少添加一条「${sourceRule.label} → ${targetRule.label}」才能运行。`,
      ),
    );
  }
  config.rules.forEach((rule, index) => {
    const row = element('div', 'plugin-rule');
    row.appendChild(
      pluginRuleInput(
        rule,
        sourceRule.key,
        `${sourceRule.label}（规则 ${index + 1}）`,
        sourceRule.placeholder,
      ),
    );
    const arrow = element('span', 'plugin-rule-arrow');
    arrow.appendChild(icon('chevron', 'icon-sm'));
    arrow.setAttribute('aria-hidden', 'true');
    row.appendChild(arrow);
    row.appendChild(
      pluginRuleInput(
        rule,
        targetRule.key,
        `${targetRule.label}（规则 ${index + 1}）`,
        targetRule.placeholder,
      ),
    );
    row.appendChild(
      iconButton('plugin-rule-remove', 'trash', '删除这条规则', () => {
        config.rules.splice(index, 1);
        renderPluginPage();
      }),
    );
    rules.appendChild(row);
  });
  block.appendChild(rules);

  const add = button('btn btn-ghost btn-small plugin-rule-add', '添加映射规则', 'plus', () => {
    config.rules.push({ public_url: '', lan_url: '' });
    renderPluginPage();
  });
  block.appendChild(add);
  return block;
}

function pluginRuleInput(rule, key, label, placeholder) {
  const field = element('label', 'field plugin-rule-field');
  field.appendChild(element('span', 'field-label', label));
  const input = document.createElement('input');
  input.className = 'input';
  input.type = 'text';
  input.placeholder = placeholder;
  input.value = rule[key] || '';
  input.spellcheck = false;
  input.addEventListener('input', () => {
    rule[key] = input.value;
    syncPluginActions();
  });
  field.appendChild(input);
  return field;
}

function renderPluginTaskBlock() {
  const block = element('div', 'plugin-section');
  const head = element('div', 'plugin-section-head plugin-task-head');
  head.appendChild(element('h4', null, '选择任务目录'));
  const toolbar = element('div', 'plugin-task-toolbar');
  const count = element('span', 'plugin-count');
  count.id = 'plugin-task-count';
  toolbar.appendChild(count);
  toolbar.appendChild(
    button('btn btn-ghost btn-small', '全选', 'check', () => {
      for (const task of pluginState.tasks) pluginState.selected.add(task.id);
      renderPluginPage();
    }),
  );
  toolbar.appendChild(
    button('btn btn-ghost btn-small', '清空', 'close', () => {
      pluginState.selected.clear();
      renderPluginPage();
    }),
  );
  head.appendChild(toolbar);
  block.appendChild(head);
  block.appendChild(
    element(
      'p',
      'plugin-section-sub',
      '列表来自已保存的「Strm 任务」输出目录：路径与任务一一对应，选中几个任务就处理几个目录。目录当前不存在时会标注，运行时跳过并计入失败。',
    ),
  );

  const list = element('div', 'plugin-tasks');
  if (!pluginState.tasks.length) {
    list.appendChild(
      element('p', 'plugin-empty', '还没有 Strm 任务。请先在「Strm 任务」页添加任务并保存。'),
    );
  }
  for (const task of pluginState.tasks) {
    const checked = pluginState.selected.has(task.id);
    const row = element('label', `plugin-task${checked ? ' is-selected' : ''}`);
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.checked = checked;
    box.addEventListener('change', () => {
      if (box.checked) pluginState.selected.add(task.id);
      else pluginState.selected.delete(task.id);
      row.classList.toggle('is-selected', box.checked);
      syncPluginTaskCount();
      syncPluginActions();
    });
    row.appendChild(box);

    const main = element('span', 'plugin-task-main');
    main.appendChild(element('span', 'plugin-task-name', task.id));
    main.appendChild(element('code', 'plugin-task-path', task.target_dir));
    row.appendChild(main);

    const state = pluginTaskState(task);
    row.appendChild(element('span', `pill pill-${state.tone}`, state.label));
    list.appendChild(row);
  }
  block.appendChild(list);
  return block;
}

function renderPluginHint() {
  const hint = element('p', 'plugin-hint');
  hint.id = 'plugin-hint';
  return hint;
}

function pluginChangeRecords(last) {
  if (!last) return [];
  const source = Array.isArray(last.changes) && last.changes.length ? last.changes : last.samples;
  return Array.isArray(source) ? source : [];
}

function syncPluginResultActions() {
  const btn = byId('plugin-log-open');
  if (!btn) return;
  const last = (pluginState.runtime || {}).last;
  const records = pluginChangeRecords(last);
  const running = Boolean((pluginState.runtime || {}).running) || pluginState.busy;
  const label = btn.querySelector('span');
  const noun = last && last.dry_run ? '将改写的文件' : '已改写的文件';
  if (label) label.textContent = records.length ? `${noun} (${records.length})` : noun;
  btn.disabled = running || records.length === 0;
  btn.title = running
    ? '插件正在运行，请等待本次执行结束'
    : records.length
      ? last && last.dry_run
        ? '预览记录：本次将改写的 .strm 文件'
        : '查看并浏览本次已改写的 .strm 文件'
      : '本次结果没有改写记录';
}

function renderPluginReport() {
  const host = byId('plugin-result-body');
  if (!host) return;
  host.textContent = '';
  syncPluginResultActions();

  const runtime = pluginState.runtime || {};
  if (runtime.running) {
    const box = element('div', 'plugin-running');
    box.appendChild(icon('refresh', 'icon-sm'));
    box.appendChild(
      element(
        'span',
        null,
        runtime.mode === 'preview' ? '正在预览（不会写盘）…' : '正在替换地址（请勿关闭页面）…',
      ),
    );
    host.appendChild(box);
    return;
  }

  const last = runtime.last;
  if (!last) {
    host.appendChild(
      element('p', 'plugin-empty', '尚未运行；选择任务目录后点击「预览」或「运行插件」。'),
    );
    return;
  }

  const stats = element('div', 'plugin-stats');
  stats.appendChild(pluginStat('任务目录', last.task_count));
  stats.appendChild(pluginStat('扫描 .strm', last.file_count));
  stats.appendChild(
    pluginStat(last.dry_run ? '将改写' : '已改写', last.rewritten_count, 'accent'),
  );
  stats.appendChild(pluginStat('已是目标地址', last.already_count));
  stats.appendChild(pluginStat('未匹配', last.unmatched_count));
  stats.appendChild(
    pluginStat('失败', last.failed_count, last.failed_count ? 'danger' : ''),
  );
  host.appendChild(stats);

  if (Array.isArray(last.tasks) && last.tasks.length) {
    const wrap = element('div', 'table-wrap plugin-table-wrap');
    const table = element('table', 'data-table plugin-table');
    const thead = element('thead');
    const headRow = element('tr');
    for (const label of ['任务', '文件', '改写', '已是目标', '未匹配', '失败']) {
      headRow.appendChild(element('th', null, label));
    }
    thead.appendChild(headRow);
    table.appendChild(thead);
    const tbody = element('tbody');
    for (const task of last.tasks) {
      const row = element('tr', 'row');
      const taskCell = element('td');
      const taskInner = element('div', 'plugin-task-cell');
      taskInner.appendChild(element('span', 'plugin-task-cell-name', task.task_id || '—'));
      const pathNode = element('code', 'plugin-sample-path', task.target_dir || '—');
      pathNode.title = task.target_dir || '';
      taskInner.appendChild(pathNode);
      if (task.error) {
        taskInner.appendChild(element('span', 'plugin-task-error', task.error));
      }
      taskCell.appendChild(taskInner);
      row.appendChild(taskCell);
      row.appendChild(element('td', 'cell-dim', String(task.file_count)));
      row.appendChild(element('td', null, String(task.rewritten_count)));
      row.appendChild(element('td', 'cell-dim', String(task.already_count)));
      row.appendChild(element('td', 'cell-dim', String(task.unmatched_count)));
      row.appendChild(
        element(
          'td',
          task.failed_count ? 'plugin-fail-count' : 'cell-dim',
          String(task.failed_count),
        ),
      );
      tbody.appendChild(row);
    }
    table.appendChild(tbody);
    wrap.appendChild(table);
    host.appendChild(wrap);
  }

  if (Array.isArray(last.failures) && last.failures.length) {
    const box = element('div', 'plugin-failures');
    box.appendChild(element('h5', null, '失败文件'));
    for (const failure of last.failures) {
      const row = element('div', 'plugin-failure');
      row.appendChild(element('code', 'plugin-sample-path', failure.path));
      row.appendChild(element('span', null, failure.message));
    }
    if (last.failures_truncated) {
      box.appendChild(element('p', 'plugin-empty', '失败明细只显示前 50 条。'));
    }
    host.appendChild(box);
  }

  if (Array.isArray(last.errors) && last.errors.length) {
    const box = element('div', 'plugin-errors');
    box.appendChild(element('h5', null, '其他问题'));
    for (const message of last.errors) box.appendChild(element('p', null, message));
    host.appendChild(box);
  }
}

function syncPluginTaskCount() {
  const count = byId('plugin-task-count');
  if (!count) return;
  count.textContent = `已选 ${pluginState.selected.size} / ${pluginState.tasks.length}`;
}

function syncPluginActions() {
  const saveBtn = byId('plugin-save');
  if (!saveBtn) return;

  const dirty = pluginDirty();
  const runtime = pluginState.runtime || {};
  const running = Boolean(runtime.running) || pluginState.busy;
  const selected = pluginState.selected.size;

  saveBtn.disabled = !dirty || running || pluginState.saving;
  saveBtn.title = dirty ? '把当前配置写入 plugins.yaml' : '没有需要保存的改动';

  syncPluginTaskCount();

  for (const id of ['plugin-preview', 'plugin-run']) {
    const node = byId(id);
    if (!node) continue;
    node.disabled = dirty || running || selected === 0;
    node.title = dirty
      ? '请先保存插件配置'
      : running
        ? '插件正在运行，请等待本次执行结束'
        : selected === 0
          ? '请至少选择一个任务目录'
          : '使用已保存的配置';
  }

  const status = byId('plugin-status');
  if (status) {
    status.className = 'pill';
    if (running) {
      status.classList.add('pill-warn');
      status.textContent = runtime.mode === 'preview' ? '预览中…' : '运行中…';
    } else if (dirty) {
      status.classList.add('pill-warn');
      status.textContent = '配置未保存';
    } else {
      status.classList.add('pill-ok');
      status.textContent = '已保存';
    }
  }

  const hint = byId('plugin-hint');
  if (hint) {
    hint.classList.toggle('is-warn', dirty || selected === 0);
    hint.textContent = dirty
      ? '配置有未保存的修改，保存后才能预览或运行。'
      : running
        ? '插件正在处理文件，完成后会自动刷新结果。'
        : selected === 0
          ? '请勾选至少一个任务目录；勾选一个即为单选，勾选多个即为批量处理。'
          : `已选择 ${selected} 个任务目录，预览与运行都会使用已保存的配置。`;
  }

  syncPluginResultActions();
}

let pluginLogClose = null;

function closePluginLog() {
  if (!pluginLogClose) return;
  const dispose = pluginLogClose;
  pluginLogClose = null;
  dispose();
}

function openPluginChangeLog() {
  closePluginLog();
  const last = (pluginState.runtime || {}).last;
  const records = pluginChangeRecords(last);
  if (!records.length) {
    toast('warn', '本次结果没有可浏览的改写记录');
    return;
  }

  const taskIds = Array.from(
    new Set(records.map((record) => String(record.task_id || '')).filter(Boolean)),
  );
  let filterTask = '';
  let keyword = '';
  let pageIndex = 0;

  const mask = element('div', 'modal-mask');
  const modal = element('div', 'modal modal-log plugin-log-modal');

  const head = element('div', 'modal-head');
  head.appendChild(
    element(
      'span',
      'modal-title',
      `${last.dry_run ? '将改写' : '已改写'}的文件 · Strm 地址切换`,
    ),
  );
  head.appendChild(element('span', 'pill', `${records.length} 条`));
  head.appendChild(iconButton('', 'close', '关闭', () => closePluginLog()));
  modal.appendChild(head);

  const toolbar = element('div', 'log-toolbar plugin-log-toolbar');
  const taskSelect = document.createElement('select');
  taskSelect.className = 'input plugin-log-task';
  taskSelect.setAttribute('aria-label', '按任务筛选改写记录');
  const allTasks = document.createElement('option');
  allTasks.value = '';
  allTasks.textContent = '全部任务';
  taskSelect.appendChild(allTasks);
  for (const id of taskIds) {
    const option = document.createElement('option');
    option.value = id;
    option.textContent = id;
    taskSelect.appendChild(option);
  }
  taskSelect.addEventListener('change', () => {
    filterTask = taskSelect.value;
    pageIndex = 0;
    renderRows();
  });
  toolbar.appendChild(taskSelect);

  const search = document.createElement('input');
  search.type = 'search';
  search.className = 'input log-search';
  search.placeholder = '按文件路径、原地址或新地址过滤';
  search.setAttribute('aria-label', '改写记录关键词过滤');
  search.addEventListener('input', () => {
    keyword = search.value;
    pageIndex = 0;
    renderRows();
  });
  toolbar.appendChild(search);

  const count = element('span', 'log-count');
  toolbar.appendChild(count);
  modal.appendChild(toolbar);

  const body = element('div', 'modal-body log-body');
  modal.appendChild(body);

  const foot = element('div', 'modal-foot plugin-log-foot');
  const prev = button('btn btn-ghost btn-small', '上一页', 'chevron-up', () => {
    pageIndex = Math.max(0, pageIndex - 1);
    renderRows();
  });
  const indicator = element('span', 'plugin-log-page');
  const next = button('btn btn-ghost btn-small', '下一页', 'chevron', () => {
    pageIndex += 1;
    renderRows();
  });
  foot.appendChild(prev);
  foot.appendChild(indicator);
  foot.appendChild(next);
  foot.appendChild(button('btn btn-primary btn-small', '关闭', null, () => closePluginLog()));
  modal.appendChild(foot);

  mask.appendChild(modal);
  document.body.appendChild(mask);

  function filteredRecords() {
    const needle = String(keyword || '').trim().toLowerCase();
    return records.filter((record) => {
      if (filterTask && String(record.task_id || '') !== filterTask) return false;
      if (!needle) return true;
      return [record.path, record.from, record.to, record.task_id].some((value) =>
        String(value || '').toLowerCase().includes(needle),
      );
    });
  }

  function renderRows() {
    const filtered = filteredRecords();
    const totalPages = Math.max(1, Math.ceil(filtered.length / PLUGIN_LOG_PAGE_SIZE));
    pageIndex = Math.min(Math.max(pageIndex, 0), totalPages - 1);
    const start = pageIndex * PLUGIN_LOG_PAGE_SIZE;
    const end = Math.min(start + PLUGIN_LOG_PAGE_SIZE, filtered.length);

    body.textContent = '';
    if (!filtered.length) {
      body.appendChild(element('p', 'modal-hint', '没有匹配的改写记录，试试其他关键词或任务。'));
    } else {
      const list = element('div', 'log-lines plugin-log-lines');
      for (let index = start; index < end; index += 1) {
        const record = filtered[index];
        const line = element('div', 'log-line plugin-log-line');
        line.appendChild(element('span', 'plugin-log-index', String(index + 1).padStart(4, '0')));
        line.appendChild(
          element('span', 'plugin-log-task', record.task_id ? String(record.task_id) : '—'),
        );
        const path = element('code', 'plugin-sample-path', String(record.path || ''));
        path.title = String(record.path || '');
        line.appendChild(path);
        const urls = element('div', 'plugin-sample-url');
        urls.appendChild(element('span', 'plugin-url-from', String(record.from || '')));
        urls.appendChild(icon('chevron', 'icon-sm'));
        urls.appendChild(element('span', 'plugin-url-to', String(record.to || '')));
        line.appendChild(urls);
        list.appendChild(line);
      }
      body.appendChild(list);
    }

    prev.disabled = !filtered.length || pageIndex === 0;
    next.disabled = !filtered.length || pageIndex >= totalPages - 1;
    indicator.textContent = filtered.length ? `第 ${pageIndex + 1} / ${totalPages} 页` : '第 0 / 0 页';

    const parts = [`显示 ${filtered.length ? start + 1 : 0}-${end} / ${filtered.length} 条`];
    if (filtered.length !== records.length) {
      parts.push(`已过滤 ${records.length - filtered.length} 条`);
    }
    if (last.changes_truncated) parts.push('仅保留前 1000 条改写记录');
    count.textContent = parts.join(' · ');
  }

  const onKeydown = (event) => {
    if (event.key === 'Escape') closePluginLog();
  };
  const onMaskClick = (event) => {
    if (event.target === mask) closePluginLog();
  };
  window.addEventListener('keydown', onKeydown);
  mask.addEventListener('click', onMaskClick);
  pluginLogClose = () => {
    window.removeEventListener('keydown', onKeydown);
    mask.remove();
  };

  renderRows();
}

async function savePluginConfig() {
  if (pluginState.saving) return;
  const payload = pluginConfigPayload();
  const invalid = validatePluginPayload(payload);
  if (invalid) {
    toast('warn', invalid);
    return;
  }

  pluginState.saving = true;
  clearAlert();
  syncPluginActions();
  try {
    const { response, data } = await requestPluginSave({
      base_version: pluginState.version,
      config: payload,
    });
    if (!response.ok) {
      if (response.status === 409) {
        toast('error', data.message || '插件配置已被其他会话修改');
        await loadPlugins();
        return;
      }
      if (response.status === 422) {
        showAlert(
          'error',
          data.message || '插件配置校验未通过',
          (data.errors || []).map((item) => item.message),
        );
        return;
      }
      throw new Error(data.message || `保存失败（HTTP ${response.status}）`);
    }

    pluginState.version = data.version || pluginState.version;
    pluginState.config = normalizePluginConfig(payload);
    pluginState.savedConfig = JSON.stringify(pluginConfigPayload());
    toast('ok', data.message || '插件配置已保存');
    renderPluginPage();
  } catch (err) {
    toast('error', `保存插件配置失败：${err.message}`);
  } finally {
    pluginState.saving = false;
    syncPluginActions();
  }
}

async function triggerPlugin(mode) {
  if (pluginDirty()) {
    toast('warn', '请先保存插件配置');
    return;
  }
  const ids = Array.from(pluginState.selected);
  if (!ids.length) {
    toast('warn', '请先选择任务目录');
    return;
  }
  if (pluginState.busy || (pluginState.runtime && pluginState.runtime.running)) {
    toast('warn', '插件正在运行，请等待本次执行结束');
    return;
  }

  pluginState.busy = true;
  syncPluginActions();
  try {
    const { response, data } = await requestPluginAction(mode, ids);
    if (!response.ok) {
      pluginState.busy = false;
      syncPluginActions();
      toast('error', data.message || `触发失败（HTTP ${response.status}）`);
      return;
    }
    toast('ok', data.message || (mode === 'preview' ? '已开始预览' : '已开始运行插件'));
    pluginState.runtime = Object.assign({}, pluginState.runtime, {
      running: true,
      mode,
      started_at: new Date().toISOString(),
    });
    closePluginLog();
    pluginState.page = 'result';
    renderPluginPage(true);
    startPluginPolling();
  } catch (err) {
    pluginState.busy = false;
    syncPluginActions();
    toast('error', `触发失败：${err.message}`);
  }
}

function startPluginPolling() {
  if (pluginState.pollTimer != null) return;
  pluginState.pollTimer = window.setInterval(pollPluginRuntime, PLUGIN_POLL_INTERVAL);
  pollPluginRuntime();
}

function stopPluginPolling() {
  if (pluginState.pollTimer == null) return;
  window.clearInterval(pluginState.pollTimer);
  pluginState.pollTimer = null;
}

async function pollPluginRuntime() {
  if (state.active !== 'plugins') {
    stopPluginPolling();
    return;
  }
  try {
    const data = await requestPluginRuntime();
    pluginState.version = data.version || pluginState.version;
    pluginState.runtime = data.runtime || {};

    if (pluginState.runtime.running) {
      syncPluginActions();
      renderPluginReport();
      return;
    }

    pluginState.busy = false;
    stopPluginPolling();
    const last = pluginState.runtime.last;
    if (last) {
      toast(
        'ok',
        last.dry_run
          ? `预览完成：将改写 ${last.rewritten_count} 个文件`
          : `插件运行完成：改写 ${last.rewritten_count} 个文件`,
      );
    }
    if (state.active === 'plugins') renderPluginPage();
  } catch (err) {
    // 轮询失败不打断执行；401 已由 requestPlugins 跳转登录页。
  }
}

let browserView = null;

// —— 目录内存缓存：命中立即渲染，再发后台静默请求校验 ——
const BROWSER_CACHE_MAX = 50;
const BROWSER_CACHE_FRESH_MS = 30000;
const BROWSER_PREFETCH_LIMIT = 2;
const BROWSER_PREFETCH_DEBOUNCE = 150;

const browserCache = new Map();
let browserAbort = null;
let browserPrefetchTimer = null;
let browserPrefetchActive = 0;
const browserPrefetchQueued = new Set();

function browserCacheKey(alist, path) {
  return `${alist || ''}|${path || '/'}`;
}

function browserCacheGet(alist, path) {
  const key = browserCacheKey(alist, path);
  const hit = browserCache.get(key);
  if (!hit) return null;
  browserCache.delete(key);
  browserCache.set(key, hit);
  return hit;
}

function browserCacheSet(alist, path, data, previous) {
  const key = browserCacheKey(alist, path);
  browserCache.set(key, {
    entries: data.entries,
    parent: data.parent,
    path: data.path,
    at: Date.now(),
    scrollTop: previous ? previous.scrollTop : 0,
  });
  while (browserCache.size > BROWSER_CACHE_MAX) {
    browserCache.delete(browserCache.keys().next().value);
  }
}

function browserCacheRefreshAt(alist, path) {
  const key = browserCacheKey(alist, path);
  const hit = browserCache.get(key);
  if (!hit) return 0;
  browserCache.delete(key);
  browserCache.set(key, hit);
  return hit.at;
}

function browserListingSignature(entries) {
  if (!entries.length) return '0';
  const first = entries[0];
  const last = entries[entries.length - 1];
  return `${entries.length}|${first.name}|${first.modified}|${last.name}|${last.modified}`;
}

function fetchBrowserListing({ alist, path, refresh }, signal) {
  return fetch('/api/storage/list', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
    body: JSON.stringify({ alist, path, refresh: Boolean(refresh) }),
    cache: 'no-store',
    signal,
  }).then(async (response) => {
    if (redirectIfUnauthorized(response)) throw new Error('unauthorized');
    const data = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(data.message || `读取目录失败（HTTP ${response.status}）`);
    return {
      entries: Array.isArray(data.entries) ? data.entries : [],
      path: data.path || path,
      parent: data.parent || null,
      cached: Boolean(data.cached),
    };
  });
}

function scheduleBrowserPrefetch(path) {
  if (!path) return;
  window.clearTimeout(browserPrefetchTimer);
  browserPrefetchTimer = window.setTimeout(() => prefetchBrowser(path), BROWSER_PREFETCH_DEBOUNCE);
}

function prefetchBrowser(path) {
  const st = browserState;
  if (!st.alist || !path) return;
  const freshAt = browserCacheRefreshAt(st.alist, path);
  if (freshAt && Date.now() - freshAt < BROWSER_CACHE_FRESH_MS) return;

  const key = browserCacheKey(st.alist, path);
  if (browserPrefetchQueued.has(key) || browserPrefetchActive >= BROWSER_PREFETCH_LIMIT) return;

  browserPrefetchQueued.add(key);
  browserPrefetchActive += 1;
  fetchBrowserListing({ alist: st.alist, path, refresh: false })
    .then((data) => {
      browserCacheSet(st.alist, data.path, data, browserCacheGet(st.alist, data.path));
    })
    .catch(() => {})
    .finally(() => {
      browserPrefetchQueued.delete(key);
      browserPrefetchActive -= 1;
    });
}

function browserStorages() {
  const items = Array.isArray(state.config && state.config.alist) ? state.config.alist : [];
  return items
    .map((item) => String(item.id || '').trim())
    .filter((id) => id)
    .map((id) => ({ value: id, label: id }));
}

function browserPathUnder(path, root) {
  const parts = (value) =>
    String(value || '')
      .split('/')
      .filter((part) => part);
  const current = parts(path);
  const base = parts(root);
  if (base.length === 0) return true;
  if (current.length < base.length) return false;
  return base.every((part, index) => current[index] === part);
}

function browserMatchingTask() {
  const st = browserState;
  const tasks = Array.isArray(state.config && state.config.alist2strm_tasks)
    ? state.config.alist2strm_tasks
    : [];
  const matches = tasks.filter(
    (task) =>
      String(task.alist || '').trim() === st.alist &&
      browserPathUnder(st.path, task.source_dir),
  );
  return matches.length === 1 ? matches[0] : null;
}

function formatBytes(bytes) {
  const value = Number(bytes);
  if (!Number.isFinite(value) || value <= 0) return '—';
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
  let size = value;
  let unit = 0;
  while (size >= 1024 && unit + 1 < units.length) {
    size /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${Math.round(size)} B` : `${size.toFixed(1)} ${units[unit]}`;
}

function formatRemoteTime(seconds) {
  const value = Number(seconds);
  if (!Number.isFinite(value) || value <= 0) return '—';
  const date = new Date(value * 1000);
  if (Number.isNaN(date.getTime())) return '—';
  const pad = (input) => String(input).padStart(2, '0');
  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function formatRemoteDate(seconds) {
  const value = Number(seconds);
  if (!Number.isFinite(value) || value <= 0) return '—';
  const date = new Date(value * 1000);
  if (Number.isNaN(date.getTime())) return '—';
  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()}`;
}

function normalizeBrowserPath(value) {
  const segments = String(value == null ? '' : value)
    .split('/')
    .map((part) => part.trim())
    .filter(Boolean);
  return segments.length ? `/${segments.join('/')}` : '/';
}

let browserPathMenu = null;

function closeBrowserPathMenu(restoreFocus = false) {
  const menu = browserPathMenu;
  if (!menu) return;
  browserPathMenu = null;
  menu.node.remove();
  window.removeEventListener('scroll', menu.reposition, true);
  window.removeEventListener('resize', menu.reposition);
  document.removeEventListener('pointerdown', menu.onPointerDown, true);
  menu.toggle.setAttribute('aria-expanded', 'false');
  menu.wrap.classList.remove('is-open');
  if (restoreFocus) menu.input.focus();
}

function openBrowserPathMenu(pathBar) {
  if (browserPathMenu) return browserPathMenu.items;
  const { wrap, input, toggle } = pathBar;
  const node = element('div', 'browser-path-menu');
  node.setAttribute('role', 'menu');
  node.setAttribute('aria-label', '路径层级');

  const items = [];
  const addNode = (label, target, depth, isCurrent, iconName) => {
    const item = element('button', isCurrent ? 'browser-path-node is-current' : 'browser-path-node');
    item.type = 'button';
    item.setAttribute('role', 'menuitem');
    item.style.setProperty('--depth', String(depth));
    item.appendChild(icon(iconName));
    item.appendChild(element('span', 'browser-path-node-text', label));
    item.title = target;
    item.addEventListener('click', () => {
      closeBrowserPathMenu();
      if (target !== (browserState.path || '/')) navigateBrowser(target);
    });
    node.appendChild(item);
    items.push(item);
  };

  const segments = String(browserState.path || '/')
    .split('/')
    .filter(Boolean);
  addNode('根目录', '/', 0, segments.length === 0, 'home');
  let accumulated = '';
  segments.forEach((segment, index) => {
    accumulated += `/${segment}`;
    addNode(segment, accumulated, index + 1, index === segments.length - 1, 'chevron');
  });

  const reposition = () => {
    if (!browserPathMenu) return;
    const rect = wrap.getBoundingClientRect();
    const margin = 8;
    const width = Math.min(Math.max(rect.width, 240), window.innerWidth - margin * 2);
    const spaceBelow = window.innerHeight - rect.bottom - margin - 6;
    const spaceAbove = rect.top - margin - 6;
    node.style.width = `${Math.round(width)}px`;
    node.style.maxHeight = `${Math.round(Math.max(120, Math.min(340, Math.max(spaceBelow, spaceAbove))))}px`;
    const height = node.offsetHeight;
    const above = height > spaceBelow && spaceAbove > spaceBelow;
    const left = Math.min(Math.max(margin, rect.left), Math.max(margin, window.innerWidth - width - margin));
    node.style.left = `${Math.round(left)}px`;
    node.style.top = `${Math.round(above ? Math.max(margin, rect.top - 6 - height) : rect.bottom + 6)}px`;
    node.classList.toggle('is-above', above);
  };

  const onPointerDown = (event) => {
    if (node.contains(event.target) || wrap.contains(event.target)) return;
    closeBrowserPathMenu();
  };

  node.addEventListener('keydown', (event) => {
    const index = items.indexOf(document.activeElement);
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      items[Math.min(index + 1, items.length - 1)].focus();
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (index <= 0) input.focus();
      else items[index - 1].focus();
    } else if (event.key === 'Home') {
      event.preventDefault();
      items[0].focus();
    } else if (event.key === 'End') {
      event.preventDefault();
      items[items.length - 1].focus();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      closeBrowserPathMenu(true);
    } else if (event.key === 'Tab') {
      closeBrowserPathMenu();
    }
  });

  document.body.appendChild(node);
  browserPathMenu = { node, items, wrap, input, toggle, reposition, onPointerDown };
  window.addEventListener('scroll', reposition, true);
  window.addEventListener('resize', reposition);
  document.addEventListener('pointerdown', onPointerDown, true);
  toggle.setAttribute('aria-expanded', 'true');
  wrap.classList.add('is-open');
  reposition();
  return items;
}

function focusCurrentPathNode(items) {
  const current = items.find((item) => item.classList.contains('is-current')) || items[0];
  if (current) current.focus();
}

function createBrowserPathBar() {
  const wrap = element('div', 'browser-path');
  const field = element('div', 'browser-path-field');

  const input = document.createElement('input');
  input.type = 'text';
  input.className = 'browser-path-input';
  input.spellcheck = false;
  input.autocomplete = 'off';
  input.setAttribute('aria-label', '当前路径');
  input.title = '点击展开路径层级；也可以直接输入路径后回车跳转';
  input.value = browserState.path || '/';

  const toggle = iconButton('browser-path-toggle', 'chevron-down', '展开路径层级', () => {
    if (browserPathMenu) {
      closeBrowserPathMenu();
      return;
    }
    focusCurrentPathNode(openBrowserPathMenu(pathBar));
  });
  toggle.setAttribute('aria-haspopup', 'menu');
  toggle.setAttribute('aria-expanded', 'false');

  input.addEventListener('click', () => openBrowserPathMenu(pathBar));
  input.addEventListener('input', () => closeBrowserPathMenu());
  input.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      const target = normalizeBrowserPath(input.value);
      closeBrowserPathMenu();
      input.value = target;
      if (target === (browserState.path || '/')) {
        input.blur();
        return;
      }
      navigateBrowser(target);
      return;
    }
    if (event.key === 'Escape') {
      event.preventDefault();
      if (browserPathMenu) {
        closeBrowserPathMenu();
        return;
      }
      input.value = browserState.path || '/';
      input.blur();
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      focusCurrentPathNode(openBrowserPathMenu(pathBar));
    }
  });
  input.addEventListener('blur', () => {
    input.value = browserState.path || '/';
  });

  field.appendChild(input);
  field.appendChild(toggle);
  wrap.appendChild(field);

  const pathBar = { wrap, input, toggle };
  return pathBar;
}

function renderBrowserSection(container, section, heading) {
  closeBrowserPathMenu();
  const wrapper = element('section', 'card browser-card');
  const body = element('div', 'card-body padded');
  const storages = browserStorages();

  const select = document.createElement('select');
  select.className = 'select browser-storage';
  select.setAttribute('aria-label', '选择存储');
  for (const item of storages) {
    const option = document.createElement('option');
    option.value = item.value;
    option.textContent = item.label;
    select.appendChild(option);
  }
  if (!storages.some((item) => item.value === browserState.alist)) {
    browserState.alist = storages.length ? storages[0].value : '';
    browserState.path = '/';
    browserState.parent = null;
    browserState.entries = [];
    browserState.loaded = false;
  }
  select.value = browserState.alist;
  select.disabled = storages.length === 0;
  select.title = heading || section.item_label;
  select.addEventListener('change', () => {
    browserState.alist = select.value;
    browserState.path = '/';
    browserState.parent = null;
    browserState.keyword = '';
    browserState.entries = [];
    browserState.scrollTop = 0;
    loadBrowser(false);
  });

  const bar = element('div', 'browser-bar');
  bar.appendChild(select);
  const pathBar = createBrowserPathBar();
  bar.appendChild(pathBar.wrap);

  const runTask = button('btn btn-primary btn-small browser-run', '运行任务', 'play', () =>
    triggerBrowserRun(),
  );
  runTask.classList.add('is-hidden');
  bar.appendChild(runTask);

  const count = element('span', 'browser-count', '');
  const searchBox = element('div', 'browser-search');
  searchBox.appendChild(icon('search', 'icon-sm browser-search-icon'));
  const search = document.createElement('input');
  search.type = 'search';
  search.className = 'browser-search-input';
  search.placeholder = '搜索当前目录…';
  search.setAttribute('aria-label', '搜索当前目录');
  search.title = '输入关键词过滤当前目录（Esc 清空）';
  search.value = browserState.keyword;
  search.addEventListener('input', () => {
    browserState.keyword = search.value;
    renderBrowserRows();
  });
  search.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      return;
    }
    if (event.key === 'Escape') {
      event.preventDefault();
      if (search.value) {
        search.value = '';
        browserState.keyword = '';
        renderBrowserRows();
      } else {
        search.blur();
      }
    }
  });
  searchBox.appendChild(search);
  const side = element('div', 'browser-toolbar-side');
  side.appendChild(searchBox);
  side.appendChild(count);
  bar.appendChild(side);

  const up = iconButton('browser-action', 'chevron-up', '上一级', () => {
    if (browserState.parent) navigateBrowser(browserState.parent);
  });
  const actions = element('div', 'browser-actions');
  actions.appendChild(up);
  const copy = iconButton('browser-action', 'copy', '复制当前路径', () => copyBrowserPath());
  actions.appendChild(copy);
  const refresh = iconButton('browser-action', 'refresh', '刷新目录（绕过缓存）', () =>
    loadBrowser(true),
  );
  actions.appendChild(refresh);
  bar.appendChild(actions);
  body.appendChild(bar);

  const scroller = element('div', 'table-wrap browser-table-wrap');
  scroller.addEventListener(
    'scroll',
    () => {
      browserState.scrollTop = scroller.scrollTop;
      scheduleBrowserRender();
    },
    { passive: true },
  );
  const table = element('table', 'data-table browser-table');
  const thead = element('thead');
  const headRow = element('tr');
  const sortHeads = {};
  const makeSortHead = (key, label, className) => {
    const th = element('th', className);
    const btn = element('button', 'browser-sort', label);
    btn.type = 'button';
    btn.title = `按${label}排序`;
    btn.addEventListener('click', () => {
      if (browserState.sortKey === key) {
        browserState.sortDesc = !browserState.sortDesc;
      } else {
        browserState.sortKey = key;
        browserState.sortDesc = false;
      }
      renderBrowserRows();
    });
    th.appendChild(btn);
    th.setAttribute('aria-sort', 'none');
    sortHeads[key] = { th, btn };
    return th;
  };
  headRow.appendChild(makeSortHead('name', '名称', 'col-name'));
  headRow.appendChild(makeSortHead('size', '大小', 'col-size'));
  headRow.appendChild(makeSortHead('time', '修改时间', 'col-time'));
  thead.appendChild(headRow);
  table.appendChild(thead);
  const tbody = element('tbody');
  table.appendChild(tbody);
  scroller.appendChild(table);
  body.appendChild(scroller);

  wrapper.appendChild(body);
  container.appendChild(wrapper);

  browserView = {
    select,
    refresh,
    copy,
    up,
    count,
    search,
    runTask,
    sortHeads,
    tbody,
    scroller,
    pathInput: pathBar.input,
    pathSynced: browserState.path,
    scrollPath: null,
    windowRows: 0,
  };
  if (browserState.alist && !browserState.loaded && !browserState.loading) {
    loadBrowser(false);
  } else {
    renderBrowserRows();
  }
}

function navigateBrowser(path) {
  closeBrowserPathMenu();
  const st = browserState;
  saveBrowserScroll();
  st.path = path;
  st.keyword = '';
  if (browserView) browserView.search.value = '';
  const cached = browserCacheGet(st.alist, path);
  st.scrollTop = cached && cached.scrollTop ? cached.scrollTop : 0;
  loadBrowser(false);
}

function saveBrowserScroll() {
  const st = browserState;
  if (!st.alist || !st.path || !browserView) return;
  const cached = browserCacheGet(st.alist, st.path);
  if (cached) cached.scrollTop = browserView.scroller.scrollTop;
}

async function loadBrowser(refresh, options = {}) {
  const st = browserState;
  if (!st.alist) {
    st.entries = [];
    st.error = '';
    st.loading = false;
    st.loaded = true;
    st.fromCache = false;
    renderBrowserRows();
    return;
  }

  const silent = Boolean(options.silent);
  const cached = refresh ? null : browserCacheGet(st.alist, st.path);

  st.seq += 1;
  const seq = st.seq;
  if (browserAbort) browserAbort.abort();
  const controller = new AbortController();
  browserAbort = controller;

  if (cached) {
    // 命中内存缓存：先渲染，再后台静默校验，用户不再等骨架屏
    st.entries = cached.entries;
    st.parent = cached.parent;
    st.error = '';
    st.loading = false;
    st.loaded = true;
    st.fromCache = true;
    renderBrowserRows();
  } else {
    st.loading = true;
    st.error = '';
    st.fromCache = false;
    if (!silent) renderBrowserRows();
  }

  try {
    const data = await fetchBrowserListing(
      { alist: st.alist, path: st.path, refresh },
      controller.signal,
    );
    if (seq !== st.seq) return;

    st.entries = data.entries;
    st.path = data.path || st.path;
    st.parent = data.parent;
    st.fromCache = false;
    browserCacheSet(st.alist, st.path, data, cached);
    if (refresh) toast('ok', `已刷新：${st.path}`);
  } catch (err) {
    if (seq !== st.seq || err.name === 'AbortError') return;
    if (!cached) {
      st.entries = [];
      st.error = err.message || '读取目录失败';
    }
  } finally {
    if (seq === st.seq) {
      st.loading = false;
      st.loaded = true;
      renderBrowserRows();
    }
  }
}

async function copyBrowserPath() {
  const path = browserState.path || '/';
  try {
    if (!navigator.clipboard || !navigator.clipboard.writeText) {
      throw new Error('clipboard unavailable');
    }
    await navigator.clipboard.writeText(path);
    toast('ok', `已复制路径：${path}`);
  } catch (err) {
    toast('warn', `复制失败，请手动选择路径：${path}`);
  }
}

function browserStateRow(iconName, title, hint, isError) {
  const row = element('tr');
  const cell = element('td', isError ? 'browser-state is-error' : 'browser-state');
  cell.colSpan = 3;
  const box = element('div', 'browser-state-box');
  box.appendChild(icon(iconName, 'browser-state-icon'));
  box.appendChild(element('p', 'browser-state-title', title));
  if (hint) box.appendChild(element('p', 'browser-state-hint', hint));
  cell.appendChild(box);
  row.appendChild(cell);
  return row;
}

function browserSkeletonRows(total) {
  const rows = [];
  for (let index = 0; index < total; index += 1) {
    const row = element('tr', 'row browser-row is-skeleton');
    row.setAttribute('aria-hidden', 'true');
    const nameCell = element('td', 'cell-name');
    const nameBar = element('span', 'browser-skeleton');
    nameBar.style.width = `${44 + ((index * 37) % 40)}%`;
    nameCell.appendChild(nameBar);
    const sizeCell = element('td', 'browser-size');
    const sizeBar = element('span', 'browser-skeleton');
    sizeBar.style.width = '48px';
    sizeCell.appendChild(sizeBar);
    const timeCell = element('td', 'browser-time');
    const timeBar = element('span', 'browser-skeleton');
    timeBar.style.width = '132px';
    timeCell.appendChild(timeBar);
    row.appendChild(nameCell);
    row.appendChild(sizeCell);
    row.appendChild(timeCell);
    rows.push(row);
  }
  return rows;
}

const BROWSER_ROW_CLICK_GUARD = 400;
let browserRowClickAt = 0;

function browserRow(entry) {
  const row = element('tr', entry.is_dir ? 'row browser-row is-dir is-clickable' : 'row browser-row');
  const nameCell = element('td', 'cell-name');
  const name = element(
    entry.is_dir ? 'button' : 'span',
    entry.is_dir ? 'browser-name is-dir' : 'browser-name is-file',
  );
  if (entry.is_dir) {
    name.type = 'button';
    row.addEventListener('click', (event) => {
      if (event.detail > 1) return;
      const now = Date.now();
      if (now - browserRowClickAt < BROWSER_ROW_CLICK_GUARD) return;
      browserRowClickAt = now;
      navigateBrowser(entry.path);
    });
    // 悬停/聚焦预取：点击时大概率已经命中缓存
    row.addEventListener('pointerenter', () => scheduleBrowserPrefetch(entry.path), { passive: true });
    name.addEventListener('focus', () => scheduleBrowserPrefetch(entry.path));
  }
  name.appendChild(icon(entry.is_dir ? 'folder' : 'file-text'));
  name.appendChild(element('span', 'browser-name-text', entry.name));
  name.title = entry.path;
  nameCell.appendChild(name);
  row.appendChild(nameCell);
  row.appendChild(element('td', 'browser-size', entry.is_dir ? '—' : formatBytes(entry.size)));
  const timeCell = element('td', 'browser-time');
  timeCell.appendChild(element('span', 'browser-time-full', formatRemoteTime(entry.modified)));
  timeCell.appendChild(element('span', 'browser-time-short', formatRemoteDate(entry.modified)));
  row.appendChild(timeCell);
  return row;
}

async function triggerBrowserRun() {
  const task = browserMatchingTask();
  if (!task || browserState.running) return;

  const st = browserState;
  st.runSeq += 1;
  const seq = st.runSeq;
  st.running = true;
  renderBrowserRows();

  try {
    const response = await fetch('/api/storage/run', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
      body: JSON.stringify({ alist: st.alist, path: st.path }),
      cache: 'no-store',
    });
    if (redirectIfUnauthorized(response)) return;
    const data = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(data.message || `触发失败（HTTP ${response.status}）`);
    toast('ok', data.message || `已触发任务「${task.id}」`);
  } catch (err) {
    toast('error', err.message || '触发运行失败');
  } finally {
    setTimeout(() => {
      if (st.runSeq === seq) {
        st.running = false;
        renderBrowserRows();
      }
    }, 1500);
  }
}

function renderBrowserRows() {
  const view = browserView;
  if (!view) return;
  const st = browserState;

  const hasStorages = browserStorages().length > 0;
  view.pathInput.disabled = !hasStorages;
  if (view.pathSynced !== st.path || document.activeElement !== view.pathInput) {
    view.pathInput.value = st.path || '/';
    view.pathSynced = st.path;
  }

  const task = browserMatchingTask();
  view.up.disabled = !st.parent;
  view.copy.disabled = !st.alist;
  view.refresh.disabled = !st.alist || st.loading;
  view.refresh.classList.toggle('is-running', st.loading);
  view.runTask.classList.toggle('is-hidden', !task);
  view.runTask.disabled = !task || st.loading || st.running;
  view.runTask.title = task ? `运行任务「${task.id}」：处理当前目录及子目录` : '';
  view.runTask.lastChild.textContent = st.running ? '已触发…' : '运行任务';

  const keyword = st.keyword.trim().toLowerCase();
  const matched = browserRowsFor(st);

  const sortLabels = { name: '名称', size: '大小', time: '修改时间' };
  for (const [key, head] of Object.entries(view.sortHeads)) {
    const active = key === st.sortKey;
    head.btn.textContent = active ? `${sortLabels[key]} ${st.sortDesc ? '↓' : '↑'}` : sortLabels[key];
    head.btn.classList.toggle('is-active', active);
    head.th.setAttribute(
      'aria-sort',
      active ? (st.sortDesc ? 'descending' : 'ascending') : 'none',
    );
  }

  const folders = st.entries.filter((entry) => entry.is_dir).length;
  if (!hasStorages) {
    view.count.textContent = '';
  } else if (keyword) {
    view.count.textContent = `匹配 ${matched.length} / 共 ${st.entries.length} 项`;
  } else if (st.entries.length) {
    view.count.textContent = `${st.entries.length} 项 · ${folders} 个文件夹`;
  } else {
    view.count.textContent = '';
  }

  view.scroller.classList.toggle('is-refreshing', st.loading && st.entries.length > 0);

  // 目录切换时把滚动位置同步到容器（返回上一级会恢复原来的位置）
  if (view.scrollPath !== st.path) {
    view.scrollPath = st.path;
    view.scroller.scrollTop = st.scrollTop || 0;
    st.scrollTop = view.scroller.scrollTop;
  }

  // 可视区高度与滚动位置必须在清空 tbody 之前读取：清空后容器会瞬间塌陷，
  // 浏览器随即把 scrollTop 夹回 0、clientHeight 也只剩表头高度，
  // 后续重渲染就会一直按顶部计算窗口（表现为列表无法向下滚动）。
  const viewport = view.scroller.clientHeight || 480;
  const scrollTop = view.scroller.scrollTop || 0;
  st.scrollTop = scrollTop;

  view.tbody.textContent = '';
  if (!hasStorages) {
    view.tbody.appendChild(
      browserStateRow('folder', '还没有 AList 客户端', '请先在「AList 服务器」里添加并保存'),
    );
    return;
  }
  if (st.loading && !st.entries.length) {
    for (const row of browserSkeletonRows(6)) view.tbody.appendChild(row);
    return;
  }
  if (st.error) {
    view.tbody.appendChild(browserStateRow('alert', st.error, '可以点右上角刷新重试', true));
    return;
  }
  if (!matched.length) {
    view.tbody.appendChild(
      keyword
        ? browserStateRow('search', '没有匹配的项', '换个关键词，或按 Esc 清空搜索')
        : browserStateRow('folder', '该目录为空', '可以回上一级，或在地址栏里换一个目录'),
    );
    return;
  }
  renderBrowserWindow(view, matched, scrollTop, viewport);
}

// —— 窗口化渲染：只画可视区 ± overscan 的行，5000 项目录也不卡主线程 ——
const BROWSER_ROW_HEIGHT_FALLBACK = 56;
const BROWSER_OVERSCAN = 10;
let browserMeasuredRowHeight = 0;
let browserRenderScheduled = false;
let browserRowsCache = null;

function browserRowHeight() {
  if (browserMeasuredRowHeight > 0) return browserMeasuredRowHeight;
  return BROWSER_ROW_HEIGHT_FALLBACK;
}

function measureBrowserRowHeight(view) {
  if (browserMeasuredRowHeight > 0) return;
  const probe = view.tbody.querySelector('tr.browser-row, tr.browser-row.is-skeleton');
  const height = probe ? probe.getBoundingClientRect().height : 0;
  if (height > 0) browserMeasuredRowHeight = height;
}

function browserRowsFor(st) {
  const keyword = st.keyword.trim().toLowerCase();
  const cache = browserRowsCache;
  if (
    cache &&
    cache.source === st.entries &&
    cache.keyword === keyword &&
    cache.sortKey === st.sortKey &&
    cache.sortDesc === st.sortDesc
  ) {
    return cache.rows;
  }

  const rows = keyword
    ? st.entries.filter((entry) => String(entry.name).toLowerCase().includes(keyword))
    : st.entries.slice();
  const sortKey = st.sortKey;
  rows.sort((left, right) => {
    if (Boolean(left.is_dir) !== Boolean(right.is_dir)) return left.is_dir ? -1 : 1;
    let order = 0;
    if (sortKey === 'size') {
      order = Number(left.size || 0) - Number(right.size || 0);
    } else if (sortKey === 'time') {
      order = Number(left.modified || 0) - Number(right.modified || 0);
    }
    if (!order) {
      order = String(left.name).localeCompare(String(right.name), 'zh-Hans-CN', {
        numeric: true,
        sensitivity: 'base',
      });
    }
    return st.sortDesc ? -order : order;
  });

  browserRowsCache = {
    source: st.entries,
    keyword,
    sortKey: st.sortKey,
    sortDesc: st.sortDesc,
    rows,
  };
  return rows;
}

function browserSpacerRow(height) {
  const row = element('tr', 'browser-spacer');
  row.setAttribute('aria-hidden', 'true');
  const cell = element('td', 'browser-spacer-cell');
  cell.colSpan = 3;
  cell.style.height = `${Math.max(0, Math.round(height))}px`;
  row.appendChild(cell);
  return row;
}

function renderBrowserWindow(view, rows, scrollTop, viewport) {
  const st = browserState;
  const rowHeight = browserRowHeight();
  const maxScroll = Math.max(0, rows.length * rowHeight - viewport);
  const top = Math.min(Math.max(0, scrollTop || 0), maxScroll);
  const first = Math.max(0, Math.floor(top / rowHeight) - BROWSER_OVERSCAN);
  const visible = Math.ceil(viewport / rowHeight) + BROWSER_OVERSCAN * 2;
  const last = Math.min(rows.length, first + visible);

  const fragment = document.createDocumentFragment();
  if (first > 0) fragment.appendChild(browserSpacerRow(first * rowHeight));
  for (let index = first; index < last; index += 1) {
    fragment.appendChild(browserRow(rows[index]));
  }
  if (last < rows.length) fragment.appendChild(browserSpacerRow((rows.length - last) * rowHeight));

  view.tbody.replaceChildren(fragment);
  // 重建 DOM 期间浏览器可能把滚动位置夹到 0（内容短暂变矮/变高），
  // 这里显式恢复到本次渲染依据的位置，保证滚动不再回弹到顶部。
  if (Math.abs(view.scroller.scrollTop - top) > 0.5) {
    view.scroller.scrollTop = top;
  }
  st.scrollTop = view.scroller.scrollTop;
  view.windowRows = rows.length;
  measureBrowserRowHeight(view);
}

function scheduleBrowserRender() {
  if (browserRenderScheduled) return;
  browserRenderScheduled = true;
  window.requestAnimationFrame(() => {
    browserRenderScheduled = false;
    renderBrowserRows();
  });
}


function columnsOf(section) {
  const columns = ((section.table && section.table.columns) || []).map((column) => ({
    key: column.key,
    label: column.label,
    kind: column.kind || 'text',
    map: column.map || null,
    tones: column.tones || null,
  }));
  if (section.next_run) columns.push({ key: '__next_run', label: '下次运行', kind: 'next_run' });
  return columns;
}

let editorModal = null;

function isExpanded(section, index) {
  return state.expanded.has(`${section.key}#${index}`);
}

function discardEditorDraft() {
  const snapshot = state.editorSnapshot;
  if (!snapshot) return;
  const items = state.config[snapshot.sectionKey];
  if (!items) return;
  if (snapshot.created) {
    items.splice(snapshot.index, 1);
  } else if (items[snapshot.index]) {
    items[snapshot.index] = snapshot.item;
  }
  syncDirty();
}

function closeEditor(sync = true, keepDraft = false) {
  if (!editorModal && state.expanded.size === 0 && !state.editorSnapshot) return;
  closeAlistBrowser();
  if (!keepDraft) discardEditorDraft();
  state.editorSnapshot = null;
  if (editorModal) {
    window.removeEventListener('keydown', editorModal.onKeydown);
    editorModal.mask.remove();
    editorModal = null;
  }
  state.expanded.clear();
  if (sync) render();
}

function openEditor(section, index, created = false) {
  const items = state.config[section.key] || [];
  if (!items[index]) return;
  closeTaskLog();
  closeEditor(false);
  state.editorSnapshot = {
    sectionKey: section.key,
    index,
    item: deepClone(items[index]),
    created,
  };
  state.expanded.add(`${section.key}#${index}`);

  const mask = element('div', 'modal-mask');
  const modal = element('div', 'modal modal-editor');

  const head = element('div', 'modal-head');
  head.appendChild(element('span', 'modal-title', '配置编辑'));
  head.appendChild(iconButton('', 'close', '关闭', () => closeEditor()));
  modal.appendChild(head);

  const body = element('div', 'modal-body editor-modal-body');
  const foot = element('div', 'modal-foot');
  modal.appendChild(body);
  modal.appendChild(foot);
  mask.appendChild(modal);
  document.body.appendChild(mask);

  const onKeydown = (event) => {
    if (event.key === 'Escape') closeEditor();
  };
  const onMaskClick = (event) => {
    if (event.target === mask) closeEditor();
  };
  window.addEventListener('keydown', onKeydown);
  mask.addEventListener('click', onMaskClick);

  editorModal = { mask, head, body, foot, onKeydown };
  render();
}

function renderEditorModal() {
  if (!editorModal) return;
  const key = [...state.expanded][0];
  const [sectionKey, indexText] = (key || '').split('#');
  const index = Number(indexText);
  const section = allSections().find((item) => item.key === sectionKey);
  const items = section ? state.config[sectionKey] || [] : [];
  const item = items[index];
  if (!section || !item) {
    closeEditor(false);
    return;
  }

  editorModal.head.querySelector('.modal-title').textContent =
    `编辑：${item.id ? item.id : `未命名${section.item_label}`}`;
  if (section.module) editorModal.mask.dataset.lockKey = `${section.module}:${item.id || ''}`;

  editorModal.body.textContent = '';
  if (section.module) {
    editorModal.body.appendChild(
      element(
        'p',
        'lock-note lock-banner is-hidden',
        '该任务正在运行，配置已锁定；请等待运行结束后再修改。',
      ),
    );
  }
  const grid = element('div', 'editor-grid');
  for (const field of section.fields || []) {
    const node = renderField(section, item, index, field);
    if (node) grid.appendChild(node);
  }
  editorModal.body.appendChild(grid);

  editorModal.foot.textContent = '';
  if (section.removable) {
    const remove = button('btn btn-danger btn-small', '删除', 'trash', () =>
      removeItem(section, index, item),
    );
    remove.classList.add('lock-sensitive');
    editorModal.foot.appendChild(remove);
  }
  if (section.module) {
    editorModal.foot.appendChild(
      button('btn btn-ghost btn-small', '立即运行', 'play', () => runTask(section, item)),
    );
  }
  editorModal.foot.appendChild(
    button('btn btn-ghost btn-small', '取消', 'close', () => closeEditor()),
  );
  const saveButton = button('btn btn-primary btn-small', '保存', 'save', () => saveEditor());
  saveButton.classList.add('lock-sensitive');
  editorModal.foot.appendChild(saveButton);
}

function toggleEditor(section, index) {
  if (isExpanded(section, index)) closeEditor();
  else openEditor(section, index);
}

function renderListSection(container, section, heading) {
  const items = Array.isArray(state.config[section.key]) ? state.config[section.key] : [];
  const columns = columnsOf(section);

  const wrapper = element('section', 'card');

  const actions = element('div', 'card-actions');
  if (section.module) {
    actions.appendChild(button('btn btn-ghost', '运行所有', 'bolt', () => runAll(section)));
  }
  if (section.addable) {
    actions.appendChild(
      button('btn btn-primary', `添加${section.item_label}`, 'plus', () => addItem(section)),
    );
  }
  wrapper.appendChild(cardHead(heading || `${items.length} 个${section.item_label}`, '', actions));

  const body = element('div', 'card-body');
  if (!items.length) {
    body.appendChild(
      element(
        'p',
        'empty',
        `还没有${section.item_label}，点击右上角「添加${section.item_label}」开始配置`,
      ),
    );
    wrapper.appendChild(body);
    container.appendChild(wrapper);
    return;
  }

  const scroller = element('div', 'table-wrap');
  const table = element('table', 'data-table');

  const thead = element('thead');
  const headRow = element('tr');
  for (const column of columns) headRow.appendChild(element('th', null, column.label));
  const actionHead = element('th', 'col-actions', '操作');
  headRow.appendChild(actionHead);
  thead.appendChild(headRow);
  table.appendChild(thead);

  const tbody = element('tbody');
  items.forEach((item, index) => {
    tbody.appendChild(renderRow(section, item, index, columns));
  });
  table.appendChild(tbody);
  scroller.appendChild(table);
  body.appendChild(scroller);
  wrapper.appendChild(body);
  container.appendChild(wrapper);
}

function renderRow(section, item, index, columns) {
  const row = element('tr', `row${isExpanded(section, index) ? ' is-editing' : ''}`);
  row.dataset.rowKey = `${section.key}#${index}`;
  const key = section.module ? `${section.module}:${item.id || ''}` : '';
  if (section.module) row.dataset.lockKey = key;

  columns.forEach((column, columnIndex) => {
    const cell = element('td');
    if (columnIndex === 0) cell.classList.add('cell-name');
    cell.appendChild(cellContent(section, item, column));
    if (columnIndex === 0 && section.module) {
      cell.appendChild(element('span', 'lock-note is-hidden', '运行中 · 配置已锁定'));
    }
    row.appendChild(cell);
  });

  const actionCell = element('td', 'col-actions');
  const group = element('div', 'cell-actions');

  if (section.module) {
    const running = isRunning(key);
    const play = iconButton(
      'is-play',
      running ? 'refresh' : 'play',
      running ? '正在运行…' : '立即运行',
      () => runTask(section, item),
    );
    play.dataset.runKey = key;
    play.dataset.runTitle = '立即运行（按当前生效的配置执行）';
    play.disabled = running || !item.id;
    if (running) play.classList.add('is-running');
    if (!item.id) play.title = '请先填写任务 ID';
    group.appendChild(play);
    group.appendChild(
      iconButton('is-log', 'file-text', '查看运行日志', () => openTaskLog(section, item)),
    );
  }

  const edit = iconButton(
    'is-edit',
    'pencil',
    isExpanded(section, index) ? '关闭编辑' : '编辑配置',
    () => toggleEditor(section, index),
  );
  edit.classList.add('lock-sensitive');
  group.appendChild(edit);

  if (section.removable) {
    const remove = iconButton('is-delete', 'trash', '删除', () => removeItem(section, index, item));
    remove.classList.add('lock-sensitive');
    group.appendChild(remove);
  }

  actionCell.appendChild(group);
  row.appendChild(actionCell);
  return row;
}

function refToneHash(text) {
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash;
}

function refTone(text) {
  const cached = refToneMap.get(text);
  if (cached) return `tone-${cached}`;
  const used = new Set(refToneMap.values());
  let tone = (refToneHash(text) % REF_TONE_COUNT) + 1;
  for (let step = 0; step < REF_TONE_COUNT && used.has(tone); step += 1) {
    tone = (tone % REF_TONE_COUNT) + 1;
  }
  refToneMap.set(text, tone);
  return `tone-${tone}`;
}

function cellContent(section, item, column) {
  if (column.kind === 'next_run') return nextRunCell(section, item);

  const raw = getPath(item, column.key);
  switch (column.kind) {
    case 'ref': {
      const text = raw == null ? '' : String(raw);
      if (!text) return element('span', 'cell-dim', '—');
      return element('span', `chip-ref ${refTone(text)}`, text);
    }
    case 'cron': {
      const text = raw == null ? '' : String(raw).trim();
      if (!text) return element('span', 'cell-dim', '未设置');
      return element('code', 'mono', text);
    }
    case 'bool': {
      if (raw) return element('span', 'pill pill-live', '是');
      return element('span', 'cell-dim', '否');
    }
    case 'count': {
      const size = Array.isArray(raw) ? raw.length : 0;
      return element('span', size ? null : 'cell-dim', `${size} 项`);
    }
    case 'map': {
      const text = raw == null ? '' : String(raw);
      if (!text) return element('span', 'cell-dim', '—');
      const label = (column.map && column.map[text]) || text;
      const tone = column.tones && column.tones[text];
      return tone
        ? element('span', `chip-ref tone-${tone}`, label)
        : element('span', null, label);
    }
    default: {
      const text = raw == null ? '' : String(raw);
      if (!text) return element('span', 'cell-dim', '—');
      return element('span', null, text);
    }
  }
}

function nextRunCell(section, item) {
  if (!section.module || !item.id) return element('span', 'cell-dim', '—');
  if (!item.cron || !String(item.cron).trim()) return element('span', 'cell-dim', '未设置');

  const cell = element('span', 'mono');
  cell.dataset.nextRun = `${section.module}:${item.id}`;
  const text = nextRunText(section.module, item.id);
  cell.textContent = text || '—';
  if (!text) cell.classList.add('cell-dim');
  return cell;
}

function nextRunText(module, id) {
  const map = (state.runtime && state.runtime.next_runs) || {};
  return map[`${module}:${id}`] || '';
}

function addItem(section) {
  const items = Array.isArray(state.config[section.key]) ? state.config[section.key] : [];
  state.config[section.key] = items;
  items.push(deepClone(section.template || {}));
  openEditor(section, items.length - 1, true);
  markDirty();
}

function removeItem(section, index, item) {
  if (isLocked(section, item)) {
    toast('warn', '该任务正在运行，配置已锁定，请等任务结束后再删除');
    return;
  }
  const label = item && item.id ? item.id : `第 ${index + 1} 个${section.item_label}`;
  if (!window.confirm(`确认删除「${label}」？删除后立即保存并生效。`)) return;
  state.editorSnapshot = null;
  closeEditor(false);
  const items = state.config[section.key] || [];
  items.splice(index, 1);
  markDirty();
  render();
  save();
}


function renderField(section, item, index, field) {
  if (field.visible_when) {
    const value = getPath(item, field.visible_when.field);
    if (value !== field.visible_when.equals) return null;
  }

  const path = fieldPath(section, index, field.key);
  const controlId = `field-${path.replace(/[^a-zA-Z0-9_-]/g, '-')}`;

  const wrapper = element('div', `field field-${field.kind}`);
  if (field.kind === 'libraries' || field.kind === 'list') wrapper.classList.add('field-wide');

  const label = element('label', 'field-label', field.label);
  label.htmlFor = controlId;
  if (field.required) label.appendChild(element('span', 'badge', '必填'));
  wrapper.appendChild(label);

  controlFor(section, item, field, controlId, wrapper);

  if (field.help) wrapper.appendChild(element('p', 'field-help', field.help));
  wrapper.dataset.field = path;
  for (const control of wrapper.querySelectorAll('input, select, textarea, button')) {
    control.classList.add('lock-sensitive');
  }
  return wrapper;
}

function controlFor(section, item, field, controlId, wrapper) {
  const value = getPath(item, field.key);
  const commit = (next) => {
    setPath(item, field.key, next);
    markDirty();
  };

  switch (field.kind) {
    case 'bool': {
      const label = element('label', 'checkbox');
      const input = document.createElement('input');
      input.type = 'checkbox';
      input.id = controlId;
      input.checked = Boolean(value);
      const caption = element('span', null, input.checked ? '已启用' : '已关闭');
      input.addEventListener('change', () => {
        caption.textContent = input.checked ? '已启用' : '已关闭';
        commit(input.checked);
      });
      label.appendChild(input);
      label.appendChild(caption);
      wrapper.appendChild(label);
      return;
    }
    case 'number': {
      const input = textInput(field, controlId, value, 'number');
      input.addEventListener('input', () => {
        if (input.value.trim() === '') {
          commit(0);
          return;
        }
        const parsed = Number(input.value);
        if (Number.isFinite(parsed)) commit(parsed);
      });
      wrapper.appendChild(input);
      return;
    }
    case 'select': {
      const select = document.createElement('select');
      select.className = 'select';
      select.id = controlId;
      if (!field.required) {
        const option = document.createElement('option');
        option.value = '';
        option.textContent = '（未选择）';
        select.appendChild(option);
      }
      for (const option of optionsOf(field)) {
        const node = document.createElement('option');
        node.value = option.value;
        node.textContent = option.label;
        select.appendChild(node);
      }
      select.value = value == null ? '' : String(value);
      select.addEventListener('change', () => {
        commit(select.value === '' ? null : select.value);
        if (hasDependents(section, field.key)) render();
      });
      wrapper.appendChild(select);
      return;
    }
    case 'secret': {
      const row = element('div', 'input-row');
      const input = textInput(field, controlId, value, 'password');
      const toggle = element('button', 'btn btn-ghost btn-small', '显示');
      toggle.type = 'button';
      toggle.addEventListener('click', () => {
        const hidden = input.type === 'password';
        input.type = hidden ? 'text' : 'password';
        toggle.textContent = hidden ? '隐藏' : '显示';
      });
      input.addEventListener('input', () =>
        commit(field.keep_empty ? input.value.trim() : emptyToNull(input.value)),
      );
      row.appendChild(input);
      row.appendChild(toggle);
      wrapper.appendChild(row);
      return;
    }
    case 'cron': {
      const row = element('div', 'input-row');
      const input = textInput(field, controlId, value, 'text');
      input.addEventListener('input', () => {
        commit(field.nullable ? emptyToNull(input.value) : input.value.trim());
      });
      const dice = element('button', 'btn btn-ghost btn-small', '随机');
      dice.type = 'button';
      dice.title = '生成每天 00:00–23:59 内随机时刻的表达式';
      dice.addEventListener('click', () => {
        const next = randomDailyCron(input.value);
        input.value = next;
        commit(next);
        toast('ok', `已生成随机定时：${next}`);
      });
      row.appendChild(input);
      row.appendChild(dice);
      wrapper.appendChild(row);
      return;
    }
    case 'list': {
      const input = textInput(field, controlId, (Array.isArray(value) ? value : []).join(', '), 'text');
      input.addEventListener('input', () => {
        const list = input.value
          .split(',')
          .map((entry) => entry.trim())
          .filter((entry) => entry !== '');
        commit(list);
      });
      wrapper.appendChild(input);
      return;
    }
    case 'alist_path': {
      const row = element('div', 'input-row');
      const input = textInput(field, controlId, value, 'text');
      input.addEventListener('input', () => {
        commit(input.value.trim());
      });
      row.appendChild(input);
      row.appendChild(
        button('btn btn-ghost btn-small', '浏览', 'folder', () =>
          openAlistBrowser(item, field, input),
        ),
      );
      wrapper.appendChild(row);
      return;
    }
    case 'libraries': {
      wrapper.appendChild(librariesControl(item, field));
      return;
    }
    case 'resolution': {
      wrapper.appendChild(resolutionControl(item, field, controlId));
      return;
    }
    default: {
      const input = textInput(field, controlId, value, 'text');
      input.addEventListener('input', () => {
        commit(field.nullable ? emptyToNull(input.value) : input.value.trim());
      });
      wrapper.appendChild(input);
    }
  }
}

function randomDailyCron(current) {
  const existing = current == null ? '' : String(current).trim();
  const pick = () => `0 ${Math.floor(Math.random() * 60)} ${Math.floor(Math.random() * 24)} * * *`;
  for (let attempt = 0; attempt < 8; attempt += 1) {
    const next = pick();
    if (next !== existing) return next;
  }
  return pick();
}

function textInput(field, controlId, value, type) {
  const input = document.createElement('input');
  input.className = 'input';
  input.id = controlId;
  input.type = type;
  if (field.placeholder) input.placeholder = field.placeholder;
  if (field.min != null) input.min = field.min;
  if (field.max != null) input.max = field.max;
  if (field.step != null) input.step = field.step;
  input.value = value == null ? '' : String(value);
  return input;
}

function optionsOf(field) {
  if (Array.isArray(field.options)) return field.options;
  if (field.options_from) {
    const items = state.config[field.options_from] || [];
    return items.map((entry) => ({
      value: entry.id || '',
      label: entry.id || '（未命名）',
    }));
  }
  return [];
}

function hasDependents(section, key) {
  return (section.fields || []).some((field) => field.visible_when && field.visible_when.field === key);
}

function librariesControl(item, field) {
  const wrapper = element('div');
  const fields = state.schema.library_fields || [];
  const rows = Array.isArray(item[field.key]) ? item[field.key] : [];
  if (!Array.isArray(item[field.key])) item[field.key] = rows;

  const table = document.createElement('table');
  table.className = 'lib-table';

  const thead = document.createElement('thead');
  const headRow = document.createElement('tr');
  for (const libField of fields) headRow.appendChild(element('th', null, libField.label));
  headRow.appendChild(element('th', null, '操作'));
  thead.appendChild(headRow);
  table.appendChild(thead);

  const tbody = document.createElement('tbody');
  rows.forEach((row, rowIndex) => {
    const tr = document.createElement('tr');
    for (const libField of fields) {
      const td = document.createElement('td');
      if (libField.kind === 'select') {
        const select = document.createElement('select');
        select.className = 'select';
        for (const option of libField.options || []) {
          const node = document.createElement('option');
          node.value = option.value;
          node.textContent = option.label;
          select.appendChild(node);
        }
        select.value = row[libField.key] || (libField.options && libField.options[0] ? libField.options[0].value : '');
        select.addEventListener('change', () => {
          row[libField.key] = select.value;
          markDirty();
        });
        td.appendChild(select);
      } else {
        const input = textInput(libField, '', row[libField.key] == null ? '' : row[libField.key], 'text');
        input.addEventListener('input', () => {
          row[libField.key] = input.value;
          markDirty();
        });
        td.appendChild(input);
      }
      tr.appendChild(td);
    }

    const actionCell = document.createElement('td');
    actionCell.appendChild(
      button('btn btn-danger btn-small', '移除', null, () => {
        item[field.key].splice(rowIndex, 1);
        markDirty();
        render();
      }),
    );
    tr.appendChild(actionCell);
    tbody.appendChild(tr);
  });
  table.appendChild(tbody);
  wrapper.appendChild(table);

  const actions = element('div', 'lib-actions');
  actions.appendChild(
    button('btn btn-ghost btn-small', '新增媒体库', 'plus', () => {
      item[field.key].push({ name: '', title: '', subtitle: '', sort: 'date_last_content_added' });
      markDirty();
      render();
    }),
  );
  wrapper.appendChild(actions);
  return wrapper;
}

function resolutionControl(item, field, controlId) {
  const wrapper = element('div', 'resolution');
  const current = getPath(item, field.key);
  const custom = current != null && typeof current === 'object';
  const presets = state.schema.resolution_presets || [];

  const select = document.createElement('select');
  select.className = 'select';
  select.id = controlId;
  for (const preset of presets) {
    const node = document.createElement('option');
    node.value = preset.value;
    node.textContent = preset.label;
    select.appendChild(node);
  }
  const customOption = document.createElement('option');
  customOption.value = 'custom';
  customOption.textContent = '自定义尺寸';
  select.appendChild(customOption);
  select.value = custom ? 'custom' : typeof current === 'string' ? current : '1080p';

  const dims = element('div', `resolution-dims${custom ? '' : ' is-hidden'}`);
  const widthInput = textInput({ min: 1 }, '', custom ? current.width : 1920, 'number');
  const heightInput = textInput({ min: 1 }, '', custom ? current.height : 1080, 'number');
  const writeDimensions = () => {
    const width = Number(widthInput.value);
    const height = Number(heightInput.value);
    if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) return;
    setPath(item, field.key, { width: Math.round(width), height: Math.round(height) });
    markDirty();
  };
  widthInput.addEventListener('input', writeDimensions);
  heightInput.addEventListener('input', writeDimensions);
  dims.appendChild(widthInput);
  dims.appendChild(element('span', 'muted', '×'));
  dims.appendChild(heightInput);

  select.addEventListener('change', () => {
    if (select.value === 'custom') {
      const base = custom ? current : { width: 1920, height: 1080 };
      setPath(item, field.key, { width: base.width, height: base.height });
    } else {
      setPath(item, field.key, select.value);
    }
    markDirty();
    render();
  });

  wrapper.appendChild(select);
  wrapper.appendChild(dims);
  return wrapper;
}


let browserClose = null;

function closeAlistBrowser() {
  if (!browserClose) return;
  const dispose = browserClose;
  browserClose = null;
  dispose();
}

function openAlistBrowser(item, field, input) {
  const alistId = String(getPath(item, field.alist_ref || 'alist') || '').trim();
  if (!alistId) {
    toast('warn', '请先在上面选择 AList 客户端，再来浏览目录');
    return;
  }

  closeAlistBrowser();

  let disposed = false;
  const pendingRequests = new Set();

  let currentPath = String(input.value || '').trim() || '/';
  let parentPath = null;

  const mask = element('div', 'modal-mask');
  const modal = element('div', 'modal');

  const head = element('div', 'modal-head');
  head.appendChild(element('span', 'modal-title', '选择 AList 目录'));
  const pathLabel = element('span', 'modal-path', '/');
  head.appendChild(pathLabel);
  head.appendChild(iconButton('', 'close', '关闭', () => closeAlistBrowser()));
  modal.appendChild(head);

  const body = element('div', 'modal-body');
  modal.appendChild(body);

  const foot = element('div', 'modal-foot');
  const up = button('btn btn-ghost btn-small', '上一级', 'chevron-up', () => {
    if (parentPath) load(parentPath);
  });
  up.disabled = true;
  foot.appendChild(up);
  foot.appendChild(button('btn btn-ghost btn-small', '取消', null, () => closeAlistBrowser()));
  foot.appendChild(
    button('btn btn-primary btn-small', '选择当前目录', 'check', () => {
      input.value = currentPath;
      input.dispatchEvent(new Event('input'));
      closeAlistBrowser();
    }),
  );
  modal.appendChild(foot);

  mask.appendChild(modal);
  document.body.appendChild(mask);

  const onKeydown = (event) => {
    if (event.key === 'Escape') closeAlistBrowser();
  };
  const onMaskClick = (event) => {
    if (event.target === mask) closeAlistBrowser();
  };

  window.addEventListener('keydown', onKeydown);
  mask.addEventListener('click', onMaskClick);

  browserClose = () => {
    disposed = true;
    for (const controller of pendingRequests) controller.abort();
    pendingRequests.clear();
    window.removeEventListener('keydown', onKeydown);
    mask.remove();
  };

  let loading = false;

  async function load(path) {
    if (disposed || loading) return;
    loading = true;
    const controller = new AbortController();
    pendingRequests.add(controller);
    const timer = window.setTimeout(() => controller.abort(), BROWSE_TIMEOUT);

    body.textContent = '';
    body.appendChild(element('p', 'modal-hint', '正在读取目录…'));

    try {
      const response = await fetch('/api/browse', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-AutoFilm-Request': '1' },
        body: JSON.stringify({ alist: alistId, path }),
        signal: controller.signal,
      });
      const data = await response.json().catch(() => ({}));
      if (disposed) return;
      if (redirectIfUnauthorized(response)) return;
      if (!response.ok) throw new Error(data.message || `读取目录失败（HTTP ${response.status}）`);

      currentPath = data.path || path;
      parentPath = data.parent || null;
      pathLabel.textContent = currentPath;
      pathLabel.title = currentPath;
      up.disabled = !parentPath;

      body.textContent = '';
      const entries = Array.isArray(data.entries) ? data.entries : [];
      if (!entries.length) {
        body.appendChild(element('p', 'modal-hint', '该目录下没有子目录'));
        return;
      }
      for (const entry of entries) {
        const node = element('button', 'dir-item');
        node.type = 'button';
        node.appendChild(icon('folder', 'icon-sm'));
        node.appendChild(element('span', null, entry.name));
        node.addEventListener('click', () => load(entry.path));
        body.appendChild(node);
      }
    } catch (err) {
      if (disposed) return;
      body.textContent = '';
      body.appendChild(
        element(
          'p',
          'modal-error',
          err.name === 'AbortError' ? '读取目录超时，请重试' : err.message,
        ),
      );
    } finally {
      window.clearTimeout(timer);
      pendingRequests.delete(controller);
      loading = false;
    }
  }

  load(currentPath);
}


let taskLogClose = null;

const LOG_LINE_RE = /^(\d{2}-\d{2} \d{2}:\d{2}:\d{2})\s+(?:(\[(?:ERROR|WARN|DEBUG|TRACE)\])\s+)?([\s\S]*)$/;

const LOG_OP_RULES = [
  { className: 'log-op-delete', pattern: /^删除/ },
  { className: 'log-op-fetch', pattern: /^(下载|复制)/ },
  { className: 'log-op-make', pattern: /^(生成|更新|写入)/ },
];

const LOG_BOTTOM_TOLERANCE = 18;

function logOpRule(message) {
  return LOG_OP_RULES.find((rule) => rule.pattern.test(message)) || null;
}

function renderLogLine(line) {
  const node = element('div', 'log-line');
  const matched = LOG_LINE_RE.exec(line);
  if (!matched) {
    node.textContent = line;
    return node;
  }

  const [, time, tag, message] = matched;
  node.appendChild(element('span', 'log-time', `${time} `));
  if (tag) {
    const level = tag.slice(1, -1).toLowerCase();
    node.appendChild(element('span', `log-tag log-tag-${level}`, `${tag} `));
  }

  const rule = logOpRule(message);
  if (!rule) {
    node.appendChild(document.createTextNode(message));
    return node;
  }

  node.classList.add(rule.className);
  const next = message.charAt(2);
  const colon = next === ':' || next === '：' ? next : '';
  node.appendChild(element('span', 'log-op', `${message.slice(0, 2)}${colon}`));
  node.appendChild(document.createTextNode(message.slice(2 + colon.length)));
  return node;
}

function closeTaskLog() {
  if (!taskLogClose) return;
  const dispose = taskLogClose;
  taskLogClose = null;
  dispose();
}

function openTaskLog(section, item) {
  const module = section.module;
  const id = String(item.id || '').trim();
  if (!module || !id) {
    toast('warn', '任务还没有 ID，请先编辑填写任务 ID 后再查看日志');
    return;
  }

  closeTaskLog();
  closeEditor();

  let disposed = false;
  let lastLines = null;
  let running = false;
  let inFlight = false;
  const logAbort = new AbortController();

  const mask = element('div', 'modal-mask');
  const modal = element('div', 'modal modal-log');

  const head = element('div', 'modal-head');
  head.appendChild(element('span', 'modal-title', `运行日志 · ${id}`));
  const status = element('span', 'pill log-status', '加载中…');
  head.appendChild(status);
  head.appendChild(iconButton('', 'close', '关闭', () => closeTaskLog()));
  modal.appendChild(head);

  const body = element('div', 'modal-body log-body');
  modal.appendChild(body);

  const foot = element('div', 'modal-foot');
  foot.appendChild(button('btn btn-ghost btn-small', '刷新', 'refresh', () => refresh()));
  foot.appendChild(button('btn btn-primary btn-small', '关闭', null, () => closeTaskLog()));
  modal.appendChild(foot);

  mask.appendChild(modal);
  document.body.appendChild(mask);

  function renderLines(lines) {
    const atBottom = body.scrollTop + body.clientHeight >= body.scrollHeight - LOG_BOTTOM_TOLERANCE;
    body.textContent = '';
    if (!lines.length) {
      body.appendChild(
        element('p', 'modal-hint', '暂无运行日志，运行一次任务后即可在这里查看。'),
      );
      return;
    }
    const list = element('div', 'log-lines');
    for (const line of lines) {
      list.appendChild(renderLogLine(line));
    }
    body.appendChild(list);
    if (atBottom) body.scrollTop = body.scrollHeight;
  }

  function updateStatus() {
    status.className = running ? 'pill pill-live log-status' : 'pill log-status';
    status.textContent = running
      ? '运行中 · 自动刷新'
      : `共 ${lastLines.length} 行 · 最多保留 1024 行`;
  }

  async function refresh() {
    if (disposed || inFlight) return;
    inFlight = true;
    try {
      const { response, data } = await requestTaskLog(module, id, logAbort.signal);
      if (disposed) return;
      if (!response.ok) {
        throw new Error(data.message || `读取日志失败（HTTP ${response.status}）`);
      }
      const lines = Array.isArray(data.lines) ? data.lines.map(String) : [];
      const changed =
        lastLines === null ||
        lines.length !== lastLines.length ||
        lines.some((line, index) => line !== lastLines[index]);
      lastLines = lines;
      running = Boolean(data.running) || isRunning(`${module}:${id}`);
      if (changed) renderLines(lines);
      updateStatus();
    } catch (err) {
      if (disposed) return;
      body.textContent = '';
      body.appendChild(
        element(
          'p',
          'modal-error',
          err.name === 'AbortError' ? '读取日志超时，正在重试…' : err.message,
        ),
      );
    } finally {
      inFlight = false;
    }
  }

  const onKeydown = (event) => {
    if (event.key === 'Escape') closeTaskLog();
  };
  const onMaskClick = (event) => {
    if (event.target === mask) closeTaskLog();
  };
  window.addEventListener('keydown', onKeydown);
  mask.addEventListener('click', onMaskClick);

  const timer = window.setInterval(refresh, TASK_LOG_POLL_INTERVAL);
  taskLogClose = () => {
    disposed = true;
    logAbort.abort();
    window.clearInterval(timer);
    window.removeEventListener('keydown', onKeydown);
    mask.remove();
  };

  refresh();
}


function isRunning(key) {
  if (!key || key.endsWith(':')) return false;
  if (state.pending.has(key)) return true;
  return ((state.runtime && state.runtime.running) || []).includes(key);
}

function anyRunning() {
  if (state.pending.size) return true;
  return ((state.runtime && state.runtime.running) || []).length > 0;
}

function syncRunButtons() {
  for (const node of document.querySelectorAll('[data-run-key]')) {
    const key = node.dataset.runKey || '';
    const running = isRunning(key);
    node.classList.toggle('is-running', running);
    node.disabled = running || key.endsWith(':');
    node.title = running ? '正在运行…' : node.dataset.runTitle || '立即运行';
    node.textContent = '';
    node.appendChild(icon(running ? 'refresh' : 'play', 'icon-sm'));
    node.setAttribute('aria-label', node.title);
  }
}

function syncNextRuns() {
  for (const node of document.querySelectorAll('[data-next-run]')) {
    const [module, id] = String(node.dataset.nextRun).split(':');
    const text = nextRunText(module, id);
    node.textContent = text || '—';
    node.classList.toggle('cell-dim', !text);
  }
}

function syncRuntimeUi() {
  syncRunButtons();
  syncNextRuns();
  syncLocks();
  syncMediaWarpStatus();
}

async function runTask(section, item) {
  if (!section.module) return;
  if (!item.id) {
    toast('warn', '任务还没有 ID，请先编辑填写任务 ID 后再运行');
    return;
  }

  const key = `${section.module}:${item.id}`;
  if (isRunning(key)) {
    toast('warn', '该任务正在运行，请等待本次执行结束');
    return;
  }

  state.pending.add(key);
  syncRunButtons();

  try {
    const { response, data } = await requestRun(section.module, item.id);
    if (!response.ok) {
      state.pending.delete(key);
      syncRunButtons();
      toast('error', data.message || `触发失败（HTTP ${response.status}）`);
      return;
    }
    toast('ok', data.message || '已触发任务');
    startPolling();
  } catch (err) {
    state.pending.delete(key);
    syncRunButtons();
    toast('error', `触发失败：${err.message}`);
  }
}

async function runAll(section) {
  if (!section.module) return;
  try {
    const { response, data } = await requestRunAll(section.module);
    if (!response.ok) {
      toast('error', data.message || `触发失败（HTTP ${response.status}）`);
      return;
    }
    toast('ok', data.message || '已触发全部任务');
    const items = state.config[section.key] || [];
    for (const item of items) {
      if (item.id) state.pending.add(`${section.module}:${item.id}`);
    }
    syncRunButtons();
    startPolling();
  } catch (err) {
    toast('error', `触发失败：${err.message}`);
  }
}

function startPolling() {
  if (state.pollTimer != null) return;
  state.pollTimer = window.setInterval(pollRuntime, POLL_INTERVAL);
  state.pollKick = window.setTimeout(pollRuntime, 900);
}

function stopPolling() {
  if (state.pollTimer == null) return;
  window.clearInterval(state.pollTimer);
  window.clearTimeout(state.pollKick);
  state.pollTimer = null;
  state.pollKick = null;
}

async function pollRuntime() {
  try {
    const response = await fetch('/api/runtime', {
      headers: { Accept: 'application/json' },
      cache: 'no-store',
    });
    if (redirectIfUnauthorized(response)) return;
    if (response.ok) {
      const data = await response.json();
      state.runtime = data.runtime || {};

      const running = state.runtime.running || [];
      for (const key of Array.from(state.pending)) {
        if (running.includes(key)) state.pending.delete(key);
      }
      syncRuntimeUi();

      const versionChanged =
        (data.version != null && data.version !== state.version) ||
        (data.web_version != null && data.web_version !== state.webVersion);
      if (versionChanged && !state.dirty && !state.saving && !editorModal) {
        await refresh();
      }
    }
  } catch (err) {
  }

  if (state.pending.size) {
    state.pendingTimer = (state.pendingTimer || 0) + 1;
    if (state.pendingTimer * POLL_INTERVAL > 20000) {
      state.pending.clear();
      state.pendingTimer = 0;
      syncRunButtons();
    }
  } else {
    state.pendingTimer = 0;
  }
}


const SAVE_STATUS_TEXT = {
  saved: '全部更改已实时生效',
  dirty: '有未保存的改动',
  saving: '保存中…',
  error: '保存失败',
  invalid: '校验未通过，请修正后再保存',
  locked: '任务运行中，配置已锁定',
};

function setSaveStatus(kind, text) {
  const node = byId('save-status');
  state.saveState = kind;
  if (!node) return;
  node.className = `save-status save-status-${kind}`;
  node.textContent = text || SAVE_STATUS_TEXT[kind] || SAVE_STATUS_TEXT.saved;
}

function syncDirty() {
  state.dirty =
    JSON.stringify(businessPayload()) !== state.savedBusiness ||
    JSON.stringify(webPayload()) !== state.savedWeb;
  setSaveStatus(state.dirty ? 'dirty' : 'saved');
  updateChrome();
}

function markDirty() {
  state.dirty = true;
  setSaveStatus('dirty');
}

function isLocked(section, item) {
  if (!section || !section.module || !item || !item.id) return false;
  return isRunning(`${section.module}:${item.id}`);
}

function syncLocks() {
  for (const root of document.querySelectorAll('[data-lock-key]')) {
    const key = root.dataset.lockKey || '';
    const locked = !key.endsWith(':') && isRunning(key);
    root.classList.toggle('is-locked', locked);
    for (const note of root.querySelectorAll('.lock-note')) {
      note.classList.toggle('is-hidden', !locked);
    }
    for (const node of root.querySelectorAll('.lock-sensitive')) {
      if (node.dataset.baseDisabled == null) {
        node.dataset.baseDisabled = node.disabled ? 'true' : 'false';
      }
      node.disabled = locked || node.dataset.baseDisabled === 'true';
    }
  }
}

function clearFieldErrors() {
  for (const node of document.querySelectorAll('.field.is-invalid')) {
    node.classList.remove('is-invalid');
  }
  for (const node of document.querySelectorAll('.field-error')) {
    node.remove();
  }
  for (const node of document.querySelectorAll('.item-card.is-invalid')) {
    node.classList.remove('is-invalid');
  }
}

function revealErrorFields(errors) {
  for (const error of errors) {
    const match = /^([A-Za-z0-9_]+)\[(\d+)\]/.exec(error.field || '');
    if (!match) continue;
    const section = allSections().find((item) => item.key === match[1]);
    const index = Number(match[2]);
    if (!section || !(state.config[match[1]] || [])[index]) continue;
    if (isExpanded(section, index)) return false;
    openEditor(section, index);
    return true;
  }
  return false;
}

function applyErrors(errors) {
  clearFieldErrors();
  let first = null;
  for (const error of errors) {
    const container = document.querySelector(`[data-field="${error.field}"]`);
    if (!container) continue;
    revealMediaWarpGroupFor(container);
    container.classList.add('is-invalid');
    const row = container.closest('tr');
    if (row) row.classList.add('is-invalid');
    container.appendChild(element('p', 'field-error', error.message));
    if (!first) first = container;
  }
  if (first) first.scrollIntoView({ behavior: 'smooth', block: 'center' });

  const details = errors.map((error) => (error.field ? `${error.field}：${error.message}` : error.message));
  showAlert('error', `配置校验未通过（${errors.length} 处问题），已定位到具体字段`, details);
}


function setBusy(busy) {
  if (busy) setSaveStatus('saving');
  else if (state.saveState === 'saving') syncDirty();
}

function reportSaveFailure(response, data, label) {
  const message = data.message || `${label}保存失败（HTTP ${response.status}）`;

  if (response.status === 423) {
    setSaveStatus('locked', message);
    showAlert('error', message);
    toast('error', message);
    return;
  }
  if (response.status === 409) {
    setSaveStatus('error', '配置版本冲突');
    showAlert('error', message);
    toast('error', `${label}已被其它会话或外部文件修改，请刷新页面后重试`);
    return;
  }
  if (Array.isArray(data.errors) && data.errors.length) {
    setSaveStatus('invalid', '校验未通过，请修正后再保存');
    if (revealErrorFields(data.errors)) render();
    applyErrors(data.errors);
    toast('error', data.message || `${label}校验未通过`);
    return;
  }
  setSaveStatus('error', '保存失败');
  showAlert('error', message);
  toast('error', message);
}

async function save() {
  if (state.saving) return false;

  const businessDirty = JSON.stringify(businessPayload()) !== state.savedBusiness;
  const webDirty = JSON.stringify(webPayload()) !== state.savedWeb;
  if (!businessDirty && !webDirty) {
    syncDirty();
    toast('warn', '没有需要保存的改动');
    return true;
  }

  state.saving = true;
  setBusy(true);
  clearAlert();

  try {
    const notes = [];
    const okNotes = [];
    let businessOk = false;
    let webOk = false;

    if (businessDirty) {
      const { response, data } = await requestSave({
        base_version: state.version,
        config: businessPayload(),
      });
      if (!response.ok) {
        reportSaveFailure(response, data, '业务配置');
        return false;
      }
      businessOk = true;
      state.version = data.version;
      state.savedBusiness = JSON.stringify(businessPayload());
      notes.push(...((data.report && data.report.warnings) || []));
      okNotes.push(...((data.report && data.report.notes) || []));
    }

    if (webDirty) {
      const { response, data } = await requestSaveWeb({
        base_version: state.webVersion,
        web: webPayload(),
      });
      if (!response.ok) {
        reportSaveFailure(response, data, '面板配置');
        return false;
      }
      webOk = true;
      state.webVersion = data.version;
      state.savedWeb = JSON.stringify(webPayload());
      notes.push(...((data.report && data.report.warnings) || []));
      okNotes.push(...((data.report && data.report.notes) || []));
    }

    syncDirty();
    toast('ok', businessOk && webOk ? '两份配置已保存并实时生效' : '配置已保存并实时生效');
    for (const note of okNotes) toast('ok', note);
    if (notes.length) {
      for (const note of notes) toast('warn', note);
      showAlert('warn', '配置已保存并实时生效', notes);
    }
    return true;
  } catch (err) {
    const message = `保存失败：${err.message}`;
    setSaveStatus('error', '保存失败');
    showAlert('error', message);
    toast('error', message);
    return false;
  } finally {
    state.saving = false;
    setBusy(false);
  }
}

async function saveEditor() {
  const ok = await save();
  if (!ok) return;
  state.editorSnapshot = null;
  closeEditor();
}


const REVEAL_SELECTOR = '.content > .card, .content > .segmented';
let revealObserver = null;

function setupReveal() {
  if (!('IntersectionObserver' in window)) return;
  if (window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  document.documentElement.classList.add('has-reveal');
  revealObserver = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        entry.target.classList.add('is-in');
        revealObserver.unobserve(entry.target);
      }
    },
    { rootMargin: '0px 0px -6% 0px', threshold: 0.06 },
  );
}

function revealOnScroll() {
  if (!revealObserver) return;
  const viewport = window.innerHeight || document.documentElement.clientHeight || 0;
  let index = 0;
  for (const node of document.querySelectorAll(REVEAL_SELECTOR)) {
    node.classList.add('reveal');
    node.classList.remove('is-in');
    if (!viewport || node.getBoundingClientRect().top < viewport * 0.94) {
      node.classList.add('is-in');
      continue;
    }
    node.style.setProperty('--reveal-delay', `${Math.min(index, 4) * 60}ms`);
    index += 1;
    revealObserver.observe(node);
  }
}


function bindChrome() {
  byId('btn-theme').addEventListener('click', toggleTheme);
  const logoutButton = byId('btn-logout');
  logoutButton.appendChild(icon('logout'));
  logoutButton.title = '退出登录';
  logoutButton.addEventListener('click', logout);
  window.addEventListener('hashchange', () => {
    const key = activeFromHash();
    if (key !== state.active) {
      state.active = key;
      state.tab = '';
      closeEditor(false);
      renderNav();
      render();
      return;
    }
    render();
  });
  window.addEventListener('beforeunload', (event) => {
    if (!state.dirty) return;
    event.preventDefault();
    event.returnValue = '';
  });
}

async function boot() {
  loadTheme();
  bindChrome();
  setupReveal();
  try {
    applyState(await requestState());
  } catch (err) {
    showAlert('error', err.message);
  }
}

boot();

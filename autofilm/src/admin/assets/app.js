'use strict';

import { button, element, icon, iconButton } from './util.js';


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
  /** 已提交但尚未被服务器运行记录确认终态的任务：key → run_id（响应前为 null）。 */
  pending: new Map(),
  bootId: null,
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



// 弹窗的无障碍语义与焦点管理。
// 六个弹窗各自手写过挂载逻辑，这里统一补上 role/aria-modal/焦点陷阱/关闭回焦，
// 避免「键盘用户 Tab 进到遮罩后面的侧栏」这类问题。
const dialogOpeners = new WeakMap();
let dialogSeq = 0;

function setupDialog(mask, modal) {
  const title = modal.querySelector('.modal-title');
  if (title) {
    if (!title.id) {
      dialogSeq += 1;
      title.id = `dialog-title-${dialogSeq}`;
    }
    modal.setAttribute('aria-labelledby', title.id);
  }
  modal.setAttribute('role', 'dialog');
  modal.setAttribute('aria-modal', 'true');
  if (!modal.hasAttribute('tabindex')) modal.tabIndex = -1;

  dialogOpeners.set(mask, document.activeElement);

  const focusables = () =>
    Array.from(
      modal.querySelectorAll(
        'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((node) => !node.disabled && node.getClientRects().length > 0);

  // 节点刚挂到 body，某些浏览器此帧还判定为不可见，延后一帧再聚焦。
  const initial = focusables()[0] || modal;
  window.requestAnimationFrame(() => {
    if (document.contains(modal)) initial.focus({ preventScroll: true });
  });

  mask.addEventListener('keydown', (event) => {
    if (event.key !== 'Tab') return;
    const items = focusables();
    if (!items.length) {
      event.preventDefault();
      modal.focus();
      return;
    }
    const head = items[0];
    const tail = items[items.length - 1];
    if (event.shiftKey && (document.activeElement === head || document.activeElement === modal)) {
      event.preventDefault();
      tail.focus();
    } else if (!event.shiftKey && document.activeElement === tail) {
      event.preventDefault();
      head.focus();
    }
  });
}

function teardownDialog(mask) {
  const opener = dialogOpeners.get(mask);
  if (opener && typeof opener.focus === 'function' && document.contains(opener)) {
    opener.focus({ preventScroll: true });
  }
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

const DEFAULT_REQUEST_TIMEOUT = 20000;
// 保存要等配置内核应用（MediaWarp 重启最长 45s + 健康检查），客户端超时留出余量，
// 否则用户看到「保存失败」时配置其实已经写入并重启成功了。
const SAVE_REQUEST_TIMEOUT = 90000;

/**
 * 统一的 JSON 请求：超时、外部取消与错误归一化只在这里做一次。
 * 超时抛 TimeoutError 而不是 AbortError，调用方才能区分「用户关掉弹窗」与「服务端太慢」。
 */
async function fetchJson(path, options = {}) {
  const {
    method = 'GET',
    body,
    timeout = DEFAULT_REQUEST_TIMEOUT,
    signal: externalSignal,
    headers,
    // 只有 /api/state 走条件请求（ETag → 304）；其余一律绕过缓存。
    cache = 'no-store',
  } = options;
  const controller = new AbortController();
  let timedOut = false;
  const timer =
    timeout > 0
      ? window.setTimeout(() => {
          timedOut = true;
          controller.abort();
        }, timeout)
      : null;
  const onExternalAbort = () => controller.abort();
  if (externalSignal) {
    if (externalSignal.aborted) controller.abort();
    else externalSignal.addEventListener('abort', onExternalAbort, { once: true });
  }
  try {
    const response = await fetch(path, {
      method,
      headers: {
        Accept: 'application/json',
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
        ...(headers || {}),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      cache,
      signal: controller.signal,
    });
    if (redirectIfUnauthorized(response)) return { response, data: {} };
    const data = await response.json().catch(() => ({}));
    return { response, data };
  } catch (err) {
    if (timedOut) {
      const timeoutError = new Error(`请求超时（${Math.round(timeout / 1000)} 秒未响应）`);
      timeoutError.name = 'TimeoutError';
      throw timeoutError;
    }
    throw err;
  } finally {
    if (timer != null) window.clearTimeout(timer);
    if (externalSignal) externalSignal.removeEventListener('abort', onExternalAbort);
  }
}

async function requestState() {
  const { response, data } = await fetchJson('/api/state', { cache: 'no-cache' });
  if (!response.ok) throw new Error(`加载面板数据失败（HTTP ${response.status}）`);
  if (!data || typeof data !== 'object' || !data.schema) {
    throw new Error('面板数据格式异常，请刷新页面重试');
  }
  return data;
}

async function requestSave(payload) {
  return fetchJson('/api/config', {
    method: 'PUT',
    body: payload,
    timeout: SAVE_REQUEST_TIMEOUT,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}

async function requestSaveWeb(payload) {
  return fetchJson('/api/web', {
    method: 'PUT',
    body: payload,
    timeout: SAVE_REQUEST_TIMEOUT,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}

async function requestMediaWarpPreview() {
  return fetchJson('/api/mediawarp/preview');
}

async function requestMediaWarpAction(action) {
  return fetchJson(`/api/mediawarp/${action}`, {
    method: 'POST',
    body: {},
    timeout: SAVE_REQUEST_TIMEOUT,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}

async function requestRun(module, id) {
  return fetchJson('/api/run', {
    method: 'POST',
    body: { module, id },
    timeout: SAVE_REQUEST_TIMEOUT,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}

async function requestRunAll(module) {
  return fetchJson('/api/run-all', {
    method: 'POST',
    body: { module },
    timeout: SAVE_REQUEST_TIMEOUT,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}

async function requestTaskLog(module, id, externalSignal, since) {
  return fetchJson('/api/task-log', {
    method: 'POST',
    body: since == null ? { module, id } : { module, id, since },
    timeout: TASK_LOG_TIMEOUT,
    signal: externalSignal,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}

async function requestMediaWarpLog(source, externalSignal, since) {
  return fetchJson('/api/mediawarp/log', {
    method: 'POST',
    body: since == null ? { source } : { source, since },
    timeout: TASK_LOG_TIMEOUT,
    signal: externalSignal,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}


async function requestPlugins() {
  const { response, data } = await fetchJson('/api/plugins');
  if (!response.ok) throw new Error(`加载插件配置失败（HTTP ${response.status}）`);
  return data;
}

async function requestPluginRuntime() {
  const { response, data } = await fetchJson('/api/plugins/runtime');
  if (!response.ok) throw new Error(`读取插件运行状态失败（HTTP ${response.status}）`);
  return data;
}

async function requestPluginSave(payload) {
  return fetchJson('/api/plugins/strm-url-switch', {
    method: 'PUT',
    body: payload,
    timeout: SAVE_REQUEST_TIMEOUT,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}

async function requestPluginAction(action, taskIds) {
  return fetchJson(`/api/plugins/strm-url-switch/${action}`, {
    method: 'POST',
    body: { task_ids: taskIds },
    timeout: SAVE_REQUEST_TIMEOUT,
    headers: { 'X-AutoFilm-Request': '1' },
  });
}


function applyState(data) {
  state.app = data.app || {};
  state.schema = data.schema;
  state.version = data.version || 0;
  state.webVersion = data.web_version || 0;
  // /api/state 不再携带 runtime；缺失时保留上一轮的值，避免刷新把状态清空。
  state.runtime = data.runtime || state.runtime || {};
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
    // 版本变化触发的重建不应该让长页面跳回顶部。
    const scroll = window.scrollY;
    applyState(await requestState());
    if (scroll > 0) window.scrollTo({ top: scroll, behavior: 'auto' });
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
  const current = state.active === key;
  const node = element('button', `nav-item${current ? ' is-active' : ''}`, label);
  node.type = 'button';
  // 只有 class 的话，屏幕阅读器读不出「当前分区」是哪一项。
  if (current) node.setAttribute('aria-current', 'page');
  node.addEventListener('click', () => setActive(key));
  return node;
}

function defaultSectionKey() {
  const sections = topLevelSections();
  return sections.length ? sections[0].key : '';
}

// 记录我们自己写入的 hash：popstate 与 hashchange 可能为同一次导航各触发一次，
// 用它去重，避免同一次导航把整页重建两遍。
let lastLocationHash = null;

// 分区/分栏切换写入历史记录：浏览器返回键应回到上一个分区，而不是直接退出面板。
function pushLocation(hash) {
  const target = hash || window.location.pathname;
  if (window.location.hash !== hash) {
    window.history.pushState(null, '', target);
  }
  lastLocationHash = window.location.hash;
}

function onLocationChange() {
  if (window.location.hash === lastLocationHash) return;
  lastLocationHash = window.location.hash;
  const key = activeFromHash();
  if (key !== state.active) {
    state.active = key;
    state.tab = '';
    closeEditor(false);
    renderNav();
    render();
    revealActiveNav();
    return;
  }
  render();
}

function revealActiveNav() {
  // ≤1024px 时导航是横向滚动条（.nav 已设置 overflow-x:auto），
  // 切到靠后的分区时要把当前项滚进视野，否则用户看不到自己选的是哪一项。
  const current = document.querySelector('.nav-item.is-active');
  if (current && typeof current.scrollIntoView === 'function') {
    current.scrollIntoView({ block: 'nearest', inline: 'center' });
  }
}

function setActive(key) {
  state.active = key;
  state.tab = '';
  closeEditor(false);
  pushLocation(key === defaultSectionKey() ? '' : `#${encodeURIComponent(key)}`);
  clearAlert();
  renderNav();
  render();
  revealActiveNav();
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
  // 多标签页运维时全部显示「AutoFilm 控制台」很难分辨，标题跟随分区。
  const title = section ? section.title : '';
  document.title = title ? `${title} · AutoFilm` : 'AutoFilm 控制台';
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
  pushLocation(sections[0].key === key ? '' : `#${encodeURIComponent(key)}`);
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
  actions.appendChild(button('btn btn-primary btn-small save-action', '保存', 'save', () => save()));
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
    button('btn btn-primary btn-small save-action', '保存并重启', 'save', () => save()),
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
  setupDialog(mask, modal);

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
  teardownDialog(mediawarpModal.mask);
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
  // 增量游标：{ day, offset }，切换来源或手动刷新时清空。
  let cursor = null;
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
    // 换文件必须丢弃游标：两个日志文件的 offset 互不相干。
    cursor = null;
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
  foot.appendChild(button('btn btn-ghost btn-small', '刷新', 'refresh', () => refresh(true)));
  foot.appendChild(button('btn btn-primary btn-small', '关闭', null, () => closeMediaWarpLog()));
  modal.appendChild(foot);

  mask.appendChild(modal);
  document.body.appendChild(mask);
  setupDialog(mask, modal);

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

  // 增量渲染：只把新增行追加到现有列表（按当前关键词过滤），
  // 没有列表节点（首屏是空态提示）时退回整体重绘。
  function appendLines(incoming) {
    const list = body.querySelector('.log-lines');
    if (!list) {
      renderLines();
      return;
    }
    const atBottom = body.scrollTop + body.clientHeight >= body.scrollHeight - LOG_BOTTOM_TOLERANCE;
    const needle = String(keyword || '')
      .trim()
      .toLowerCase();
    for (const line of incoming) {
      if (needle && !line.toLowerCase().includes(needle)) continue;
      list.appendChild(renderMediaWarpLogLine(line));
    }
    while (list.children.length > meta.limit) list.firstElementChild.remove();
    if (atBottom) body.scrollTop = body.scrollHeight;
    updateCount(filterLogLines(lines, keyword).length);
    describePath();
  }

  async function refresh(force = false) {
    if (disposed || inFlight) return;
    inFlight = true;
    const requested = source;
    try {
      const { response, data } = await requestMediaWarpLog(
        requested,
        logAbort.signal,
        force ? null : cursor,
      );
      if (disposed || requested !== source) return;
      if (!response.ok) {
        throw new Error(data.message || `读取日志失败（HTTP ${response.status}）`);
      }
      const next = Array.isArray(data.lines) ? data.lines.map(String) : [];
      meta = {
        path: data.path || '',
        dir: data.dir || '',
        day: data.day || null,
        truncated: Boolean(data.truncated),
        file_enabled: data.file_enabled !== false,
        limit: Number(data.limit) || 2000,
      };
      // 旧后端不回 reset/offset：按整体重绘处理，行为与改造前一致。
      const reset = force || data.reset !== false || cursor === null;
      if (reset) {
        lines = next;
        renderLines();
      } else if (next.length) {
        lines = lines.concat(next);
        if (lines.length > meta.limit) lines = lines.slice(-meta.limit);
        appendLines(next);
      } else {
        updateCount(filterLogLines(lines, keyword).length);
        describePath();
      }
      cursor =
        data.day && Number.isFinite(data.offset) ? { day: data.day, offset: data.offset } : null;
    } catch (err) {
      if (disposed) return;
      body.textContent = '';
      body.appendChild(
        element(
          'p',
          'modal-error',
          err.name === 'AbortError' || err.name === 'TimeoutError'
            ? '读取日志超时，正在重试…'
            : err.message,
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
    teardownDialog(mask);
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
  setupDialog(mask, modal);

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
    teardownDialog(mask);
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
    teardownDialog(editorModal.mask);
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
  setupDialog(mask, modal);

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
  setupDialog(mask, modal);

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
    teardownDialog(mask);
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
  // 增量协议：cursor 是上一轮的 next_seq，服务端只回它之后的新行。
  let cursor = null;
  let limit = 1024;
  let listNode = null;
  let lastLines = [];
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
  // 手动刷新按「整体重读」处理（清掉游标），否则增量协议下会看到空结果。
  foot.appendChild(button('btn btn-ghost btn-small', '刷新', 'refresh', () => refresh(true)));
  foot.appendChild(button('btn btn-primary btn-small', '关闭', null, () => closeTaskLog()));
  modal.appendChild(foot);

  mask.appendChild(modal);
  document.body.appendChild(mask);
  setupDialog(mask, modal);

  function atBottomNow() {
    return body.scrollTop + body.clientHeight >= body.scrollHeight - LOG_BOTTOM_TOLERANCE;
  }

  function renderLines(lines) {
    const atBottom = atBottomNow();
    body.textContent = '';
    listNode = null;
    if (!lines.length) {
      body.appendChild(
        element('p', 'modal-hint', '暂无运行日志，运行一次任务后即可在这里查看。'),
      );
      return;
    }
    listNode = element('div', 'log-lines');
    for (const line of lines) {
      listNode.appendChild(renderLogLine(line));
    }
    body.appendChild(listNode);
    if (atBottom) body.scrollTop = body.scrollHeight;
  }

  // 增量渲染：只把新行追加到现有列表，避免每次轮询都重建上千个节点。
  function appendLines(lines) {
    if (!lines.length) return;
    if (!listNode) {
      renderLines(lastLines);
      return;
    }
    const atBottom = atBottomNow();
    for (const line of lines) listNode.appendChild(renderLogLine(line));
    while (listNode.children.length > limit) listNode.firstElementChild.remove();
    if (atBottom) body.scrollTop = body.scrollHeight;
  }

  function updateStatus() {
    status.className = running ? 'pill pill-live log-status' : 'pill log-status';
    status.textContent = running
      ? '运行中 · 自动刷新'
      : `共 ${lastLines.length} 行 · 最多保留 ${limit} 行`;
  }

  async function refresh(force = false) {
    if (disposed || inFlight) return;
    inFlight = true;
    try {
      const { response, data } = await requestTaskLog(
        module,
        id,
        logAbort.signal,
        force ? null : cursor,
      );
      if (disposed) return;
      if (!response.ok) {
        throw new Error(data.message || `读取日志失败（HTTP ${response.status}）`);
      }
      if (Number.isFinite(data.limit) && data.limit > 0) limit = data.limit;
      const incoming = Array.isArray(data.lines) ? data.lines.map(String) : [];
      // 旧版后端不回 reset/next_seq：按整体重绘处理，行为与改造前一致。
      const reset = force || data.reset !== false || cursor === null;
      running = Boolean(data.running) || isRunning(`${module}:${id}`);
      if (reset) {
        lastLines = incoming.slice(-limit);
        renderLines(lastLines);
      } else if (incoming.length) {
        lastLines = lastLines.concat(incoming);
        if (lastLines.length > limit) lastLines = lastLines.slice(-limit);
        appendLines(incoming);
      }
      if (Number.isFinite(data.next_seq)) cursor = data.next_seq;
      updateStatus();
    } catch (err) {
      if (disposed) return;
      body.textContent = '';
      listNode = null;
      body.appendChild(
        element(
          'p',
          'modal-error',
          err.name === 'AbortError' || err.name === 'TimeoutError'
            ? '读取日志超时，正在重试…'
            : err.message,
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
    teardownDialog(mask);
    mask.remove();
  };

  refresh();
}


function isRunning(key) {
  if (!key || key.endsWith(':')) return false;
  if (state.pending.has(key)) return true;
  if (((state.runtime && state.runtime.running) || []).includes(key)) return true;
  const record = taskRunRecord(key);
  return Boolean(record && isActiveRunState(record.state));
}

function taskRunRecord(key) {
  const runs = (state.runtime && state.runtime.task_runs) || [];
  let latest = null;
  for (const record of runs) {
    if (record && record.key === key && (!latest || record.run_id > latest.run_id)) latest = record;
  }
  return latest;
}

function isActiveRunState(runState) {
  return runState === 'queued' || runState === 'running';
}

/** 服务器终态或新 run_id 才能解除 pending；轮询次数与墙钟不再参与判断。 */
function reconcilePendingRuns(runtime) {
  if (!runtime) return;
  if (runtime.boot_id) {
    if (state.bootId && state.bootId !== runtime.boot_id) {
      state.pending.clear();
    }
    state.bootId = runtime.boot_id;
  }
  const active = new Set(runtime.running || []);
  const runs = runtime.task_runs;
  // 若触发响应丢失，pending 永远没有 run_id：按该任务的服务器记录/活动列表收尾。
  for (const [key, expectedRunId] of Array.from(state.pending)) {
    if (expectedRunId != null) continue;
    const record = taskRunRecord(key);
    if (record && !isActiveRunState(record.state)) state.pending.delete(key);
    else if (!record && !active.has(key)) {
      state.pending.delete(key);
    }
  }
  for (const [key, expectedRunId] of Array.from(state.pending)) {
    if (expectedRunId == null) {
      // 请求期间任务可能已完成并被服务端新运行替换；超时后放弃猜测，下一次运行会重新查询。
      continue;
    }
    const record = taskRunRecord(key);
    if (record && record.run_id === expectedRunId) {
      if (!isActiveRunState(record.state)) {
        state.pending.delete(key);
      }
      continue;
    }
    if (record && record.run_id > expectedRunId) {
      state.pending.delete(key);
      continue;
    }
    if (!record && (Array.isArray(runs) || !active.has(key))) {
      // 终态记录已被配置变更清理，或任务已不在活动列表：不再永久禁用按钮。
      state.pending.delete(key);
      continue;
    }
    // 兼容缺少 task_runs 的旧服务；服务重启后由 boot_id 清理。
    if (!Array.isArray(runs) && !active.has(key)) state.pending.delete(key);
  }
}

function anyRunning() {
  if (state.pending.size) return true;
  if (((state.runtime && state.runtime.running) || []).length > 0) return true;
  return ((state.runtime && state.runtime.task_runs) || []).some((record) => isActiveRunState(record.state));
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

  state.pending.set(key, null);
  syncRunButtons();

  try {
    const { response, data } = await requestRun(section.module, item.id);
    if (!response.ok) {
      state.pending.delete(key);
      syncRunButtons();
      toast('error', data.message || `触发失败（HTTP ${response.status}）`);
      return;
    }
    if (Number.isFinite(data.run_id)) {
      const latest = taskRunRecord(key);
      if (latest && latest.run_id === data.run_id && !isActiveRunState(latest.state)) {
        state.pending.delete(key);
      } else {
        state.pending.set(key, data.run_id);
      }
    }
    toast('ok', data.message || '已触发任务');
    await pollRuntime();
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
      if (!item.id) continue;
      const key = `${section.module}:${item.id}`;
      const runId = data.runs && data.runs[key];
      if (Number.isFinite(runId)) {
        const latest = taskRunRecord(key);
        if (latest && latest.run_id === runId && !isActiveRunState(latest.state)) {
          state.pending.delete(key);
        } else {
          state.pending.set(key, runId);
        }
      }
    }
    syncRunButtons();
    await pollRuntime();
    startPolling();
  } catch (err) {
    toast('error', `触发失败：${err.message}`);
  }
}

// 轮询用「递归 setTimeout + 指数退避」而不是固定 interval：
// 服务端掉线时不会每 3 秒打一次无效请求，恢复后又能立刻回到正常节奏。
const POLL_MAX_BACKOFF = 15000;
let pollActive = false;
let pollBackoff = POLL_INTERVAL;
let pollFailures = 0;
let connectionAlert = false;

function startPolling() {
  if (pollActive || !state.schema) return;
  pollActive = true;
  pollBackoff = POLL_INTERVAL;
  // /api/state 不再带 runtime，首屏的下次运行时间要靠第一次 runtime 轮询补齐，
  // 因此这里不再延迟 900ms，直接发起。
  armPolling(0);
}

function stopPolling() {
  pollActive = false;
  if (state.pollTimer != null) {
    window.clearTimeout(state.pollTimer);
    state.pollTimer = null;
  }
  state.pollKick = null;
}

function armPolling(delay) {
  if (!pollActive) return;
  state.pollTimer = window.setTimeout(async () => {
    state.pollTimer = null;
    const ok = await pollRuntime();
    if (!pollActive) return;
    pollBackoff = ok ? POLL_INTERVAL : Math.min(pollBackoff * 2, POLL_MAX_BACKOFF);
    armPolling(pollBackoff);
  }, delay);
}

function notePollSuccess() {
  if (pollFailures > 0) {
    pollFailures = 0;
    pollBackoff = POLL_INTERVAL;
  }
  if (connectionAlert) {
    connectionAlert = false;
    clearAlert();
  }
}

function notePollFailure() {
  pollFailures += 1;
  connectionAlert = true;
  showAlert('error', `与服务器连接中断，正在自动重试（第 ${pollFailures} 次）`);
}

async function pollRuntime() {
  try {
    const { response, data } = await fetchJson('/api/runtime', { timeout: POLL_INTERVAL * 3 });
    if (redirectIfUnauthorized(response)) return true;
    if (!response.ok) {
      notePollFailure();
      return false;
    }
    notePollSuccess();
    state.runtime = data.runtime || {};

    reconcilePendingRuns(state.runtime);
    syncRuntimeUi();

    const versionChanged =
      (data.version != null && data.version !== state.version) ||
      (data.web_version != null && data.web_version !== state.webVersion);
    if (versionChanged && !state.dirty && !state.saving && !editorModal) {
      await refresh();
    }
    return true;
  } catch (err) {
    // 401 会走 redirectIfUnauthorized 跳转，这里只剩网络/超时错误：不能静默。
    notePollFailure();
    return false;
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
  // 与 applyErrors 加的 aria-* 成对清理，避免清掉错误提示后输入框仍被判为非法。
  for (const node of document.querySelectorAll('[aria-invalid="true"]')) {
    node.removeAttribute('aria-invalid');
    node.removeAttribute('aria-describedby');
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
    // 把错误文本与具体控件关联起来：屏幕阅读器聚焦到该输入框时能读出原因，
    // 而不是只看到页面上多了一行红字。
    const errorNode = element('p', 'field-error', error.message);
    errorNode.id = `field-error-${String(error.field || 'global').replace(/[^A-Za-z0-9_-]/g, '-')}`;
    container.appendChild(errorNode);
    const control = container.querySelector('input, select, textarea');
    if (control) {
      control.setAttribute('aria-invalid', 'true');
      control.setAttribute('aria-describedby', errorNode.id);
    }
    if (!first) first = container;
  }
  if (first) first.scrollIntoView({ behavior: 'smooth', block: 'center' });

  const details = errors.map((error) => (error.field ? `${error.field}：${error.message}` : error.message));
  showAlert('error', `配置校验未通过（${errors.length} 处问题），已定位到具体字段`, details);
}


function setBusy(busy) {
  if (busy) setSaveStatus('saving');
  else if (state.saveState === 'saving') syncDirty();
  // 屏幕阅读器与键盘用户都要能感知「正在保存」，不能只靠右下角的一行文字。
  byId('save-status').setAttribute('aria-busy', busy ? 'true' : 'false');
  for (const node of document.querySelectorAll('.save-action')) node.disabled = busy;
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
  if (state.saving) {
    // 静默拒绝会让用户以为点击没生效，这里明确告知「正在保存」。
    toast('warn', '正在保存，请稍候…');
    return false;
  }

  const businessDirty = JSON.stringify(businessPayload()) !== state.savedBusiness;
  const webDirty = JSON.stringify(webPayload()) !== state.savedWeb;
  if (!businessDirty && !webDirty) {
    // 上一次校验失败后把值改回原样，这里也要把残留的红字与横幅清掉，
    // 否则页面会一直显示一条已经不成立的错误。
    clearAlert();
    clearFieldErrors();
    syncDirty();
    toast('warn', '没有需要保存的改动');
    return true;
  }

  state.saving = true;
  setBusy(true);
  clearAlert();

  // 请求期间表单仍可编辑：已保存基线必须取提交时的快照，不能响应回来后重新读取表单。
  const businessSnapshot = businessDirty ? businessPayload() : null;
  const webSnapshot = webDirty ? webPayload() : null;
  const businessVersion = state.version;
  const webVersion = state.webVersion;

  try {
    const notes = [];
    const okNotes = [];
    let businessOk = false;
    let webOk = false;

    if (businessDirty) {
      const { response, data } = await requestSave({
        base_version: businessVersion,
        config: deepClone(businessSnapshot),
      });
      if (!response.ok) {
        reportSaveFailure(response, data, '业务配置');
        return false;
      }
      businessOk = true;
      state.version = data.version;
      state.savedBusiness = JSON.stringify(businessSnapshot);
      notes.push(...((data.report && data.report.warnings) || []));
      okNotes.push(...((data.report && data.report.notes) || []));
    }

    if (webDirty) {
      const { response, data } = await requestSaveWeb({
        base_version: webVersion,
        web: deepClone(webSnapshot),
      });
      if (!response.ok) {
        reportSaveFailure(response, data, '面板配置');
        return false;
      }
      webOk = true;
      state.webVersion = data.version;
      state.savedWeb = JSON.stringify(webSnapshot);
      notes.push(...((data.report && data.report.warnings) || []));
      okNotes.push(...((data.report && data.report.notes) || []));
    }

    syncDirty();
    const stillDirty = JSON.stringify(businessPayload()) !== state.savedBusiness
      || JSON.stringify(webPayload()) !== state.savedWeb;
    toast('ok', stillDirty
      ? '已保存提交时的改动；保存期间的新编辑尚未保存'
      : businessOk && webOk ? '两份配置已保存并实时生效' : '配置已保存并实时生效');
    for (const note of okNotes) toast('ok', note);
    if (notes.length) {
      for (const note of notes) toast('warn', note);
      showAlert('warn', '配置已保存并实时生效', notes);
    }
    // 保存成功后上一次的字段级校验标记必须消失。
    clearFieldErrors();
    return true;
  } catch (err) {
    // 超时与真正的失败必须分开：服务端可能已经写盘并重启了 MediaWarp，
    // 此时提示「保存失败」会诱导用户重复提交（触发 409 或二次重启）。
    const timedOut = err.name === 'TimeoutError';
    const message = timedOut
      ? '保存请求超时：配置可能已经生效，请稍后刷新页面核对，不要重复提交'
      : `保存失败：${err.message}`;
    setSaveStatus('error', timedOut ? '保存结果未知' : '保存失败');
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
  // 弹窗打开时继续输入的内容仍属于草稿；保存成功不能关闭弹窗丢掉它们。
  if (state.dirty) {
    state.editorSnapshot = null;
    syncDirty();
    return;
  }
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
  window.addEventListener('hashchange', onLocationChange);
  window.addEventListener('popstate', onLocationChange);
  window.addEventListener('beforeunload', (event) => {
    if (!state.dirty) return;
    event.preventDefault();
    event.returnValue = '';
  });
  // 后台标签页不再轮询：浏览器会节流定时器，留着只会产生无意义的网络与内存占用。
  // 回到前台立刻补一次，保证看到的是最新状态而不是几分钟前的快照。
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      stopPolling();
      stopPluginPolling();
      return;
    }
    startPolling();
    if (state.active === 'plugins') startPluginPolling();
  });
}

// 首屏骨架：`/api/state` 没回来之前正文是空的，用户只会看到侧栏和一条错误。
// 用与浏览页同款的脉冲条占位，加载结束或失败再替换成正文/错误卡片。
function renderBootSkeleton() {
  const content = byId('content');
  content.textContent = '';
  const card = element('section', 'card');
  const body = element('div', 'card-body');
  for (let index = 0; index < 5; index += 1) {
    body.appendChild(element('div', 'browser-skeleton boot-skeleton'));
  }
  card.appendChild(body);
  content.appendChild(card);
}

function renderBootError(err, retrying) {
  const content = byId('content');
  content.textContent = '';
  const card = element('section', 'card');
  const body = element('div', 'card-body');
  body.appendChild(element('h2', null, '面板数据加载失败'));
  body.appendChild(element('p', 'muted', err.message || '未知错误'));
  if (retrying) {
    body.appendChild(element('p', 'muted', '正在自动重试…'));
  } else {
    const actions = element('div', 'card-actions');
    actions.appendChild(button('btn btn-primary', '重试', 'refresh', () => bootState(0)));
    body.appendChild(actions);
  }
  card.appendChild(body);
  content.appendChild(card);
  showAlert('error', err.message);
}

async function bootState(attempt = 0) {
  if (attempt === 0) {
    clearAlert();
    renderBootSkeleton();
  }
  try {
    applyState(await requestState());
  } catch (err) {
    // 前三次静默重试（1s/2s/4s），仍失败才把「重试」按钮交给用户。
    if (attempt < 3) {
      renderBootError(err, true);
      window.setTimeout(() => bootState(attempt + 1), 1000 * 2 ** attempt);
      return;
    }
    renderBootError(err, false);
  }
}

async function boot() {
  loadTheme();
  bindChrome();
  setupReveal();
  // 初始地址就是「当前页」，不能让它和第一次 hashchange/popstate 判重时被误认为新导航。
  lastLocationHash = window.location.hash;
  await bootState();
}

boot();

'use strict';

const $ = selector => document.querySelector(selector);
const pages = {
  tasks: { title: '今天', action: 'todo.list', params: { is_completed: false } },
  reminders: { title: '提醒', action: 'reminder.list' },
  prices: { title: '价位', action: 'price.list' }
};
const tabs = document.querySelectorAll('nav button');
const editor = $('#editor');
const save = $('#editor button[type=submit]');
const items = $('#items');
const tokenKey = 'chime-tab-token';
let token = '';
let page = 'tasks';
let cache = {};
let saving = false;
let noticeTimer;
let expiryTimer;
let quoteTimer;
const uncertain = new Map();

function element(tag, text, className) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function button(label, onClick, type = 'soft', icon) {
  const node = element('button', label, type);
  node.type = 'button';
  if (icon) {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    const use = document.createElementNS(svg.namespaceURI, 'use');
    use.setAttribute('href', '#i-' + icon);
    svg.setAttribute('aria-hidden', 'true');
    svg.append(use);
    node.prepend(svg);
  }
  node.addEventListener('click', onClick);
  return node;
}

function message(selector, text = '') {
  const node = $(selector);
  node.textContent = text;
  node.hidden = !text;
}

function notice(text) {
  clearTimeout(noticeTimer);
  message('#notice', text);
  noticeTimer = setTimeout(() => message('#notice'), 3000);
}

const pad = number => String(number).padStart(2, '0');
const hm = d => pad(d.getHours()) + ':' + pad(d.getMinutes());
function stamp(ms, seconds = false) {
  const d = new Date(ms);
  const year = d.getFullYear() === new Date().getFullYear() ? '' : d.getFullYear() + '年';
  return year + (d.getMonth() + 1) + '月' + d.getDate() + '日 ' + hm(d) +
    (seconds ? ':' + pad(d.getSeconds()) : '');
}

function localTime(ms) {
  const d = new Date(ms);
  return [d.getFullYear(), pad(d.getMonth() + 1), pad(d.getDate())].join('-') + 'T' + hm(d);
}

class ApiError extends Error {
  constructor(code, text) { super(text); this.code = code; }
}

async function api(request) {
  const session = cache;
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 35000);
  try {
    const response = await fetch('/api', {
      method: 'POST', mode: 'same-origin', credentials: 'omit', redirect: 'error',
      cache: 'no-store', signal: controller.signal,
      headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + token },
      body: JSON.stringify(request)
    });
    if (response.status === 401 || response.status === 403) {
      throw new ApiError('auth', '连接码无效或已过期，请重新连接。');
    }
    const reply = await response.json();
    if (!response.ok || reply.ok !== true) {
      const code = response.status >= 500 ? 'unconfirmed' : reply.error?.code;
      throw new ApiError(code || 'unconfirmed', reply.error?.message || '桌面端未能处理请求。');
    }
    return reply;
  } catch (e) {
    if (e instanceof ApiError) throw e;
    throw new ApiError('unconfirmed', '未收到回复，请检查与桌面端的连接。');
  } finally {
    clearTimeout(timeout);
    // An in-flight reply from an old session must never repopulate the view.
    if (session !== cache) throw new ApiError('closed', '');
  }
}

function disconnect(reason = '') {
  token = '';
  cache = {};
  uncertain.clear();
  clearTimeout(expiryTimer);
  clearTimeout(quoteTimer);
  try { sessionStorage.removeItem(tokenKey); } catch { /* ephemeral mode */ }
  if (editor.open) closeEditor();
  page = 'tasks';
  items.replaceChildren();
  message('#notice');
  $('#problem').hidden = true;
  $('#problem p').textContent = '';
  $('#desk').hidden = true;
  $('#token').value = '';
  $('#pair').hidden = false;
  message('#login-message', reason);
}

function handled(e) {
  if (e.code === 'auth') disconnect(e.message);
  return e.code === 'auth' || e.code === 'closed';
}

async function readPage(key) {
  const { action, params = {} } = pages[key];
  const { result, version, sync, monitor } = await api({ action, params });
  if (!Array.isArray(result) || !version) throw new ApiError('format', '桌面端返回了无法识别的记录。');
  return { rows: result, version, sync: sync?.state, monitor, at: Date.now() };
}

async function connect() {
  token = $('#token').value.trim();
  if (!/^[!-~]+$/.test(token)) {
    message('#login-message', '请粘贴完整的连接码。');
    return;
  }
  message('#login-message');
  $('#token').disabled = $('#login button').disabled = true;
  $('#login span').textContent = '正在连接…';
  try {
    cache.tasks = await readPage('tasks');
    try { sessionStorage.setItem(tokenKey, token); } catch { /* storage disabled */ }
    $('#token').value = '';
    $('#pair').hidden = true;
    $('#desk').hidden = false;
    render();
    prefetch();
  } catch (e) {
    if (!handled(e)) message('#login-message', e.message);
  } finally {
    $('#token').disabled = $('#login button').disabled = false;
    $('#login span').textContent = '连接';
  }
}

// The first two background reads give the navigation its outstanding counts.
// Refresh the current page on demand thereafter. Never replace a draft.
async function prefetch() {
  const session = cache;
  for (const key of ['reminders', 'prices']) {
    if (session !== cache || document.hidden) return;
    if (!cache[key]) await refresh(key);
  }
}

// A version covers the whole workspace. Replace cache slots so that older
// in-flight reads cannot restore them after a write or a version conflict.
function invalidatePages() {
  for (const [key, old] of Object.entries(cache)) {
    cache[key] = { ...old, busy: false, stale: true };
  }
}

async function refresh(key, force = false, quiet = false) {
  const data = cache[key] ??= {};
  if (data.busy || (!force && !data.stale && !data.error && Date.now() - data.at < 12000)) return;
  data.busy = true;
  if (page === key && !quiet) render();
  try {
    const fresh = await readPage(key);
    if (cache[key] !== data) return;
    Object.assign(data, fresh, { error: '', stale: false });
    for (const other of Object.values(cache)) {
      if (other.version !== data.version) other.stale = true;
    }
  } catch (e) {
    if (!handled(e)) data.error = e.message;
  } finally {
    data.busy = false;
    if (data === cache[key]) {
      if (page === key) render();
      else badges();
    }
  }
}

function refreshVisible(force) {
  if (!$('#desk').hidden && !document.hidden && !saving && !editor.open) refresh(page, force);
}

// Read only the desktop's snapshot. Never start a second market feed on a
// phone, and never send background requests while a different tab is in use.
function scheduleQuotes() {
  clearTimeout(quoteTimer);
  const data = cache.prices;
  const m = data?.monitor;
  if (page !== 'prices' || document.hidden || !m || data.error || data.busy || $('#desk').hidden) return;
  let delay = 15000;
  if (m.state === 'closed' && Number.isFinite(m.next_open_ms) && Number.isFinite(m.server_ms)) {
    // The desktop owns the exchange calendar. Base the delay on its clock
    // and subtract time the snapshot spent in this tab's in-memory cache.
    const untilOpen = m.next_open_ms - m.server_ms - Math.max(0, Date.now() - data.at);
    delay = Math.min(2147483647, Math.max(1000, untilOpen + 500));
  } else if (m.state !== 'active') return;
  quoteTimer = setTimeout(() => {
    if (page !== 'prices' || document.hidden || data !== cache.prices) return;
    if (saving || editor.open) return scheduleQuotes();
    refresh('prices', true, true);
  }, delay);
}

function lockWrite(locked) {
  saving = locked;
  $('#close').disabled = save.disabled = locked;
  $('#desk').inert = locked;
  $('#fields').inert = locked;
  for (const node of document.querySelectorAll('#items button')) node.disabled = locked;
}

// Keep the original request, including a snooze's absolute instant, if the
// server may have committed the write before the connection was lost.
async function write(action, params, feedback, version, onConflict) {
  if (saving) return;
  const key = JSON.stringify([action, action === 'reminder.snooze' ? params.occurrence_id : params]);
  const body = uncertain.get(key) || {
    action, params, if_version: version,
    request_id: 'phone-' + Array.from(crypto.getRandomValues(new Uint8Array(16)),
      x => x.toString(16).padStart(2, '0')).join('')
  };
  const onPage = page;
  const label = save.textContent;
  lockWrite(true);
  if (editor.open) {
    message('#editor-message');
    save.textContent = '正在保存…';
  } else {
    $('#updated').textContent = '正在保存…';
  }
  try {
    const reply = await api(body);
    invalidatePages();
    uncertain.delete(key);
    if (editor.open) closeEditor();
    notice(reply.sync?.state === 'pending' ? '已保存，等待双机同步' : feedback);
    await refresh(onPage, true);
  } catch (e) {
    if (handled(e)) return;
    if (e.code === 'unconfirmed') uncertain.set(key, body);
    else uncertain.delete(key);
    let text = e.message;
    if (e.code === 'unconfirmed') text += ' 保存结果未确认，可按原内容重试。';
    if (e.code === 'version_conflict') {
      invalidatePages();
      await refresh(onPage, true);
      if ($('#desk').hidden) return;
      if (!cache[onPage].error) {
        text = onConflict ? onConflict() : '数据已更新，请核对后再操作。';
      } else text = '已有新修改。请先刷新再操作。';
    }
    if (editor.open) message('#editor-message', text);
    else {
      cache[onPage].error = text;
      render();
    }
  } finally {
    save.textContent = label;
    lockWrite(false);
  }
}

function closeEditor() {
  editor.close();
  $('#details').replaceChildren();
  $('#fields').replaceChildren();
  $('#editor form').onsubmit = null;
  message('#editor-message');
}

function openEditor(title, label, submit) {
  save.textContent = label;
  $('#editor-label').textContent = title;
  $('#editor form').onsubmit = event => {
    event.preventDefault();
    if (!saving) submit();
  };
  editor.showModal();
  editor.scrollTop = 0;
}

function field(label, hint = '', type = 'text', value = '') {
  const row = element('label', label);
  const control = element(type === 'textarea' ? 'textarea' : 'input');
  if (type !== 'textarea') control.type = type;
  control.placeholder = hint;
  control.value = value;
  row.append(control);
  $('#fields').append(row);
  return control;
}

function createTask() {
  const title = field('待办', '想做什么？');
  title.autofocus = title.required = true;
  const deadline = field('截止时间（可选）', '', 'datetime-local');
  openEditor('新建待办', '添加待办', () => {
    if (!title.value.trim()) return message('#editor-message', '请填写待办标题。');
    const params = { title: title.value.trim() };
    if (deadline.value) {
      const ms = Date.parse(deadline.value);
      if (!Number.isFinite(ms) || localTime(ms) !== deadline.value) {
        return message('#editor-message', '请选择有效的截止时间。');
      }
      params.deadline_ms = ms;
    }
    write('todo.add', params, '已添加待办');
  });
}

async function progress(task) {
  const detail = element('div');
  detail.append(element('h3', task.title), element('p', '正在读取上次进度…', 'small'));
  $('#details').append(detail);
  const fields = {
    position: field('读到哪里', '页码、段落或章节'),
    next_action: field('下一步', '下次从哪里开始？'),
    question: field('待解决的问题', '还有哪点没弄明白？'),
    note: field('记录', '其他进展也可以记在这里', 'textarea')
  };
  fields.position.autofocus = true;
  openEditor('记进度', '保存进度', () => {
    const params = { todo_id: task.id };
    for (const [name, node] of Object.entries(fields)) {
      if (node.value.trim()) params[name] = node.value.trim();
    }
    if (Object.keys(params).length === 1) return message('#editor-message', '填一项就能记录。');
    write('progress.add', params, '已记下进度');
  });
  try {
    const { result } = await api({ action: 'todo.get', params: { id: task.id } });
    if (!detail.isConnected) return;
    detail.replaceChildren(element('h3', result.title));
    const previous = result.resume;
    const lines = [
      ['上次读到', previous.position], ['下一步', previous.next_action], ['上次记录', previous.note]
    ];
    for (const [label, value] of lines) {
      if (value) detail.append(element('p', label + '　' + value, 'small'));
    }
    for (const q of result.open_questions.slice(0, 3)) {
      detail.append(element('p', '待解决　' + q.kind.progress.question, 'small'));
    }
  } catch (e) {
    if (!handled(e) && detail.isConnected) detail.lastChild.textContent = e.message;
  }
}

const pending = plan => plan.occurrences.filter(o => o.status === 'pending')
  .sort((a, b) => a.due_ms - b.due_ms);
const fired = plan => plan.occurrences.filter(o => o.status === 'fired');
const tenMinutes = 600000;
const inMinutes = minutes => Math.ceil(Date.now() / 60000 + minutes) * 60000;

function editReminder(plan) {
  let version = cache.reminders?.version;
  const title = field('提醒事项', '想在什么时候做什么？', 'text', plan?.title);
  title.required = true;
  title.autofocus = !plan;
  const original = plan && pending(plan)[0]?.due_ms;
  const due = field('提醒时间', '', 'datetime-local', localTime(original ?? inMinutes(10)));
  due.required = true;
  const choices = element('div', null, 'actions');
  choices.append(button('10 分钟后', () => { due.value = localTime(inMinutes(10)); }),
    button('1 小时后', () => { due.value = localTime(inMinutes(60)); }),
    button('明早 9 点', () => {
      const d = new Date();
      d.setDate(d.getDate() + 1);
      due.value = localTime(d.setHours(9, 0, 0, 0));
    }));
  $('#fields').append(choices);

  function conflict() {
    const data = cache.reminders;
    const current = data.rows.find(r => r.id === plan.id);
    if (!current || fired(current).length || current.kind?.hpc_allocation) {
      version = null;
      return '这条提醒的状态已改变，请关闭并查看最新计划。';
    }
    version = data.version;
    const next = pending(current)[0];
    $('#details').replaceChildren(element('p', '最新计划　' + current.title),
      element('p', next ? stamp(next.due_ms) : '未安排下次提醒', 'small'));
    return '其他设备有新修改。草稿已保留，请核对后再次保存。';
  }

  openEditor(plan ? '修改提醒' : '新建提醒', '保存提醒', () => {
    if (plan && !version) return message('#editor-message', '请关闭并查看最新计划。');
    const value = title.value.trim();
    if (!value) return message('#editor-message', '请填写提醒事项。');
    const ms = Date.parse(due.value);
    const sameMinute = original != null && due.value === localTime(original);
    if (!((sameMinute ? original : ms) > Date.now()) || localTime(ms) !== due.value) {
      return message('#editor-message', '请选择有效的未来时间。');
    }
    if (!plan) return write('reminder.add', { title: value, due_ms: ms }, '已添加提醒');
    const params = { id: plan.id };
    if (value !== plan.title) params.title = value;
    if (!sameMinute) params.due_ms = ms;
    if (Object.keys(params).length === 1) return message('#editor-message', '还没有修改提醒。');
    write('reminder.update', params, '提醒已更新', version, conflict);
  });
}

function group(title, rows, card) {
  if (rows.length === 0) return;
  items.append(element('h2', title + ' · ' + rows.length));
  for (const row of rows) items.append(card(row));
}

function empty(title, hint) {
  const note = element('div', null, 'empty');
  const image = element('img');
  image.src = '/icon.svg';
  image.alt = '';
  image.width = image.height = 64;
  note.append(image, element('h2', title), element('p', hint, 'muted'));
  items.append(note);
}

function taskCard(task) {
  const card = element('article', null, 'row');
  const copy = element('div', null, 'copy');
  copy.append(element('h3', task.title));
  if (task.deadline_ms != null) {
    const late = task.deadline_ms < Date.now();
    copy.append(element('p', stamp(task.deadline_ms) + (late ? ' 已逾期' : ' 截止'), late ? 'small late' : 'small muted'));
  }
  if (task.steps?.length) {
    const done = task.steps.filter(s => s.is_done).length;
    copy.append(element('p', '步骤 ' + done + ' / ' + task.steps.length, 'small muted'));
  }
  const add = button('记进度', () => progress(task), 'soft', 'note');
  add.setAttribute('aria-label', '记进度 · ' + task.title);
  card.append(copy, add);
  return card;
}

function tasks(rows) {
  if (!rows.length) return empty('没有待办', '点「新建」记下一件想做的事。');
  const now = Date.now();
  const tomorrow = new Date(now).setHours(24, 0, 0, 0);
  const due = rows.filter(r => r.deadline_ms != null).sort((a, b) => a.deadline_ms - b.deadline_ms);
  group('已逾期', due.filter(t => t.deadline_ms < now), taskCard);
  group('今天到期', due.filter(t => t.deadline_ms >= now && t.deadline_ms < tomorrow), taskCard);
  group('接着做', rows.filter(t => t.deadline_ms == null), taskCard);
  group('之后到期', due.filter(t => t.deadline_ms >= tomorrow), taskCard);
}

function heading(title, description, chip) {
  const row = element('div', null, 'row');
  const copy = element('div', null, 'copy');
  copy.append(element('h3', title));
  if (description) copy.append(element('p', description, 'small muted'));
  row.append(copy, element('span', chip, 'chip'));
  return row;
}

function alarmCard({ plan, event }) {
  const hpc = plan.kind?.hpc_allocation;
  const label = hpc ? 'HPC 资源' : plan.kind === 'hpc_queue' ? 'HPC 排队' : '定时';
  const next = pending(plan);
  const card = element('article', null, event ? 'hot' : '');
  const subtitle = event ? stamp(event.fired_at_ms ?? event.due_ms) + ' 已提醒' :
    next.map(o => stamp(o.due_ms)).join('、') || (hpc ? '已处理所有预警' : '未安排下次提醒');
  card.append(heading(plan.title, subtitle, label));
  if (hpc) card.append(element('p', stamp(hpc.expires_at_ms) + ' 回收', 'small muted'));
  if (event) {
    const version = cache.reminders.version;
    const params = { occurrence_id: event.id };
    const actions = element('div', null, 'actions');
    if (!hpc || Date.now() + tenMinutes < hpc.expires_at_ms) {
      actions.append(button('10 分钟后', () =>
        write('reminder.snooze', { ...params, until_ms: Date.now() + tenMinutes }, '已延后提醒', version)));
    }
    actions.append(button('知道了', () => write('reminder.ack', params, '已确认提醒', version), 'primary'));
    card.append(actions);
  } else if (!hpc) {
    card.className = 'row';
    card.firstChild.classList.add('copy');
    const edit = button('改时间', () => editReminder(plan));
    edit.setAttribute('aria-label', '改时间 · ' + plan.title);
    card.append(edit);
  }
  return card;
}

function reminders(rows) {
  if (!rows.length) return empty('没有待处理的提醒', '点「新建」定个时间。请让至少一台电脑保持运行 Chime。');
  const waiting = rows.flatMap(plan => fired(plan).map(event => ({ plan, event })));
  const open = rows.filter(r => !fired(r).length || pending(r).length)
    .map(plan => ({ plan, time: pending(plan)[0]?.due_ms }));
  group('待确认', waiting.sort((a, b) => a.event.due_ms - b.event.due_ms), alarmCard);
  group('接下来', open.filter(item => item.time != null).sort((a, b) => a.time - b.time), alarmCard);
  group('进行中', open.filter(item => item.time == null), alarmCard);
  items.append(element('p', '时间按手机时区显示。提醒由运行中的桌面端发出。', 'small muted'));
}

const expired = rule => rule.expires_at_ms != null && rule.expires_at_ms <= Date.now();
const unconfirmed = rule => rule.is_enabled && !expired(rule) &&
  rule.triggered_at_ms != null && rule.acknowledged_at_ms == null;

// A rule can expire while the user is looking at it. Re-evaluate at the next
// expiry locally, even if the API has since gone offline.
function scheduleExpiry() {
  clearTimeout(expiryTimer);
  if (document.hidden) return;
  const now = Date.now();
  let next = Infinity;
  for (const rule of cache.prices?.rows || []) {
    if (rule.is_enabled && rule.expires_at_ms > now) next = Math.min(next, rule.expires_at_ms);
  }
  if (Number.isFinite(next)) {
    expiryTimer = setTimeout(() => page === 'prices' ? render() : badges(),
      Math.min(next - now, 2147483647));
  }
}

function priceCard(rule) {
  const active = unconfirmed(rule);
  const status = !rule.is_enabled ? '已暂停' : expired(rule) ? '已过期' :
    active ? '待确认' : rule.acknowledged_at_ms != null ? '已确认' : '已启用';
  const card = element('article', null, active ? 'hot' : '');
  const hk = rule.market_symbol.startsWith('hk');
  const origin = rule.auto_selected === true ? ' · 自动前十' : rule.auto_selected === false ? ' · 已离榜' : '';
  const symbol = rule.market_symbol.toUpperCase() + (hk ? ' · HKD' : '') + origin;
  card.append(heading(rule.name || rule.code, symbol, status));
  const quote = element('dl', null, 'quote');
  const digits = hk || /^(50|51|52|53|55|56|57|58|15|16|18)/.test(rule.code) ? 3 : 2;
  const amount = number => number == null ? '—' : number.toLocaleString('zh-CN', {
    minimumFractionDigits: digits, maximumFractionDigits: 8
  });
  function value(label, number, time) {
    const group = element('div');
    group.append(element('dt', label, 'small muted'), element('dd', amount(number), 'amount'));
    if (time) group.append(element('dd', time, 'small muted'));
    quote.append(group);
  }
  value(rule.direction === 'buy_below' ? '向下目标' : '向上目标', rule.target_price,
    '接近范围 ' + rule.buffer_percent + '%');
  const quoteState = cache.prices.monitor?.quote_states?.[rule.market_symbol];
  const label = {closed: '休市报价', delayed: '延迟报价', stale: '过期报价'}[quoteState] || '上次报价';
  value(label, rule.last_price, rule.last_quote_at_ms != null ? stamp(rule.last_quote_at_ms, true) : '暂无报价时间');
  card.append(quote);
  if (cache.prices.monitor?.missing?.includes(rule.market_symbol)) {
    card.append(element('p', '本轮未取得有效报价', 'small muted'));
  }
  const signal = rule.signal;
  if (signal) {
    if (signal.review) {
      card.append(element('p', '疑似除权/异常波动，请核对目标价', 'late'));
    }
    const stage = signal.review ? '触发参考' : { near: '接近目标', reached: '已达目标' }[signal.stage];
    const source = { tencent: '腾讯行情', sina: '新浪行情' }[signal.source];
    const price = signal.price != null ? '触发价 ' + amount(signal.price) : '';
    const when = signal.quote_at_ms != null ? '报价于 ' + stamp(signal.quote_at_ms, true) : '';
    const summary = [stage, price].filter(Boolean).join(' · ');
    const quoteTime = [source, when].filter(Boolean).join(' · ');
    if (summary) card.append(element('p', summary));
    if (quoteTime) card.append(element('p', quoteTime, 'small muted'));
  }
  if (rule.triggered_at_ms != null) {
    card.append(element('p', '触发于 ' + stamp(rule.triggered_at_ms, true), 'small muted'));
  }
  if (rule.acknowledged_at_ms != null) {
    card.append(element('p', '确认于 ' + stamp(rule.acknowledged_at_ms, true), 'small muted'));
  }
  if (active) {
    const version = cache.prices.version;
    const actions = element('div', null, 'actions');
    actions.append(button('知道了', () => {
      if (expired(rule)) {
        render();
        return notice('这条规则已过期');
      }
      return write('price.ack', {
        id: rule.id, expected_triggered_at_ms: rule.triggered_at_ms
      }, '已确认这档价位', version);
    }, 'primary'));
    card.append(actions);
  }
  return card;
}

function prices(rows) {
  rows = rows.filter(rule => rule.auto_selected !== false || unconfirmed(rule));
  if (!rows.length) return empty('还没有价位规则', '在电脑端添加目标价后，这里就能查看各档提醒。');
  const m = cache.prices.monitor;
  const state = {
    active: m?.error ? '行情查询遇到问题，正在重试' :
      (m?.owner === 'headless' ? '后台' : '桌面') + '盯盘中，本页每 15 秒更新',
    closed: (m?.market || '休市') + '，显示上次报价',
    paused: '所连电脑已暂停盯盘',
    idle: '没有已启用且有效的价位',
    unavailable: '桌面交易日历异常，已停止查询',
    stopped: '桌面应用未运行，仅显示已保存的记录'
  }[m?.state];
  items.append(element('p', (state || '显示桌面上次记录') + '。报价可能延迟，时间按手机时区显示。', 'small muted'));
  group('待确认', rows.filter(unconfirmed).sort((a, b) => b.triggered_at_ms - a.triggered_at_ms), priceCard);
  group('关注价位', rows.filter(r => !unconfirmed(r)), priceCard);
}

function badges() {
  scheduleExpiry();
  const counts = {
    reminders: cache.reminders?.rows?.reduce((n, r) => n + fired(r).length, 0),
    prices: cache.prices?.rows?.filter(unconfirmed).length
  };
  for (const key of ['reminders', 'prices']) {
    const node = $('button[data-page=' + key + '] small');
    node.textContent = counts[key] ? (counts[key] > 99 ? '99+' : counts[key]) : '';
    node.hidden = !counts[key];
  }
}

function render() {
  const data = cache[page] || {};
  const { title } = pages[page];
  const d = new Date();
  $('#screen').textContent = title;
  $('#date').textContent = (d.getMonth() + 1) + '月' + d.getDate() + '日 · 星期' + '日一二三四五六'[d.getDay()];
  $('#create').hidden = page === 'prices';
  $('#create').disabled = $('#refresh').disabled = Boolean(data.busy);
  $('#updated').textContent = data.busy ? '正在更新…' :
    data.at ? hm(new Date(data.at)) + ' 更新' : '未能更新';
  message('#sync-note', {
    local: '显示所连电脑的本地记录，另一端可能还有更新。',
    paused: '已暂停同步，显示所连电脑的记录。',
    off: '同步已关闭，显示所连电脑的记录。'
  }[data.sync]);
  $('#problem').hidden = !data.error || data.busy;
  $('#problem p').textContent = data.error || '';
  for (const tab of tabs) {
    if (tab.dataset.page === page) tab.setAttribute('aria-current', 'page');
    else tab.removeAttribute('aria-current');
  }
  items.replaceChildren();
  scheduleQuotes();
  if (data.rows) ({ tasks, reminders, prices })[page](data.rows);
  else if (data.busy) items.append(element('p', '正在读取' + title + '…', 'muted'));
  for (const node of document.querySelectorAll('#items button')) node.disabled = Boolean(data.busy || saving);
  badges();
}

for (const tab of tabs) {
  tab.addEventListener('click', () => {
    if (saving || page === tab.dataset.page) return;
    clearTimeout(noticeTimer);
    message('#notice');
    page = tab.dataset.page;
    render();
    window.scrollTo(0, 0);
    $('#screen').focus({ preventScroll: true });
    refreshVisible(false);
  });
}
$('#login').addEventListener('submit', event => {
  event.preventDefault();
  if (!$('#token').disabled) connect();
});
$('#create').addEventListener('click', () => page === 'tasks' ? createTask() : editReminder());
$('#disconnect').addEventListener('click', () => {
  if (!saving) openEditor('断开连接？', '断开并清除连接码', () => disconnect());
});
$('#close').addEventListener('click', closeEditor);
editor.addEventListener('cancel', event => {
  event.preventDefault();
  if (!saving) closeEditor();
});
$('#refresh').addEventListener('click', () => refreshVisible(true));
$('#retry').addEventListener('click', () => refreshVisible(true));
document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    clearTimeout(expiryTimer);
    clearTimeout(quoteTimer);
    return;
  }
  if ($('#desk').hidden) return;
  if (page === 'prices') render();
  else badges();
  refreshVisible(false);
});
window.addEventListener('online', () => refreshVisible(true));
window.addEventListener('pageshow', event => { if (event.persisted) refreshVisible(true); });

if (!window.isSecureContext) {
  $('#token').disabled = $('#login button').disabled = true;
  message('#login-message', '请通过 HTTPS 或本机回环地址打开，以保护连接码。');
} else {
  try { $('#token').value = sessionStorage.getItem(tokenKey) || ''; } catch { /* storage disabled */ }
  if ($('#token').value) connect();
  if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js').catch(() => {});
}

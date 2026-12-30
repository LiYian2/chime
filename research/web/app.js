import { client } from "./client.js";

const $ = id => document.getElementById(id);
let state = null;
let generation = 0;
let pending = "";
let retry = "";
let resync = false;
let lastRefresh = 0;
let groups = new Map();
let selected = "";
let filter = "all";
let version = null; // A null selection follows the newest edition during sync.
let tab = "summary";
let reader = null;

const markets = {XSHG: "沪", XSHE: "深", XBSE: "北", XHKG: "港"};
const statuses = {review: "研究中", inactive: "已停用", withdrawn: "已撤回"};
const roles = {primary: "主档", alternative: "备选", scenario: "情景"};
const stamp = new Intl.DateTimeFormat("sv-SE", {
  timeZone: "Asia/Shanghai", dateStyle: "short", timeStyle: "short",
});
const timestamp = iso => iso ? stamp.format(new Date(iso)) : "尚未同步";
const key = rev => rev.market + "." + rev.code;
const quotes = new Map();
const quoteStates = {live: "实时", delayed: "延迟", closed: "休市", stale: "过期", missing: "缺价", failed: "失败"};
const sourcesByName = {tencent: "腾讯", sina: "新浪"};
const quoteStamp = new Intl.DateTimeFormat("sv-SE", {
  timeZone: "Asia/Shanghai", dateStyle: "short", timeStyle: "medium",
});
let quoteEpoch = 0;
let quoteTimer;
let expiryTimer;
let fetching = false;
let ranking = null;
let board = null;
let boardDialog = null;
const choices = new Map();
const checks = new Map();
const maxChoices = 24;
let review = null;
let inspection = 0;
let inspectionTimer;
const authorizeHint = "在 Mac 上运行“授权盯盘.command”，按本机的设备名称与编号授权后，回到本页点“立即同步”。";
const monitorHint = "Ubuntu 上的 Chime 后台服务或桌面端会持续盯盘并同步到其他电脑。";
const watchMode = () => state?.online && ["add", "trial"].includes(state.watch_mode) ? state.watch_mode : "read";
const scopes = {read: "只读 · 可选档比较", add: "正式盯盘 · 仅新增", trial: "隔离试用 · 不写入正式盯盘"};

function el(tag, cls, ...content) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  node.append(...content);
  return node;
}

function action(name, cls, run, icon) {
  const button = el("button", cls, name);
  button.addEventListener("click", run);
  if (icon) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    const use = document.createElementNS(svg.namespaceURI, "use");
    use.setAttribute("href", "#i-" + icon);
    svg.setAttribute("aria-hidden", "true");
    svg.append(use);
    button.prepend(svg);
  }
  return button;
}

function groupRevisions(revisions) {
  const result = new Map();
  for (const rev of revisions) {
    if (!result.has(key(rev))) result.set(key(rev), []);
    result.get(key(rev)).push(rev);
  }
  for (const group of result.values()) {
    group.sort((a, b) => b.as_of.localeCompare(a.as_of) || b.seq - a.seq);
  }
  return result;
}

const mainLevel = rev => rev.levels.find(level => level.role === "primary");

// Imported prices have up to eight decimal places. Compare integer values
// before rounding, including when a difference is smaller than 0.01%.
function units(price) {
  const [whole, fraction = ""] = String(price).split(".");
  return BigInt(whole + fraction.padEnd(8, "0"));
}

function difference(price, level) {
  if (!price || !level) return null;
  const target = units(level.price);
  const delta = units(price) - target;
  const amount = delta < 0n ? -delta : delta;
  const percent = (amount * 20000n + target) / (2n * target);
  let label = (delta > 0n ? "+" : delta < 0n ? "−" : "") +
    percent / 100n + "." + String(percent % 100n).padStart(2, "0") + "%";
  if (delta && !percent) label = delta > 0n ? "<+0.01%" : ">−0.01%";
  return {delta, amount, label, target};
}

function gapLabel(price, level) {
  return difference(price, level)?.label || "—";
}

function paintDistance(node, rev, level) {
  const historical = groups.get(key(rev))[0] !== rev;
  const quote = quotes.get(key(rev));
  const diff = difference(historical ? rev.ask : quote?.price, level);
  const [amount, percent] = node.children;
  if (!diff) {
    node.classList.remove("reached");
    amount.textContent = historical ? "当期无卖一" : "价差 —";
    percent.textContent = "";
    return;
  }
  const {delta, amount: value, label} = diff;
  const lower = level.direction === "buy_below";
  const reached = lower ? delta <= 0n : delta >= 0n;
  const places = rev.currency === "HKD" ? 3 : 2;
  const decimals = String(value % 100000000n).padStart(8, "0").replace(/0+$/, "").padEnd(places, "0");
  const money = value / 100000000n + "." + decimals + (rev.currency === "HKD" ? " 港元" : " 元");
  const context = historical ? "当期 · " : quote.state === "live" ? "" : quoteStates[quote.state] + " · ";
  amount.textContent = context + (delta === 0n ? "正好到价" :
    reached ? "已达到 · " + (lower ? "低 " : "高 ") + money : (lower ? "还需跌 " : "还需涨 ") + money);
  percent.textContent = "距目标 " + label;
  node.classList.toggle("reached", reached && !context);
}

function expired(rev) {
  return rev.valid_until && rev.valid_until < timestamp(new Date()).slice(0, 10);
}

// Match the host's instrument and currency checks before requesting quotes.
// A five-digit code alone does not imply a HKD counter.
function supported({market, currency, code}) {
  if (market === "XHKG") {
    return currency === "HKD" && /^0[0-9]{4}$/.test(code) && code !== "00000" &&
      !(code >= "09000" && code <= "09599") && !(code >= "09700" && code <= "09849");
  }
  if (currency !== "CNY" || !/^[0-9]{6}$/.test(code) || code === "000000") return false;
  if (market === "XSHG") return /^(60|68|5[01235678])/.test(code);
  if (market === "XSHE") return /^(00|30|1[568])/.test(code);
  return market === "XBSE" && /^(83|87|88|920)/.test(code);
}

function quoteFor(rev) {
  return state?.online && !supported(rev) ? {state: "missing"} : quotes.get(key(rev));
}

function quoteInfo(quote) {
  if (!quote) return state?.online ? "等待报价" : "离线 · 无现价";
  if (quote.state === "failed") return "报价更新失败 · 请稍后重试";
  if (quote.price == null) return "暂无有效报价 · 研究快照仅供对照";
  const stamp = sourcesByName[quote.source] + " · " + quoteStamp.format(quote.at_ms) + " 北京时间";
  if (quote.state === "delayed" && quote.lag > 0) {
    const seconds = String(quote.lag % 60).padStart(2, "0");
    return stamp + " · 取价时延迟 " + Math.floor(quote.lag / 60) + " 分 " + seconds + " 秒 · 不触发提醒";
  }
  return ["delayed", "stale"].includes(quote.state) ? stamp + " · 不触发提醒" : stamp;
}

function paintRow(row, rev) {
  const quote = quoteFor(rev);
  const price = row.querySelector(".ask");
  price.querySelector("span").textContent = quote?.price ?? "—";
  price.querySelector("small").textContent = quote ? quoteStates[quote.state] : state?.online ? "…" : "离线";
  price.dataset.state = quote?.state || "";
  price.title = quoteInfo(quote) + " · " + rev.currency;
  row.lastElementChild.textContent = gapLabel(quote?.price, mainLevel(rev));
}

function updateSummary(band, rev) {
  const historical = groups.get(key(rev))[0] !== rev;
  const quote = quoteFor(rev);
  const price = historical ? rev.ask : quote?.price;
  const [latest, , gap] = band.querySelectorAll("dd");
  band.querySelector("dt").textContent = historical ? "当期卖一" :
    quote?.price ? quoteStates[quote.state] + "报价" : "最新价";
  latest.textContent = price ?? "—";
  gap.textContent = gapLabel(price, mainLevel(rev));
  band.querySelector(".quote-info").textContent = historical ?
    "历史版 · 价差按当期卖一计算" : quoteInfo(quote);
}

function refreshPrices(changed) {
  updateBoardRows();
  for (const row of $("items").querySelectorAll(".row")) {
    if (changed && !changed.has(row.dataset.key)) continue;
    paintRow(row, groups.get(row.dataset.key)[0]);
  }
  const band = $("detail").querySelector(".band");
  if (band && selected) {
    const revisions = groups.get(selected);
    const rev = revisions.find(r => r.id === version) || revisions[0];
    updateSummary(band, rev);
    $("detail").querySelectorAll(".distance").forEach((node, i) => paintDistance(node, rev, rev.levels[i]));
  }
}

function visibleSymbols() {
  const visible = new Set(selected ? [selected] : []);
  for (const row of boardDialog?.querySelectorAll(".top-row") || []) visible.add(row.dataset.key);
  const area = $("items").getBoundingClientRect();
  if (area.height) {
    for (const row of $("items").querySelectorAll(".row")) {
      const box = row.getBoundingClientRect();
      if (box.top >= area.bottom) break;
      if (box.bottom > area.top) visible.add(row.dataset.key);
    }
  }
  return [...visible].filter(id => supported(groups.get(id)[0]));
}

const boardStates = {
  settling: "内地收盘核对 · 暂不换榜",
  all_negative: "前十全负 · 仅提醒", closed: "休市 · 等待开市", degraded: "有效报价不足 · 暂不换榜",
  paused: "盯盘已暂停", error: "核对失败 · 等待重试", unavailable: "暂时不可用", changed: "请同步研究库",
};

function setBoard(data) {
  const button = $("top-board");
  board = data;
  button.hidden = !board;
  if (!board) {
    button.replaceChildren();
    boardDialog?.close();
    return;
  }
  const ready = ["ranked", "all_negative"].includes(board.state);
  if (ready && (board.head !== state.revisions.length || !board.symbols?.every(id => groups.has(id)))) {
    board = {state: "changed"};
  }
  const status = board.state === "ranked" ? "自动盯盘 " + board.selected + " 只" :
    boardStates[board.state] || boardStates.unavailable;
  const label = board.symbols ? "自动前十" : "自动榜";
  button.disabled = !board.symbols?.length;
  if (button.disabled) boardDialog?.close();
  button.classList.toggle("negative", board.state === "all_negative");
  button.replaceChildren(el("strong", "", label), el("span", "", status + (button.disabled ? "" : "  ›")));
  button.title = board.checked_at_ms ? timestamp(board.checked_at_ms) + " 北京时间" : status;
}

function updateBoardRows() {
  for (const row of boardDialog?.querySelectorAll(".top-row") || []) {
    const rev = groups.get(row.dataset.key)?.[0];
    if (!rev) continue;
    const q = quoteFor(rev);
    row.querySelector(".board-price").textContent = q?.price || "—";
    row.querySelector(".board-state").textContent = q ? quoteStates[q.state] : "核对中";
    row.querySelector(".board-gap").textContent = gapLabel(q?.price, mainLevel(rev));
    row.title = quoteInfo(q);
  }
}

$("top-board").addEventListener("click", () => {
  if (!state?.online || !board?.symbols?.length || boardDialog) return;
  const close = action("返回列表", "text", () => dialog.close());
  const list = el("div", "review-list");
  const message = board.state === "all_negative" ?
    "核对时前十均低于目标价，本轮仅提醒查看，自动档已退出。手动档照常盯盘。" :
    "已选入 " + board.selected + " 个自动档。已手动关注或排除的同价档不会重复加入。";
  const title = el("h2", "", "自动前十");
  title.id = "board-title";
  const dialog = el("dialog", "review board", title, el("p", "review-note small", message),
    el("p", "small muted", timestamp(board.checked_at_ms) + " 北京时间 · " +
       board.fresh + " 只可比 · 负值优先，按主档价差从低到高。下方报价实时更新，顺序按本轮核对结果。"),
    list, el("div", "review-actions", close));
  dialog.setAttribute("aria-labelledby", title.id);
  for (const [index, id] of board.symbols.entries()) {
    const rev = groups.get(id)[0];
    const row = action("", "top-row", () => {
      dialog.close();
      $("search").value = "";
      setMarket("all");
      select(id);
      currentRow()?.scrollIntoView({block: "nearest"});
    });
    row.dataset.key = id;
    row.append(el("span", "rank-number", index + 1), el("span", "top-symbol",
      el("strong", "", rev.name), el("small", "muted", markets[rev.market] + " " + rev.code)),
      el("span", "top-value", el("strong", "board-price"), el("small", "muted board-state")),
      el("span", "board-gap"));
    list.append(row);
  }
  boardDialog = dialog;
  dialog.addEventListener("close", () => {
    dialog.remove();
    boardDialog = null;
  }, {once:true});
  document.body.append(dialog);
  updateBoardRows();
  dialog.showModal();
  scheduleQuotes();
});

function gapForSort(id) {
  const q = quotes.get(id);
  if (!q || q.state === "stale") return null;
  return difference(q.price, mainLevel(groups.get(id)[0]));
}

function compareGap(a, b, signed) {
  if (!a || !b) return Number(!a) - Number(!b);
  // Preserve the exact ratios used on the host. Display rounding must
  // never put a smaller negative gap after a positive one.
  const field = signed ? "delta" : "amount";
  const diff = a[field] * b.target - b[field] * a.target;
  return diff < 0n ? -1 : diff > 0n ? 1 : 0;
}

// Ranking is an explicit, bounded pass over the current filter. Freeze the
// order afterwards so a new tick cannot move a row under the user's finger.
function startRanking() {
  ranking = null;
  if (!state?.online) {
    $("market-note").textContent = "离线 · 仅可查阅研究快照";
  } else if (!["nearest", "signed"].includes($("sort").value) || !$("items").querySelector(".row")) {
    $("market-note").textContent = "可见报价自动更新 · 价差按最新价相对目标价计算";
  } else {
    const ids = Array.from($("items").querySelectorAll(".row"), row => row.dataset.key);
    ranking = new Set(ids.filter(id => supported(groups.get(id)[0]) && !(quotes.get(id)?.next > Date.now())));
    rankProgress();
  }
}

function rankProgress() {
  if (!ranking) return;
  const items = $("items");
  if (ranking.size) {
    const count = items.childElementCount;
    $("market-note").textContent = "正在核对筛选结果 · " + (count - ranking.size) + " / " + count + " 只";
    return;
  }
  ranking = null;
  const active = items.contains(document.activeElement) ? document.activeElement : null;
  const signed = $("sort").value === "signed";
  const rows = [...items.children].map(row => ({row, distance: gapForSort(row.dataset.key)}));
  const count = rows.filter(entry => entry.distance).length;
  rows.sort((a, b) => compareGap(a.distance, b.distance, signed) ||
    a.row.dataset.key.localeCompare(b.row.dataset.key, "en"));
  items.replaceChildren(...rows.map(entry => entry.row));
  active?.focus({preventScroll: true});
  $("market-note").textContent = "可比较 " + count + " / " + rows.length +
    " 只 · " + (signed ? "主档价差率从低到高，含休市和延迟报价" : "按绝对价差率，过期或缺价排在末尾") +
    " · 同步后重排";
}

// The validity window comes from the host's clock. Charge the entire
// network round trip and account for both device sleep and clock changes.
function unpackQuote(q, feed, start, monotonic) {
  const next = Date.now() + Math.min(300000, Math.max(5000, Number(feed.refresh_ms) || 15000));
  if (!q || !["live", "closed", "stale", "delayed"].includes(q.state) ||
      !Object.hasOwn(sourcesByName, q.source) || !Number.isSafeInteger(q.at_ms) ||
      q.at_ms <= 0 || q.at_ms > 8640000000000000 ||
      !/^\d{1,12}(?:\.\d{1,8})?$/.test(q.price) || !(Number(q.price) > 0)) {
    return {state: "missing", next};
  }
  if (q.state !== "live") {
    const lag = Number.isSafeInteger(feed.checked_at_ms) ? Math.floor((feed.checked_at_ms - q.at_ms) / 1000) : 0;
    return {...q, next, lag};
  }
  const ttl = Number.isSafeInteger(q.valid_until_ms) && Number.isSafeInteger(feed.checked_at_ms)
    ? q.valid_until_ms - feed.checked_at_ms : 0;
  return {...q, next, expires: start + ttl, deadline: monotonic + ttl};
}

function expireQuotes() {
  clearTimeout(expiryTimer);
  const changed = new Set();
  const now = Date.now();
  const clock = performance.now();
  let next = Infinity;
  for (const [symbol, quote] of quotes) {
    if (quote.state !== "live") continue;
    const left = Math.min(quote.expires - now, quote.deadline - clock);
    if (left <= 0) {
      quote.state = "stale";
      changed.add(symbol);
    } else next = Math.min(next, left);
  }
  if (changed.size) refreshPrices(changed);
  if (next < Infinity && document.visibilityState === "visible") {
    expiryTimer = setTimeout(expireQuotes, Math.ceil(next));
  }
}

function scheduleQuotes(delay = 100) {
  clearTimeout(quoteTimer);
  if (state?.online && document.visibilityState === "visible") {
    quoteTimer = setTimeout(loadQuotes, delay);
  }
}

async function loadQuotes() {
  if (fetching || !state?.online || document.visibilityState !== "visible") return;
  const token = quoteEpoch;
  const start = Date.now();
  const monotonic = performance.now();
  const visible = visibleSymbols();
  if (!visible.length && !ranking?.size) return;
  const due = visible.filter(id => !(quotes.get(id)?.next > start));
  const symbols = [...new Set(ranking ? [...due, ...ranking] : due)].slice(0, 50);
  if (!symbols.length) {
    const delay = Math.min(...visible.map(id => quotes.get(id).next)) - start;
    return scheduleQuotes(Math.min(300000, Math.max(100, delay)));
  }
  fetching = true;
  try {
    const feed = await client.quotes(symbols);
    if (token !== quoteEpoch) return;
    setBoard(feed.top || null);
    for (const symbol of symbols) {
      quotes.set(symbol, unpackQuote(feed.quotes[symbol], feed, start, monotonic));
    }
  } catch {
    if (token !== quoteEpoch) return;
    if (board) setBoard({state:"unavailable"});
    for (const symbol of symbols) quotes.set(symbol, {state: "failed", next: Date.now() + 15000});
  } finally {
    if (token === quoteEpoch) {
      fetching = false;
      expireQuotes();
      refreshPrices(new Set(symbols));
      if (ranking) {
        symbols.forEach(id => ranking.delete(id));
        rankProgress();
      }
      scheduleQuotes(250);
    }
  }
}

function resetQuotes() {
  setBoard(null);
  quoteEpoch++;
  clearTimeout(quoteTimer);
  clearTimeout(expiryTimer);
  fetching = false;
  ranking = null;
  quotes.clear();
}

function listRow(rev) {
  const row = action("", "columns row", () => select(key(rev)));
  const hint = rev.status !== "review" ? statuses[rev.status] :
    expired(rev) ? "已过期" : rev.eligible === false ? "未通过" : "";
  const subtitle = el("span", "subtitle", markets[rev.market] + " " + rev.code);
  if (hint) subtitle.append(el("span", "warn", hint));
  const target = mainLevel(rev);
  row.dataset.key = key(rev);
  if (key(rev) === selected) row.setAttribute("aria-current", "true");
  row.append(
    el("span", "symbol", el("strong", "", rev.name), subtitle),
    el("span", "ask", el("span", ""), el("small", "")),
    el("span", "", target?.price ?? "—"),
    el("span", target ? "gap" : "muted"),
  );
  paintRow(row, rev);
  return row;
}

function renderList(reset = false) {
  const query = $("search").value.trim().toLowerCase();
  const rows = Array.from(groups.values(), group => group[0]).filter(rev =>
    (filter === "all" || (rev.market === "XHKG") === (filter === "hk")) &&
    (rev.name.toLowerCase().includes(query) || rev.code.includes(query))
  );
  const sort = $("sort").value;
  rows.sort((a, b) => {
    const code = () => key(a).localeCompare(key(b), "en");
    if (sort === "code") return a.code.localeCompare(b.code) || code();
    if (sort === "modified") return Date.parse(b.recorded_at) - Date.parse(a.recorded_at) || code();
    return b.as_of.localeCompare(a.as_of) || b.seq - a.seq;
  });
  const keepSelection = rows.some(rev => key(rev) === selected);
  if (!keepSelection) selected = rows.length ? key(rows[0]) : "";
  $("count").textContent = rows.length;
  $("items").replaceChildren(...rows.map(listRow));
  if (reset) $("items").scrollTop = 0;
  if (!rows.length) {
    const empty = el("div", "empty", groups.size ? "未找到匹配标的" : "主机暂无研究记录");
    if (groups.size) empty.append(action("清除筛选", "text", () => {
      $("search").value = "";
      setMarket("all");
    }));
    $("items").append(empty);
    $("workspace").classList.remove("reading");
  }
  if (!keepSelection || !reset) renderDetail(!keepSelection);
  startRanking();
  scheduleQuotes();
}

function setMarket(value) {
  filter = value;
  for (const button of $("markets").children) {
    button.setAttribute("aria-pressed", String(value === button.value));
  }
  renderList(true);
}

function select(id) {
  selected = id;
  version = null;
  tab = "summary";
  $("items").querySelector("[aria-current]")?.removeAttribute("aria-current");
  currentRow()?.setAttribute("aria-current", "true");
  $("workspace").classList.add("reading");
  renderDetail(true);
  scheduleQuotes();
  $("focus").focus({preventScroll: true});
}

function currentRow() {
  return Array.from($("items").children).find(row => row.dataset.key === selected);
}

function back() {
  $("workspace").classList.remove("reading");
  inspectLevels();
  currentRow()?.focus({preventScroll: true});
  scheduleQuotes();
}

function summary(rev) {
  const main = mainLevel(rev);
  const metrics = el("dl", "metrics");
  const add = (label, value) => metrics.append(el("div", "", el("dt", "", label), el("dd", "", value ?? "—")));
  add("最新价");
  add("主档目标", main?.price);
  add("距主档");
  const quoteDate = el("span", "", rev.quote_date ?? "日期未知");
  const footer = el("div", "footnote", el("span", "quote-info"),
    el("span", "", "研究快照 ", quoteDate, " · 卖一 " + (rev.ask ?? "—") + " · 收盘 " + (rev.close ?? "—")));
  const band = el("section", "band", metrics, footer);
  updateSummary(band, rev);
  return band;
}

function revisionIssue(rev) {
  if (rev !== groups.get(key(rev))[0]) return "历史版本只供比较，返回最新版后可选档。";
  if (rev.status !== "review") return "本版" + statuses[rev.status] + "，不能加入盯盘。";
  if (expired(rev)) return "本版已过期，不能加入盯盘。";
  if (rev.eligible === false) return "成交假设未通过，不能加入盯盘。";
  if (!supported(rev)) return "该市场、币种或代码暂不支持盯盘。";
  return state.online ? "" : "离线时不能选档或加入盯盘。";
}

function levelIssue(rev, level) {
  if (!["primary", "alternative"].includes(level.role)) return "仅供参考";
  const precision = rev.market === "XHKG" || /^(50|51|52|53|55|56|57|58|15|16|18)/.test(rev.code) ? 3 : 2;
  const digits = (level.price.split(".")[1] || "").replace(/0+$/, "");
  return digits.length > precision ? "最多 " + precision + " 位小数" : "";
}

const choiceId = (rev, level) => rev.id + ":" + level.key;

function updateTray() {
  $("tray").hidden = !choices.size;
  $("review-choices").textContent = {read: "查看清单", add: "核对加入", trial: "核对试用"}[watchMode()];
  const instruments = new Set(Array.from(choices.values(), entry => key(entry.rev)));
  $("choice-count").textContent = choices.size ? "已选 " + instruments.size + " 只 · " + choices.size + " 档" : "";
  $("detail").querySelectorAll(".pick").forEach(button => {
    const chosen = choices.has(button.dataset.choice);
    const full = !chosen && choices.size >= maxChoices;
    button.disabled = full;
    button.setAttribute("aria-pressed", String(chosen));
    button.textContent = full ? "已选满" : chosen ? "✓ 已选" : button.dataset.label;
  });
}

function clearChoices(keepSelection = false) {
  inspection++;
  clearTimeout(inspectionTimer);
  if (!keepSelection) choices.clear();
  if (review) {
    review.close();
    review.remove();
    review = null;
  }
  updateTray();
}

function paintChoices(rev, container) {
  const hint = container.querySelector(".pick-hint");
  if (!hint) return;
  const issue = revisionIssue(rev);
  const mode = watchMode();
  hint.textContent = issue || (mode === "read"
    ? "当前设备仅可查看，可先选档比较。"
    : scopes[mode] + "。可跨标的选档。");
  if (!issue && mode === "read") {
    hint.append(action("如何授权", "text", () => $("settings").click()));
  }
  container.querySelectorAll(".pick-slot").forEach((slot, i) => {
    const level = rev.levels[i];
    const id = choiceId(rev, level);
    const result = checks.get(id);
    const reason = levelIssue(rev, level) || (mode === "read" || result?.status === "ready" ? "" :
      result?.status === "exists" ? (mode === "trial" ? "已加入试用" : "已加入盯盘") :
      result?.reason || "核对中…");
    slot.replaceChildren();
    slot.hidden = Boolean(issue);
    if (issue) return;
    if (reason) {
      slot.append(el("span", "small muted", reason));
      return;
    }
    const pin = result?.automatic && mode !== "read";
    const button = action(pin ? "固定" : "选择", "pick", () => {
      if (!choices.delete(id) && choices.size < maxChoices && !revisionIssue(rev)) {
        choices.set(id, {rev, level});
      }
      updateTray();
    });
    button.setAttribute("aria-label", "选择 " + level.label + " " +
      (level.direction === "buy_below" ? "不高于 " : "不低于 ") + level.price + " " + rev.currency +
      (pin ? " 固定为手动档" : ""));
    if (pin) button.title = "当前已在自动榜，确认后保留为手动档";
    button.dataset.choice = id;
    button.dataset.label = pin ? "固定" : "选择";
    button.setAttribute("aria-pressed", String(choices.has(id)));
    slot.append(button);
  });
}

const forHost = ({rev, level}) => ({revision: rev.id, key: level.key});

// Never pair a server result with the wrong row, even if the host reordered
// them. A missing, unexpected or repeated row cannot enable confirmation.
function resultsFor(reply, items, mode) {
  if (reply?.mode !== mode || !Array.isArray(reply.items) || reply.items.length !== items.length) {
    throw new Error("请重新核对清单。");
  }
  const relation = item => item.revision + ":" + item.key;
  const results = new Map(reply.items.map(row => [relation(row), row]));
  return items.map(item => {
    const row = results.get(relation(item));
    if (!row || typeof row.reason !== "string") throw new Error("档位不匹配。");
    return row;
  });
}

function currentRevision() {
  const group = groups.get(selected);
  return group?.find(r => r.id === version) || group?.[0];
}

function refreshChoices() {
  const rev = currentRevision();
  if (rev) paintChoices(rev, $("detail"));
  updateTray();
}

window.addEventListener("research-watch-denied", () => {
  if (!state?.online) return;
  state.watch_mode = "read";
  checks.clear();
  clearChoices(true);
  refreshChoices();
  connection("盯盘权限不可用，仍可查看研究和行情。请核对本机授权。");
});

// Inspect alternatives independently. Only an explicit review of the user's
// selection can produce a confirmation plan or a same-target conflict.
function inspectLevels() {
  clearTimeout(inspectionTimer);
  const token = ++inspection;
  const rev = currentRevision();
  const mode = watchMode();
  if (mode === "read" || !rev || revisionIssue(rev) || tab !== "summary" || review ||
      document.visibilityState !== "visible" || !$("focus").clientHeight) return;
  const items = rev.levels.filter(level => !levelIssue(rev, level)).map(level => forHost({rev, level}));
  if (!items.length) return;
  inspectionTimer = setTimeout(async () => {
    try {
      const reply = await client.inspect(items);
      if (token !== inspection) return;
      let changed = false;
      for (const entry of resultsFor(reply, items, mode)) {
        const id = entry.revision + ":" + entry.key;
        const old = checks.get(id);
        if (old?.status !== entry.status || old?.reason !== entry.reason || old?.automatic !== entry.automatic) changed = true;
        checks.set(id, entry);
      }
      if (changed || $("detail").querySelector(".pick-hint button")) refreshChoices();
    } catch {
      if (token !== inspection) return;
      const hint = $("detail").querySelector(".pick-hint");
      if (hint) hint.replaceChildren("暂时无法核对盯盘状态。", action("重试", "text", inspectLevels));
    }
  }, 120);
}

function selectedReview() {
  if (!choices.size || review || !state?.online) return;
  inspection++;
  clearTimeout(inspectionTimer);
  const mode = watchMode();
  const trial = mode === "trial";
  const title = el("h2", "", "核对盯盘清单");
  title.id = "review-title";
  const list = el("div", "review-list");
  const backButton = action("返回选档", "text", () => dialog.close());
  const actions = el("div", "review-actions", backButton);
  const notice = el("p", "review-note small", authorizeHint);
  const dialog = el("dialog", "review", title, list, notice, actions);
  dialog.setAttribute("aria-labelledby", title.id);
  notice.setAttribute("aria-live", "polite");
  let check = 0;
  let sending = false;
  const active = token => token === check && review === dialog && dialog.open && state?.online && mode === watchMode();

  function draw(rows = [], done = false) {
    list.replaceChildren();
    Array.from(choices.values()).forEach(({rev, level}, i) => {
      const price = (level.direction === "buy_below" ? "≤ " : "≥ ") + level.price + " " + rev.currency;
      const row = el("div", "review-entry",
        el("div", "", el("strong", "", rev.name),
          el("p", "muted small", markets[rev.market] + " " + rev.code + " · " + level.label)),
        el("strong", "", price));
      if (!done) {
        const remove = action("", "icon", () => {
          choices.delete(choiceId(rev, level));
          updateTray();
          if (!choices.size) dialog.close();
          else preview();
        }, "close");
        remove.setAttribute("aria-label", "移除 " + rev.name + " " + level.label);
        row.append(remove);
      }
      row.append(el("p", "review-result small muted", "研究日 " + rev.as_of +
        (rev.valid_until ? " · 有效至 " + rev.valid_until : " · 未设到期日")));
      if (rows[i] && rows[i].status !== "ready") {
        row.append(el("p", "review-result small " + (done ? "" : "warn"), rows[i].reason));
      } else if (rows[i]?.automatic) {
        row.append(el("p", "review-result small", "当前在自动榜，确认后将保留为手动档。"));
      }
      list.append(row);
    });
  }

  async function preview() {
    const token = ++check;
    actions.replaceChildren(backButton);
    draw();
    if (mode === "read") return;
    const items = Array.from(choices.values(), forHost);
    notice.textContent = "正在核对最新版本与已有规则…";
    try {
      const reply = await client.preview(items);
      if (!active(token)) return;
      const statuses = resultsFor(reply, items, mode);
      for (const result of statuses) {
        if (result.status !== "duplicate") checks.set(result.revision + ":" + result.key, result);
      }
      refreshChoices();
      if (statuses.some(item => item.status !== "ready") ||
          typeof reply.plan !== "string" || !reply.plan) {
        draw(statuses);
        notice.textContent = "清单中有不可加入的档位。请移除后再核对，已有规则保持不变。";
        return;
      }
      draw(statuses);
      notice.textContent = (trial ? "隔离试用，仅新增到试用工作区。" : "仅新增正式盯盘，已有手动规则保持不变。") +
        "到价提醒，缓冲 0%，每日一次。" + (trial ? "" : monitorHint);
      actions.append(action(trial ? "确认加入试用" : "确认加入正式盯盘", "primary",
        () => submit(items, reply.plan, token)));
    } catch (error) {
      if (!active(token)) return;
      notice.textContent = error.status === 409 ? "研究记录已变化，请同步后重新选档。" :
        "未能核对清单，尚未提交。";
      actions.append(action("重新核对", "primary", preview));
    }
  }

  async function submit(items, plan, token) {
    if (sending || !active(token)) return;
    sending = true;
    for (const button of dialog.querySelectorAll("button")) button.disabled = true;
    notice.textContent = "正在等待主机确认…";
    try {
      const reply = await client.add(items, plan);
      if (!active(token)) return;
      const statuses = resultsFor(reply, items, mode);
      if (typeof reply.receipt !== "string" || !reply.receipt.trim() || typeof reply.replayed !== "boolean" ||
          statuses.some(item => !["added", "exists"].includes(item.status))) throw new Error("未取得有效回执。");
      draw(statuses, true);
      const added = statuses.filter(item => item.status === "added").length;
      title.textContent = reply.replayed ? "已核对原回执" : "已新增 " + added + " 档" + (trial ? "（试用）" : "");
      notice.textContent = trial ? "试用完成。正式盯盘保持不变。" : monitorHint;
      for (const row of statuses) {
        checks.set(row.revision + ":" + row.key, {...row, status: "exists"});
      }
      choices.clear();
      refreshChoices();
      const done = action("完成", "primary", () => dialog.close());
      actions.replaceChildren(done);
      done.focus();
    } catch (error) {
      if (!active(token)) return;
      check++; // A failed plan cannot be submitted a second time.
      actions.replaceChildren(backButton, action("重新核对", "primary", preview));
      notice.textContent = error.status === 409 ? "研究版本或盯盘状态已变化，请重新核对清单。" :
        "暂未收到确定回执。请先核对盯盘状态。";
      for (const button of dialog.querySelectorAll("button")) button.disabled = false;
    } finally {
      sending = false;
    }
  }
  dialog.addEventListener("cancel", event => { if (sending) event.preventDefault(); });
  dialog.addEventListener("close", () => {
    if (review === dialog) {
      review = null;
      inspectLevels();
    }
    dialog.remove();
  }, {once: true});
  document.body.append(dialog);
  review = dialog;
  dialog.showModal();
  backButton.focus();
  preview();
}

function levels(rev) {
  const section = el("section", "block", el("h3", "", "复核价位"));
  if (!rev.levels.length) section.append(el("p", "muted", "本版未列出价位。"));
  else {
    const basis = groups.get(key(rev))[0] === rev ? "最新价" : "当期卖一";
    section.append(el("p", "small muted", "距目标 = （" + basis + " − 目标价）÷ 目标价"));
    section.append(el("p", "small muted pick-hint"));
  }
  for (const level of rev.levels) {
    const description = el("div", "descriptor", el("strong", "", level.label || roles[level.role]));
    if (level.note) description.append(el("p", "small muted", level.note));
    const movement = el("div", "distance", el("span", ""), el("span", ""));
    paintDistance(movement, rev, level);
    const item = el("div", "level",
      el("span", "tag " + level.role, roles[level.role]),
      description, el("span", "amount", level.direction === "buy_below" ? "≤ " : "≥ ",
        el("strong", "", level.price)), movement, el("div", "pick-slot"));
    if (level.source) {
      const {file, row, column, position} = level.source;
      item.append(el("details", "citation small", el("summary", "", "查看出处"),
        position ? el("p", "", "来源表 " + position) : "",
        el("p", "", "第 " + row + " 行 · 「" + column + "」列"), el("p", "muted", file)));
    }
    section.append(item);
  }
  paintChoices(rev, section);
  section.append(el("p", "caption muted", "价位用于复核研究假设，不构成交易建议。"));
  return section;
}

function overview(rev) {
  const meta = el("dl", "facts");
  const row = (name, value) => meta.append(el("dt", "", name), el("dd", "", value || "—"));
  row("研究方法", rev.method);
  row("通路", rev.channel);
  row("有效期至", rev.valid_until);
  row("版本说明", rev.edition);
  row("版本入库时间", timestamp(rev.recorded_at) + "（北京时间）");
  const section = el("section", "block", el("h3", "", "研究摘要"), el("p", "prose", rev.summary || "本版无摘要。"));
  for (const [name, text] of [["复核条件", rev.conditions], ["失效条件", rev.invalidation]]) {
    if (text) section.append(el("h4", "", name), el("p", "prose", text));
  }
  return el("div", "", levels(rev), section, el("section", "block", el("h3", "", "研究记录"), meta));
}

function changes(before, after) {
  const list = el("div", "diff");
  const oldLevels = new Map(before.levels.map(level => [level.key, level]));
  const newLevels = new Map(after.levels.map(level => [level.key, level]));
  for (const id of new Set([...oldLevels.keys(), ...newLevels.keys()])) {
    const old = oldLevels.get(id);
    const next = newLevels.get(id);
    const changedDirection = old && next && old.direction !== next.direction;
    const amount = level => {
      if (!level) return "—";
      if (!changedDirection) return level.price;
      return (level.direction === "buy_below" ? "≤ " : "≥ ") + level.price;
    };
    const label = level => roles[level.role] + (level.label ? " · " + level.label : "");
    if (old && next && amount(old) === amount(next) && label(old) === label(next)) continue;
    let name = label(next || old);
    if (old && next && label(next) !== label(old)) name = label(old) + " → " + label(next);
    list.append(el("div", "change", el("span", "muted", name),
      el("strong", "", amount(old) + " → " + amount(next))));
  }
  if (before.status !== after.status)
    list.append(el("div", "change", "状态", statuses[before.status] + " → " + statuses[after.status]));
  if (!list.childElementCount) list.append(el("p", "muted", "价位与上一版一致"));
  return list;
}

function switchVersion(id) {
  version = id;
  tab = "summary";
  renderDetail(true);
  $("focus").focus({preventScroll: true});
}

function timeline(group, current) {
  const list = el("ol", "timeline");
  group.forEach((rev, i) => {
    const header = el("div", "version", el("strong", "", rev.as_of));
    if (!i) header.append(el("span", "tag primary", "最新版"));
    if (rev.id === current.id) header.append(el("span", "muted small", "正在查看"));
    else if (i) header.append(action("查看该版", "text", () => switchVersion(rev.id)));
    const item = el("li", "", header, el("h4", "", rev.edition || "未命名版本"),
      el("p", "small muted", "入库于 ", el("time", "", timestamp(rev.recorded_at)), " · 北京时间"));
    if (rev.reason) item.append(el("p", "reason", rev.reason));
    if (group[i + 1]) item.append(changes(group[i + 1], rev));
    else item.append(el("p", "small muted", "最早收录的版本"));
    list.append(item);
  });
  return list;
}

function sources(rev) {
  const reports = el("section", "block", el("h3", "", "关联报告"));
  if (!rev.reports.length) reports.append(el("p", "muted", "本版未关联报告。"));
  for (const report of rev.reports) {
    const item = action("", "reference", () => openReport(rev, report), "report");
    const caption = el("span", "", el("strong", "", report.title),
      el("span", "small muted", report.label || report.anchor || "全文"));
    if (report.file && report.file_modified_at) {
      caption.append(el("span", "small muted", report.file + " · 文件修改于 " +
        timestamp(report.file_modified_at) + "（北京时间）"));
    }
    item.append(caption);
    reports.append(item);
  }
  const files = el("section", "block", el("h3", "", "数据出处"));
  if (!rev.sources.length) files.append(el("p", "muted", "本版未提供来源位置。"));
  const disambiguate = rev.levels.some(level => level.source?.position);
  for (const [index, source] of rev.sources.entries()) {
    const positions = [];
    if (source.row != null) positions.push("第 " + source.row + " 行");
    if (source.columns.length) positions.push(source.columns.join("、") + " 列");
    files.append(el("div", "file", disambiguate ? el("p", "small muted", "来源表 " + (index + 1)) : "", el("p", "", source.file), el("p", "small muted", positions.join(" · "))));
  }
  return el("div", "", reports, files);
}

function tabs(group, rev) {
  const controls = el("div", "tabs");
  controls.setAttribute("role", "group");
  controls.setAttribute("aria-label", "研究内容");
  const body = el("div", "");
  const panels = [
    ["summary", "研究概览", () => overview(rev)],
    ["history", "历次修订", () => timeline(group, rev)],
    ["sources", "资料来源", () => sources(rev)],
  ];
  function refresh() {
    for (const control of controls.children) control.setAttribute("aria-pressed", String(control.value === tab));
    body.replaceChildren(panels.find(panel => panel[0] === tab)[2]());
    updateTray();
    inspectLevels();
  }
  for (const [name, title] of panels) {
    const button = action(title, "", () => {
      tab = name;
      refresh();
    });
    button.value = name;
    if (name === "history") button.append(el("span", "small", group.length));
    controls.append(button);
  }
  refresh();
  return el("div", "", controls, body);
}

function renderDetail(reset) {
  if (reset) {
    $("focus").scrollTop = 0;
    if ($("detail").dataset.key !== selected) {
      tab = "summary";
      version = null;
    }
  }
  $("detail").dataset.key = selected;
  if (!selected) {
    $("detail").replaceChildren(el("div", "empty", "选择标的后查看研究详情"));
    return;
  }
  const group = groups.get(selected);
  const rev = group.find(item => item.id === version) || group[0];
  const label = markets[rev.market] + " " + rev.code + "  ·  " + rev.currency;
  const info = el("div", "kicker", label, el("span", "tag", statuses[rev.status]));
  if (expired(rev)) info.append(el("span", "tag warn", "已过期"));
  const qualifier = rev.eligible == null ? "未核实" : rev.eligible ? "通过" : "未通过";
  const meta = el("p", "muted small", "研究日期 " + rev.as_of + " · ",
    el("span", rev.eligible ? "" : "warn", "成交假设" + qualifier));
  const head = el("div", "heading", el("div", "", info, el("h1", "", rev.name), meta));
  if (rev.reports.length) {
    head.append(action("阅读报告", "primary read", () => openReport(rev, rev.reports[0]), "book"));
  }
  const detail = $("detail");
  detail.replaceChildren(action("返回列表", "back text", back, "back"));
  if (rev !== group[0]) {
    detail.append(el("div", "historical", el("strong", "", "历史版本"),
      action("返回最新版", "text", () => switchVersion(null))));
  }
  detail.append(head, summary(rev), tabs(group, rev));
  updateTray();
}

$("clear-choices").addEventListener("click", () => {
  choices.clear();
  updateTray();
});
$("review-choices").addEventListener("click", selectedReview);
$("search").addEventListener("input", () => renderList(true));
$("sort").addEventListener("change", () => renderList(true));
$("items").addEventListener("scroll", () => scheduleQuotes(), {passive: true});
window.addEventListener("resize", () => scheduleQuotes());
window.matchMedia("(max-width: 47.5rem)").addEventListener("change", inspectLevels);
for (const button of $("markets").children) {
  button.addEventListener("click", () => setMarket(button.value));
}

// Parse in an inert template and construct a fresh DOM, copying only text and
// permitted HTML elements. Remote IDs are kept out of the application namespace.
const reportTags = new Set("p h1 h2 h3 h4 h5 h6 ul ol li strong em del s blockquote pre code a hr br table thead tbody tr th td sup sub".split(" "));

function renderReport(article, html) {
  const template = document.createElement("template");
  template.innerHTML = html;
  const anchors = new Map();
  const chapters = [];
  const jump = target => target.scrollIntoView({block: "start"});
  function locate(name) {
    const hash = name.replace(/^#/, "");
    let target = anchors.get(hash);
    if (!target) {
      try { target = anchors.get(decodeURIComponent(hash)); }
      catch { return false; }
    }
    if (target) jump(target);
    return Boolean(target);
  }

  function addLink(element, href) {
    if (href.startsWith("#")) {
      element.href = "#";
      element.addEventListener("click", event => {
        event.preventDefault();
        if (href === "#") jump(article);
        else locate(href);
      });
    } else if (/^https?:\/\//i.test(href)) {
      let url;
      try { url = new URL(href); } catch { return; }
      if (!["https:", "http:"].includes(url.protocol) || url.username || url.password) return;
      element.href = url.href;
      element.target = "_blank";
      element.rel = "noopener noreferrer";
    }
  }
  function copy(source, parent) {
    if (source.nodeType === Node.TEXT_NODE) {
      parent.append(source.data);
      return;
    }
    const tag = source.localName;
    if (source.namespaceURI !== "http://www.w3.org/1999/xhtml" || !reportTags.has(tag)) return;
    const node = document.createElement(tag);
    if (source.id && !anchors.has(source.id)) anchors.set(source.id, node);
    if (tag === "a") addLink(node, source.getAttribute("href") || "");
    if (/^h[1-6]$/.test(tag)) chapters.push(node);
    for (const child of source.childNodes) copy(child, node);
    if (tag === "table") {
      const scroll = el("div", "table-wrap", node);
      scroll.tabIndex = 0;
      parent.append(scroll);
    } else parent.append(node);
  }
  for (const node of template.content.childNodes) copy(node, article);
  return {locate, chapters, jump};
}

async function openReport(rev, report) {
  const title = el("h2", "", report.title);
  title.id = "report-title";
  const meta = [rev.name, rev.as_of, rev.edition].filter(Boolean).join(" · ");
  const close = action("", "icon", () => dialog.close(), "close");
  close.setAttribute("aria-label", "关闭报告");
  const toolbar = el("div", "reader-tools");
  const article = el("article", "report");
  const status = el("p", "reader-note muted", "正在读取报告…");
  status.setAttribute("role", "status");
  const dialog = el("dialog", "reader",
    el("header", "reader-bar", close, el("div", "", title, el("p", "small muted", meta)), toolbar),
    status, el("div", "pages", article));
  dialog.setAttribute("aria-labelledby", title.id);
  const token = generation;
  const active = () => token === generation && reader === dialog && dialog.open;
  reader = dialog;
  dialog.addEventListener("close", () => {
    dialog.remove();
    if (reader === dialog) reader = null;
  }, {once: true});
  document.body.append(dialog);
  dialog.showModal();
  try {
    const result = await client.report(report.id);
    if (!active()) return;
    if (result.id !== report.id) throw new Error("报告与所选版本不匹配。");
    title.textContent = result.title || report.title;
    title.title = title.textContent;
    const {locate, chapters, jump} = renderReport(article, result.html);
    status.hidden = true;
    if (chapters.length > 1) {
      const menu = el("select", "");
      menu.setAttribute("aria-label", "报告目录");
      menu.append(new Option("目录", ""));
      chapters.forEach((node, i) => menu.append(new Option(node.textContent.slice(0, 120), String(i))));
      menu.addEventListener("change", () => {
        if (menu.value !== "") jump(chapters[Number(menu.value)]);
        menu.value = "";
      });
      toolbar.append(menu);
    }
    if (report.anchor && locate(report.anchor)) {
      toolbar.append(action("定位原文", "text", () => locate(report.anchor)));
    } else {
      if (report.anchor) {
        status.textContent = "未找到引用段落，已显示全文。";
        status.hidden = false;
      }
      toolbar.append(action("回到顶部", "text", () => jump(article)));
    }
  } catch (error) {
    if (!active()) return;
    article.replaceChildren();
    status.hidden = false;
    status.textContent = error.message || "暂时无法打开报告。";
  }
}

function message(id, text = "") {
  $(id).textContent = text;
  $(id).hidden = !text;
}

function lock(error = "") {
  generation++;
  resetQuotes();
  clearChoices();
  checks.clear();
  if (reader) {
    reader.close();
    reader.remove();
    reader = null;
  }
  $("device").close();
  state = null;
  retry = "";
  resync = false;
  $("resume").hidden = true;
  $("device").classList.remove("exit-only");
  setPending("");
  $("desk").hidden = true;
  $("search").value = $("code").value = "";
  $("offline").checked = false;
  groups.clear();
  tab = "summary";
  version = null;
  delete $("detail").dataset.key;
  for (const button of $("markets").children) button.setAttribute("aria-pressed", String(button.value === "all"));
  selected = "";
  filter = "all";
  $("sort").selectedIndex = 0;
  $("workspace").classList.remove("reading");
  $("items").replaceChildren();
  $("detail").replaceChildren();
  for (const id of ["count", "signal", "stamp", "device-name", "device-id", "device-status",
    "device-stamp", "watch-role", "watch-help", "market-note"]) $(id).textContent = "";
  message("notice");
  message("activity");
  message("device-activity");
  message("device-error");
  $("waiting").hidden = true;
  $("gate").hidden = false;
  $("pair").hidden = false;
  message("gate-error", error);
}

function suspend(result) {
  lock();
  retry = result.retry;
  const actions = {
    sync: ["已配对，等待连接", "联网后将自动同步，无需再次输入配对码。", "重新连接"],
    verify: ["等待核实配对", "配对时连接中断，联网后将自动核实授权状态。", "检查授权"],
    cleanup: ["本地副本待清理", "其他页面正在清理副本。如已关闭该页面，可在这里继续。", "继续清理"],
    clearing: ["正在清除本机数据", "研究内容已从页面移除。", ""],
    erase: ["本地副本删除失败", "页面已清空。请检查浏览器的存储权限后重试，副本可能仍保存在此设备上。", "重试删除"],
    logout: ["等待主机确认退出", "已清空页面和本地副本，联网后会自动完成退出。", "重试退出"],
  };
  const [title, notice, label] = actions[retry];
  $("pair").hidden = true;
  $("resume").hidden = false;
  $("retry-title").textContent = title;
  $("explanation").textContent = (result.notice ? result.notice + " " : "") + notice;
  $("retry").textContent = label;
  $("retry").hidden = !label;
  $("exit").hidden = retry !== "sync" && retry !== "verify";
}

function setPending(operation) {
  pending = operation;
  for (const id of ["connect", "code", "keep", "refresh", "offline", "leave", "clear", "retry", "exit"]) {
    $(id).disabled = Boolean(operation);
  }
  $("refresh").classList.toggle("spinning", operation === "sync");
  if (!operation) {
    message("activity");
    message("device-activity");
    $("waiting").hidden = true;
  }
}

function connection(error = "") {
  const signal = state.online ? "已连接" : "离线";
  $("signal").textContent = $("device-status").textContent = signal;
  $("signal").classList.toggle("offline", !state.online);
  $("device-name").textContent = state.label || "此设备";
  $("device-id").textContent = state.device?.slice(0, 8) || "—";
  $("watch-role").textContent = state.online ? scopes[watchMode()] : "等待联网核对";
  message("watch-help", state.online && watchMode() === "read" ? authorizeHint : "");
  $("device-stamp").textContent = state.syncedAt ? timestamp(state.syncedAt) + "（北京时间）" : "尚未同步";
  $("stamp").textContent = state.syncedAt ? "上次同步 " + timestamp(state.syncedAt) : "尚未同步";
  $("offline").checked = state.keep;
  const offline = state.keep ? "正在查看离线副本" : "主机暂不可用";
  message("notice", error || (state.online ? "" : offline + " · " + $("stamp").textContent));
  if (!state.online) {
    clearChoices();
    checks.clear();
    refreshChoices();
    resetQuotes();
    refreshPrices();
    startRanking();
  } else scheduleQuotes();
}

function show(result) {
  if (result.retry) return suspend(result);
  if (!result.authorized || pending === "clear") {
    lock(state && pending !== "clear" ? "此设备未授权，请重新配对。" : "");
    return;
  }
  // Successful refreshes with unchanged immutable revisions must not replace
  // focused controls, report content, or a scrolled detail pane.
  const reconnect = !state?.online;
  const previousMode = watchMode();
  const changed = !state || state.device !== result.device || state.library !== result.library ||
    state.revisions.length !== result.revisions.length ||
    result.revisions.some((rev, i) => rev.id !== state.revisions[i].id);
  if (retry) {
    retry = "";
    $("resume").hidden = true;
    $("device").close();
    $("device").classList.remove("exit-only");
  }
  state = {...result, revisions: result.revisions.slice()};
  $("gate").hidden = true;
  $("desk").hidden = false;
  connection();
  if (changed) {
    if (choices.size) message("notice", "研究版本已更新，原清单已清空，请重新选档。");
    clearChoices();
    checks.clear();
    resetQuotes();
    groups = groupRevisions(state.revisions);
    renderList();
  } else if (reconnect || previousMode !== watchMode()) {
    clearChoices(previousMode === "read" && watchMode() !== "read");
    checks.clear();
    refreshChoices();
    inspectLevels();
    if (reconnect) startRanking();
  } else if (pending === "sync") {
    inspectLevels();
  }
}

async function run(operation, request) {
  if (pending) return;
  const token = generation;
  setPending(operation);
  if (operation !== "offline") lastRefresh = Date.now();
  message("gate-error");
  message("device-error");
  try {
    const result = await request();
    if (token === generation) show(result);
  } catch (error) {
    if (token !== generation) return;
    const problem = error.message || "连接失败，请稍后重试。";
    if (retry) suspend({retry, notice: problem});
    else if (!state) lock(problem);
    else {
      if (operation === "sync") state.online = false;
      connection(problem);
      message("device-error", problem);
    }
  } finally {
    if (token === generation) setPending("");
    if (resync && !pending) {
      resync = false;
      sync();
    }
  }
}

function sync() {
  if ((state || retry) && retry !== "clearing" && !pending) run("sync", () => client.sync());
}

function confirmExit(confirm) {
  $("leave").hidden = confirm;
  $("confirm").hidden = !confirm;
  if (confirm) $("cancel").focus();
}

$("pair").addEventListener("submit", event => {
  event.preventDefault();
  const code = $("code").value.trim();
  $("code").value = "";
  run("pair", () => client.pair(code, $("keep").checked));
});
$("retry").addEventListener("click", sync);
$("exit").addEventListener("click", () => {
  $("device").classList.add("exit-only");
  $("device").showModal();
  confirmExit(true);
});
$("refresh").addEventListener("click", () => {
  quoteEpoch++;
  fetching = false;
  clearTimeout(quoteTimer);
  for (const quote of quotes.values()) quote.next = 0;
  startRanking();
  sync();
});
$("settings").addEventListener("click", () => {
  confirmExit(false);
  $("device").showModal();
});
$("dismiss").addEventListener("click", () => $("device").close());
$("offline").addEventListener("change", () => run("offline", () => client.offline($("offline").checked)));
$("leave").addEventListener("click", () => confirmExit(true));
$("cancel").addEventListener("click", () => retry ? $("device").close() : confirmExit(false));
$("clear").addEventListener("click", () => run("clear", () => client.clear()));
window.addEventListener("research-progress", event => {
  if (!pending) return;
  if (!state) {
    $("pair").hidden = true;
    message("waiting", (pending === "pair" && event.detail.startsWith("正在同步") ? "已配对 · " : "") + event.detail);
  } else {
    message("activity", event.detail);
    message("device-activity", event.detail);
  }
});
window.addEventListener("research-session-cleared", event => {
  if (event.detail?.retry) suspend(event.detail);
  else if (event.detail?.revoked) lock("此设备的授权已失效，请重新配对。");
  else lock(pending === "clear" || retry === "clearing" || retry === "logout" ? "" : "此设备已断开，请重新配对。");
});
window.addEventListener("online", () => {
  if (pending) resync = true;
  else sync();
});
window.addEventListener("research-copy-changed", event => {
  if (state) {
    state.keep = event.detail;
    connection();
  }
  if (pending) resync = true;
  else sync();
});
window.addEventListener("pageshow", event => {
  if (event.persisted) {
    expireQuotes();
    sync();
  }
});
setInterval(() => {
  if (document.visibilityState === "visible" && navigator.onLine && Date.now() - lastRefresh >= 120000) sync();
}, 30000);
window.addEventListener("offline", () => {
  if (state) {
    state.online = false;
    connection();
  }
});
document.addEventListener("visibilitychange", () => {
  expireQuotes();
  scheduleQuotes();
  inspectLevels();
  if (document.visibilityState === "visible" && Date.now() - lastRefresh >= 120000) sync();
});
run("restore", () => client.restore());

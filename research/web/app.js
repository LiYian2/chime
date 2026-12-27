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

function distance(rev, level = mainLevel(rev)) {
  if (rev.ask == null || !(Number(level?.price) > 0)) return null;
  const percent = (Number(rev.ask) / Number(level.price) - 1) * 100;
  return Number.isFinite(percent) ? percent : null;
}

function gapLabel(percent) {
  if (percent == null) return "—";
  const value = Math.abs(percent).toFixed(2);
  const sign = percent < 0 ? "−" : percent > 0 ? "+" : "";
  if (value === "0.00" && percent !== 0) return percent > 0 ? "<+0.01%" : ">−0.01%";
  return sign + value + "%";
}

function expired(rev) {
  return rev.valid_until && rev.valid_until < timestamp(new Date()).slice(0, 10);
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
    el("span", "ask", rev.ask ?? "—"),
    el("span", "", target?.price ?? "—"),
    el("span", target && rev.ask != null ? "gap" : "muted", gapLabel(distance(rev))),
  );
  return row;
}

function renderList(reset = false) {
  const query = $("search").value.trim().toLowerCase();
  const rows = Array.from(groups.values(), group => group[0]).filter(rev =>
    (filter === "all" || (rev.market === "XHKG") === (filter === "hk")) &&
    (rev.name.toLowerCase().includes(query) || rev.code.includes(query))
  );
  const sort = $("sort").value;
  const nearest = rev => Math.abs(distance(rev) ?? Infinity);
  rows.sort((a, b) => {
    const code = () => key(a).localeCompare(key(b), "en");
    if (sort === "code") return a.code.localeCompare(b.code) || code();
    if (sort === "nearest") return nearest(a) - nearest(b) || code();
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
  $("focus").focus({preventScroll: true});
}

function currentRow() {
  return Array.from($("items").children).find(row => row.dataset.key === selected);
}

function back() {
  $("workspace").classList.remove("reading");
  currentRow()?.focus({preventScroll: true});
}

function summary(rev) {
  const main = mainLevel(rev);
  const metrics = el("dl", "metrics");
  const add = (label, value) => metrics.append(el("div", "", el("dt", "", label), el("dd", "", value ?? "—")));
  add("卖一快照", rev.ask);
  add("主档目标", main?.price);
  add("距主档", gapLabel(distance(rev)));
  const quoteDate = el("span", "", rev.quote_date ?? "日期未知");
  const footer = el("div", "footnote", el("span", "", quoteDate, " · 收盘 " + (rev.close ?? "—")),
    el("span", "", "距主档 = (卖一 ÷ 主档 − 1) × 100%"));
  return el("section", "band", metrics, footer);
}

function levels(rev) {
  const section = el("section", "block", el("h3", "", "复核价位"));
  if (!rev.levels.length) section.append(el("p", "muted", "本版未列出价位。"));
  for (const level of rev.levels) {
    const description = el("div", "descriptor", el("strong", "", level.label || roles[level.role]));
    if (level.note) description.append(el("p", "small muted", level.note));
    const item = el("div", "level",
      el("span", "tag " + level.role, roles[level.role]),
      description, el("span", "amount", level.direction === "buy_below" ? "≤ " : "≥ ",
        el("strong", "", level.price)));
    if (level.source) {
      const {file, row, column, position} = level.source;
      item.append(el("details", "citation small", el("summary", "", "查看出处"),
        position ? el("p", "", "来源表 " + position) : "",
        el("p", "", "第 " + row + " 行 · 「" + column + "」列"), el("p", "muted", file)));
    }
    section.append(item);
  }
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
}

$("search").addEventListener("input", () => renderList(true));
$("sort").addEventListener("change", () => renderList(true));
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
  for (const id of ["count", "signal", "stamp", "device-name", "device-status", "device-stamp"]) $(id).textContent = "";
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
  $("device-stamp").textContent = state.syncedAt ? timestamp(state.syncedAt) + "（北京时间）" : "尚未同步";
  $("stamp").textContent = state.syncedAt ? "上次同步 " + timestamp(state.syncedAt) : "尚未同步";
  $("offline").checked = state.keep;
  const offline = state.keep ? "正在查看离线副本" : "主机暂不可用";
  message("notice", error || (state.online ? "" : offline + " · " + $("stamp").textContent));
}

function show(result) {
  if (result.retry) return suspend(result);
  if (!result.authorized || pending === "clear") {
    lock(state && pending !== "clear" ? "此设备未授权，请重新配对。" : "");
    return;
  }
  // Successful refreshes with unchanged immutable revisions must not replace
  // focused controls, report content, or a scrolled detail pane.
  const changed = !state || state.revisions.length !== result.revisions.length ||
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
    groups = groupRevisions(state.revisions);
    renderList();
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
$("refresh").addEventListener("click", sync);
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
window.addEventListener("pageshow", event => { if (event.persisted) sync(); });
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
  if (document.visibilityState === "visible" && Date.now() - lastRefresh >= 120000) sync();
});
run("restore", () => client.restore());

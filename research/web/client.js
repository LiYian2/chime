// A complete research snapshot and its documents commit together. Quotes,
// watch requests and receipts never enter the offline copy.
const dbName = "chime-research-1";
const prefsKey = dbName + "-control";
const empty = () => ({authorized: false, online: false, keep: false, label: "", syncedAt: "", revisions: []});
let current = empty();
let connection;
let retryDiscard = null;
let inTab = Promise.resolve();
const serial = fn => {
  if (navigator.locks) return navigator.locks.request(dbName, fn);
  const task = inTab.then(fn, fn);
  inTab = task.catch(() => {});
  return task;
};

function prefs() {
  return JSON.parse(localStorage.getItem(prefsKey) || "{}");
}

function settings(changes, stamp = crypto.randomUUID()) {
  const value = {...prefs(), ...changes, stamp};
  localStorage.setItem(prefsKey, JSON.stringify(value));
  return value;
}

// A paired browser can retry without another invitation. These states never
// contain prices, a device name, or a report, even while deletion is pending.
function standby(retry = "sync", notice = "") {
  current = empty();
  return {...current, retry, notice};
}

function reset(result = empty()) {
  current = empty();
  window.dispatchEvent(new CustomEvent("research-session-cleared", {detail: result}));
}

function progress(text) {
  window.dispatchEvent(new CustomEvent("research-progress", {detail: text}));
}

window.addEventListener("offline", () => {
  if (!current.authorized) return;
  if (current.keep) current = {...current, online: false, watch_mode: "read"};
  else reset(standby());
});

window.addEventListener("storage", e => {
  if (e.key && e.key !== prefsKey) return;
  const before = JSON.parse(e.oldValue || "{}");
  const now = prefs();
  const notify = () => window.dispatchEvent(new CustomEvent("research-copy-changed", {detail: Boolean(now.keep)}));
  if (!now.epoch || now.pendingLogout) {
    if (now.needsErase) reset(standby("cleanup"));
    else if (now.pendingLogout) reset(standby("logout"));
    else reset();
  } else if (now.epoch !== before.epoch) {
    // A different tab paired this browser. Wait for the previous copy to be
    // removed, then recheck the new cookie without asking for another code.
    reset(standby(now.verifying ? "verify" : "sync"));
    if (!now.needsErase) notify();
  } else if (!current.authorized && before.needsErase && !now.needsErase) {
    notify();
  } else if (current.authorized && current.keep !== now.keep) {
    current = {...current, keep: Boolean(now.keep)};
    if (!now.keep && (!current.online || !navigator.onLine)) reset(standby());
    else notify();
  }
});

function database() {
  if (!connection) {
    connection = new Promise((resolve, reject) => {
      const request = indexedDB.open(dbName, 1);
      request.onupgradeneeded = () => {
        request.result.createObjectStore("library");
        request.result.createObjectStore("reports");
      };
      request.onsuccess = () => {
        const db = request.result;
        db.onversionchange = () => { db.close(); connection = null; };
        db.onclose = () => { connection = null; };
        resolve(db);
      };
      request.onerror = () => { connection = null; reject(request.error); };
    });
  }
  return connection;
}

class Superseded extends Error {}

function check(control) {
  if (control.stamp !== prefs().stamp) throw new Superseded();
}

async function transaction(mode, run, control) {
  try {
    const db = await database();
    return await new Promise((resolve, reject) => {
      const tx = db.transaction(["library", "reports"], mode);
      tx.onabort = () => reject(tx.error);
      let result;
      tx.oncomplete = () => resolve(result?.result);
      const lib = tx.objectStore("library");
      function begin(stamp) {
        try {
          if (control) check(control);
          result = run(lib, tx.objectStore("reports"), stamp);
        } catch (error) {
          tx.abort();
          reject(error);
        }
      }
      // Check only after IndexedDB has granted the write lock. A tab that
      // disabled the copy while the reports downloaded leaves a new stamp.
      if (control) {
        const request = lib.get("stamp");
        request.onsuccess = () => begin(request.result);
      } else begin();
    });
  } catch (error) {
    if (error instanceof Superseded) throw error;
    throw new Error("无法访问本地副本，请检查浏览器的存储权限和剩余空间。");
  }
}

const erase = control => transaction("readwrite", (lib, reports) => {
  lib.clear();
  reports.clear();
  lib.put(control.stamp, "stamp");
}, control);
const saved = () => transaction("readonly", lib => lib.get("head"));
const cached = id => transaction("readonly", (_, reports) => reports.get(id));
const documents = revisions => new Set(revisions.flatMap(item => item.reports.map(ref => ref.id)));

class Failure extends Error {
  constructor(status) {
    super(status === 429 ? "尝试次数过多，请一分钟后再试。" :
      status === 403 ? "当前网络未获准访问研究库。" :
      status === 401 ? "设备授权已失效，请重新配对。" :
      status === 409 ? "主机版本已更改，请重新同步。" :
      "无法连接研究主机，请检查内网连接后重试。");
    this.status = status;
  }
}

async function api(path, body, timeout = 14000) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeout);
  try {
    const options = {cache: "no-store", credentials: "same-origin", redirect: "error",
      signal: controller.signal, referrerPolicy: "no-referrer"};
    if (body) Object.assign(options, {method: "POST", headers: {"Content-Type": "application/json"},
      body: JSON.stringify(body)});
    const response = await fetch("/api/" + path, options);
    if (!response.ok) throw new Failure(response.status);
    return await response.json();
  } catch (error) {
    if (error instanceof Failure) throw error;
    throw new Failure(0);
  } finally {
    clearTimeout(timer);
  }
}

// Independent from the report download queue. Do not let a late response
// update or sign out a newly paired session, including one in another tab.
async function transient(path, body) {
  const epoch = prefs().epoch;
  const device = current.device;
  const library = current.library;
  const valid = () => current.authorized && current.online && navigator.onLine &&
    current.device === device && current.library === library && prefs().epoch === epoch;
  if (!valid()) throw new Failure(0);
  if (path.startsWith("watch/") && !["add", "trial"].includes(current.watch_mode)) throw new Failure(403);
  try {
    const result = await api(path, body);
    if (!valid()) throw new Superseded();
    return result;
  } catch (error) {
    if (error.status === 401 && valid()) await discard(false);
    if (error.status === 403 && path.startsWith("watch/") && valid()) {
      current.watch_mode = "read";
      window.dispatchEvent(new Event("research-watch-denied"));
    }
    throw error;
  }
}

async function discard(pendingLogout) {
  // Hide the private view even if the metadata write itself fails.
  reset(standby("clearing"));
  const intent = {epoch: null, keep: false, pendingLogout, needsErase: true};
  try {
    settings(intent);
    retryDiscard = null;
  } catch {
    // A full store can prevent the larger control record replacing the old
    // one. Remove its opt-in before retrying. Never clear unrelated keys.
    retryDiscard = pendingLogout;
    try {
      localStorage.removeItem(prefsKey);
      settings(intent);
      retryDiscard = null;
    } catch { /* Keep retrying the discard before any further reads. */ }
    const result = standby("erase");
    reset(result);
    return result;
  }
  const blocked = await finishLogout();
  const result = blocked || {...empty(), revoked: !pendingLogout};
  if (!prefs().epoch) reset(result);
  return result;
}

async function finishLogout() {
  const control = prefs();
  if (control.needsErase) {
    try {
      if ("indexedDB" in window) await erase(control);
      check(control);
      settings({needsErase: false}, control.stamp);
    } catch (error) {
      if (error instanceof Superseded) return empty();
      return standby("erase");
    }
  }
  if (!control.pendingLogout) return null;
  try {
    await api("logout", {}, 3500);
    check(control);
    settings({pendingLogout: false}, control.stamp);
    return null;
  } catch (error) {
    if (error instanceof Superseded) return empty();
    return standby("logout");
  }
}

async function download(id) {
  if (!/^[a-f0-9]{64}$/.test(id)) throw new Error("报告编号无效。");
  const doc = await api("reports/" + id);
  if (doc.id !== id || typeof doc.html !== "string") throw new Error("报告版本不一致，请重试。");
  return doc;
}

async function save(next, control) {
  check(control);
  const ids = documents(next.revisions);
  const existing = await transaction("readonly", (_, reports) => reports.getAllKeys());
  const waiting = [...ids].filter(id => !existing.includes(id));
  const updates = [];
  const total = waiting.length;
  const tick = () => progress("正在同步报告 " + updates.length + "/" + total);
  if (total) tick();
  // Drain outstanding transfers on failure. A simultaneous revocation takes
  // priority over a network error and no new downloads are started.
  let failed;
  await Promise.all(Array.from({length: Math.min(4, waiting.length)}, async () => {
    try {
      while (!failed && waiting.length) {
        updates.push(await download(waiting.pop()));
        check(control);
        tick();
      }
    } catch (error) {
      if (!failed || error.status === 401) failed = error;
    }
  }));
  if (failed) throw failed;
  let enabling;
  try {
    await transaction("readwrite", (lib, reports, stamp) => {
      if (control.keep && stamp && stamp !== control.stamp) throw new Superseded();
      for (const id of existing) if (!ids.has(id)) reports.delete(id);
      for (const doc of updates) reports.put(doc, doc.id);
      const snapshot = {...next};
      delete snapshot.watch_mode;
      lib.put(snapshot, "head");
      // Publish opt-in before commit. If the preference write fails the
      // entire transaction aborts, so no hidden copy can be left behind.
      if (!control.keep) enabling = settings({keep: true});
      lib.put((enabling || control).stamp, "stamp");
    }, control);
  } catch (error) {
    if (enabling && prefs().stamp === enabling.stamp) settings({keep: false});
    throw error;
  }
  check(enabling || control);
}

async function readPages(base, keep) {
  const revisions = [...base.revisions];
  let last = revisions.at(-1);
  let library = base.library;
  let device = base.device;
  let head;
  for (;;) {
    const query = new URLSearchParams({limit: 128});
    if (library) query.set("library", library);
    if (last) {
      query.set("after", last.seq);
      query.set("last", last.id);
    }
    if (head !== undefined) query.set("until", head);
    const page = await api("sync?" + query, null, last ? 12000 : 8000);
    if ((library && page.library !== library) || (device && page.device !== device) ||
        (head !== undefined && head !== page.head)) throw new Failure(409);
    ({device, library, head} = page);
    for (const item of page.revisions) {
      if (item.seq !== (last?.seq || 0) + 1 || item.seq > head) throw new Failure(409);
      revisions.push(item);
      last = item;
    }
    progress("正在同步研究记录 " + revisions.length + "/" + head);
    if (page.cursor !== (last?.seq || 0) || page.more !== (page.cursor < head) ||
        (page.more && !page.revisions.length)) throw new Failure(409);
    if (!page.more) return {authorized: true, keep, online: true, device, library,
      watch_mode: ["add", "trial"].includes(page.watch_mode) ? page.watch_mode : "read",
      label: page.label, syncedAt: new Date().toISOString(), revisions};
  }
}

async function sync() {
  if (retryDiscard !== null) return discard(retryDiscard);
  const before = prefs();
  const blocked = await finishLogout();
  if (blocked) return blocked;
  if (!before.epoch && (before.pendingLogout || before.needsErase)) return empty();
  const control = prefs();
  const keep = Boolean(control.keep);
  const base = current.authorized ? current : (keep && await saved()) || empty();
  try {
    let next;
    try {
      next = await readPages(base, keep);
    } catch (error) {
      if (error.status !== 409) throw error;
      next = await readPages(empty(), keep);
    }
    check(control);
    if (control.verifying) settings({verifying: false}, control.stamp);
    if (!keep && !navigator.onLine) return standby();
    if (keep && (base.revisions.at(-1)?.id !== next.revisions.at(-1)?.id ||
        base.library !== next.library || base.device !== next.device)) {
      await save(next, control);
    }
    next.online = navigator.onLine;
    return current = next;
  } catch (error) {
    if (control.epoch !== prefs().epoch) return empty();
    if (control.stamp !== prefs().stamp) return sync();
    if (error.status === 401) {
      if (base.authorized || control.epoch) return discard(false);
      return empty();
    }
    if (keep && base.authorized && error instanceof Failure && (error.status === 0 || error.status >= 500)) {
      return current = {...base, online: false, watch_mode: "read"};
    }
    if (control.epoch && (!base.authorized || !keep)) return standby(prefs().verifying ? "verify" : "sync", error.message);
    throw error;
  }
}

async function shell() {
  if (!("serviceWorker" in navigator)) throw new Error("此浏览器不支持离线启动，请改用在线查看。");
  const worker = await navigator.serviceWorker.register("/sw.js", {updateViaCache: "none"});
  if (!worker.active) {
    let timer;
    try {
      await Promise.race([navigator.serviceWorker.ready,
        new Promise((_, reject) => { timer = setTimeout(() => reject(new Error("离线页面准备失败，请联网重试。")), 12000); })]);
    } finally { clearTimeout(timer); }
  }
}

export const client = {
  restore() {
    shell().catch(() => {});
    return serial(sync);
  },

  sync: () => serial(sync),

  quotes: symbols => transient("quotes", {symbols}),
  inspect: items => transient("watch/inspect", {items}),
  preview: items => transient("watch/preview", {items}),
  add: (items, plan) => transient("watch/add", {items, plan}),

  pair(code, keep) {
    return serial(async () => {
      const blocked = await finishLogout();
      if (blocked) return blocked;
      if (keep) {
        await shell();
        await database();
      }
      let verifying = false;
      try {
        await api("pair", {code: code.trim()});
      } catch (error) {
        if (error.status === 401) throw new Error("配对码无效、已使用或已过期。");
        if (error.status !== 0) throw error;
        // Response delivery may have stopped after the HttpOnly cookie was
        // set. Check the session instead of posting the single-use code again.
        verifying = true;
      }
      current = empty();
      progress(verifying ? "正在核实配对状态…" : "已配对，正在同步研究记录…");
      const needsErase = keep || Boolean(prefs().keep);
      settings({epoch: crypto.randomUUID(), keep, pendingLogout: false, needsErase, verifying});
      return sync();
    });
  },

  async offline(keep) {
    if (!current.authorized) return empty();
    // Opt-out invalidates transfers synchronously, including work queued for
    // a Web Lock. Never wait for another tab's download before deleting.
    if (!keep) {
      const control = settings({keep: false, needsErase: true});
      current = {...current, keep: false};
      const blocked = await finishLogout();
      if (blocked) return blocked;
      if (control.stamp !== prefs().stamp) return empty();
      if (!navigator.onLine || !current.online) return standby();
      return current;
    }
    const control = prefs();
    return serial(async () => {
      try {
        await shell();
        check(control);
        if (!current.authorized) return standby();
        await save({...current, keep: true}, control);
      } catch (error) {
        if (control.epoch !== prefs().epoch) return empty();
        if (error instanceof Superseded) return sync();
        if (error.status !== 401) throw error;
        return discard(false);
      }
      return current = {...current, keep: true};
    });
  },

  report(id) {
    return serial(async () => {
      const epoch = prefs().epoch;
      if (!current.authorized || !documents(current.revisions).has(id)) throw new Failure(401);
      try {
        const content = prefs().keep && await cached(id) || await download(id);
        if (epoch !== prefs().epoch) throw new Failure(401);
        return content;
      } catch (error) {
        if (error.status === 401 && prefs().epoch === epoch) await discard(false);
        else if (!prefs().keep && error instanceof Failure && (error.status === 0 || error.status >= 500)) reset(standby());
        throw error;
      }
    });
  },

  clear() {
    return discard(true);
  },
};

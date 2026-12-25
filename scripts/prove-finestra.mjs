// Prove con una pagina finta: posto della tastiera, lavori aperti sul server, pannello File.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

// ---- il minimo di una pagina ----

class El extends EventTarget {
  kids = []; attrs = {}; dataset = {}; style = { setProperty() {} }; value = ""; parentElement = null; classList = { add() {}, remove() {}, toggle() {} };
  className = ""; title = ""; type = ""; tabIndex = -1; hidden = false; disabled = false; open = false; onclick = null; onchange = null;
  constructor(tag) { super(); this.tag = tag; }
  get children() { return this.kids.filter((k) => k instanceof El); }
  get childElementCount() { return this.children.length; }
  get isConnected() { return this === body || !!this.parentElement?.isConnected; }
  get textContent() { return this.kids.map((k) => (k instanceof El ? k.textContent : k)).join(""); }
  set textContent(t) { this.replaceChildren(t); }
  setAttribute(k, v) { if (k.startsWith("data-")) this.dataset[k.slice(5)] = v; else this.attrs[k] = v; }
  removeAttribute(k) { delete this.attrs[k]; }
  hasAttribute(k) { return k in this.attrs; }
  append(...all) { for (const k of all) { if (k instanceof El) { k.remove(); k.parentElement = this; } this.kids.push(k); } }
  after(k) { k.remove(); k.parentElement = this.parentElement; this.parentElement.kids.splice(this.parentElement.kids.indexOf(this) + 1, 0, k); }
  replaceWith(k) { const { parentElement: p } = this; p.insertBefore(k, this); this.remove(); }
  get nextElementSibling() { const all = this.parentElement?.children ?? []; return all[all.indexOf(this) + 1] ?? null; }
  getContext() { return null; }
  appendChild(k) { this.append(k); return k; }
  insertBefore(k, next) { k.remove(); k.parentElement = this; this.kids.splice(next ? this.kids.indexOf(next) : this.kids.length, 0, k); return k; }
  get lastChild() { return this.kids.at(-1) ?? null; }
  replaceChildren(...all) { for (const k of this.children) k.remove(); this.kids = []; this.append(...all); }
  remove() {
    if (this.contains(document.activeElement)) document.activeElement = body;
    if (this.parentElement) this.parentElement.kids = this.parentElement.kids.filter((k) => k !== this);
    this.parentElement = null;
  }
  contains(x) { for (; x; x = x.parentElement) if (x === this) return true; return false; }
  /** Bastano nomi e attributi semplici: il resto non corrisponde a nulla. */
  matches(list) {
    return list.split(",").some((s) => {
      const [, tag, name] = /^(\w*)\.(\w+)$/.exec(s) ?? [];
      if (name) return (!tag || tag === this.tag) && this.className.split(" ").includes(name);
      const m = /^(\w*)(?:\[([\w-]+)(?:="(.*)")?\])?(?::not\(:disabled\))?$/.exec(s.trim());
      if (!m || !(m[1] || m[2])) return false;
      const v = m[2]?.startsWith("data-") ? this.dataset[m[2].slice(5)] : m[2] === "tabindex" ? (/^(button|input|select|textarea|summary)$/.test(this.tag) && this.tabIndex < 0 ? undefined : this.tabIndex) : this.attrs[m[2]];
      return (!m[1] || m[1] === this.tag) && (!m[2] || (v !== undefined && (m[3] === undefined || String(v) === m[3])));
    });
  }
  closest(s) { for (let x = this; x; x = x.parentElement) if (x.matches(s)) return x; return null; }
  querySelectorAll(s) { return this.children.flatMap((k) => [...(k.matches(s) ? [k] : []), ...k.querySelectorAll(s)]); }
  querySelector(s) { return this.querySelectorAll(s)[0] ?? null; }
  getClientRects() { return this.isConnected && !this.hidden ? [{}] : []; }
  focus() { if (this.isConnected) document.activeElement = this; }
  showModal() {}
  close() { this.onclose({ target: this }); }
}
const body = new El("body");
Object.assign(globalThis, {
  document: { body, activeElement: body, createElement: (t) => new El(t), createElementNS: (_, t) => new El(t), querySelector: (s) => body.querySelector(s), querySelectorAll: (s) => body.querySelectorAll(s) },
  CSS: { escape: (s) => s }, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {},
  HTMLInputElement: El, innerWidth: 1000, innerHeight: 1000,
});
globalThis.window ??= globalThis;
// Da Node 21 esiste già, con la lingua del computer: le prove leggono i testi in italiano.
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "node", platform: "", language: "it" }, configurable: true });

const load = (name, deps = {}) => {
  const out = {};
  const code = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", code)(out, (k) => deps[k] ?? {});
  return out;
};
const tr = (s, ...v) => (typeof s === "string" ? s : s.reduce((a, p, i) => a + v[i - 1] + p));
const i18n = { tr, engine: String, locale: "it" };
const access = load("access");
const errors = JSON.parse(readFileSync(new URL("../docs/guide/errori.json", import.meta.url), "utf8"));
const trouble = load("trouble", { "../docs/guide/errori.json": { default: errors, __esModule: true }, "./i18n": i18n });
const ui = load("ui", { "./trouble": trouble, "./access": access, "./diary": { trace() {} }, "./i18n": i18n });
const { h } = ui;
const soon = () => new Promise((ok) => setTimeout(ok, 5));
const button = (root, text) => root.querySelectorAll("button").find((b) => b.textContent === text || b.title === text);

test("un errore conosciuto offre la sua pagina, gli altri no", async () => {
  const before = globalThis.dispatchEvent;
  const asked = [];
  globalThis.dispatchEvent = (e) => asked.push([e.type, e.detail]);
  try {
    ui.helpButton("web:22: Connection refused (os error 61)").onclick();
    assert.deepEqual(asked, [["help", "error-refused"]]);
    assert.equal(ui.helpButton("File troppo grande"), null);
    // Anche in una domanda, sopra i pulsanti.
    const answer = ui.dialog({ title: "Errore", message: "/var/www: Permission denied" });
    button(body, "Come risolvere").onclick();
    assert.deepEqual(asked[1], ["help", "error-permission"]);
    button(body, "Annulla").onclick();
    await answer;
  } finally {
    globalThis.dispatchEvent = before;
  }
});

// ---- posto della tastiera ----

test("chiusa una domanda la tastiera torna sulla scheda, anche ridisegnata", async (t) => {
  const row = h("div");
  body.append(row);
  t.after(() => row.remove());
  const draw = (...keys) => access.redraw(row, () => row.replaceChildren(...keys.map((k) => h("div", { tabIndex: 0, "data-key": k }))));
  draw("1", "2");
  for (const redrawn of [false, true]) {
    row.children[1].focus();
    const answer = ui.confirm("Chiudere?", "", "Chiudi");
    if (redrawn) draw("1", "2");
    button(body, "Annulla").onclick();
    assert.equal(await answer, false);
    assert.equal(document.activeElement, row.children[1], `ridisegnata: ${redrawn}`);
  }
  // Se la scheda non c'è più non si sposta su un'altra.
  const answer = ui.confirm("Chiudere?", "", "Chiudi");
  draw("1");
  button(body, "Annulla").onclick();
  await answer;
  assert.equal(document.activeElement, body);
  // Lo stesso vale per i menu.
  draw("1");
  row.children[0].focus();
  ui.menu({ preventDefault() {}, clientX: 1, clientY: 1 }, [["Voce", () => {}]]);
  draw("1");
  button(body, "Voce").onclick();
  assert.equal(document.activeElement, row.children[0]);
});

// ---- lavori aperti sul server ----

function leftovers() {
  const calls = [];
  const state = { jobs: [], fails: false };
  const tab = {
    session: { id: "s" }, connId: "c1", connected: false, automatic: false, changed() {},
    async connect(force = false) {
      calls.push([force, tab.automatic]);
      if (state.fails) throw "Rete assente";
      if (tab.connected && !force) return;
      tab.connected = true;
      tab.connId = `c${calls.length}`;
      state.dead = "";
    },
  };
  let view;
  const { openLeftovers } = load("leftovers", {
    "./api": { explain: String, label: () => "web" }, "./i18n": i18n, "./ui": ui, "./sessions": { ago: () => "ora" },
    "./keep": { listKept: async (id) => { if (id === state.dead) throw "La connessione non è attiva"; return state.jobs; } },
    "./terminal": { tabs: [], openExtra: (_s, _n, make) => { view = make(tab); } },
  });
  openLeftovers(tab.session);
  // Come fa Tab.start.
  view.start?.();
  view.focus?.();
  return { tab, state, calls, view, drop: () => { state.dead = tab.connId; tab.automatic = true; view.lost(); }, cards: () => view.el.querySelectorAll("div").filter((d) => d.className === "card").length };
}
const job = (name) => ({ name, command: "apt", since: 1, attached: false });

test("lavori aperti sul server: dopo una caduta ci si ricollega", async () => {
  const p = leftovers();
  await soon();
  assert.deepEqual([p.calls.length, p.view.live], [1, true]);
  p.drop();
  p.state.jobs = [job("a")];
  p.state.fails = true;
  button(p.view.el, "Aggiorna").onclick();
  await soon();
  assert.equal(p.view.live, false);
  // Un tentativo fallito non basta: anche il prossimo rifà la connessione.
  p.state.fails = false;
  button(p.view.el, "Aggiorna").onclick();
  await soon();
  assert.deepEqual([p.view.live, p.cards()], [true, 1]);
  // La persona è qui: può rispondere alle domande.
  assert.deepEqual(p.calls.slice(1), [[true, false], [true, false]]);
  button(p.view.el, "Aggiorna").onclick();
  await soon();
  assert.equal(p.calls.at(-1)[0], false, "la connessione tornata non si rifà");
});

test("lavori aperti sul server: tornando alla pagina l'elenco si rilegge", async () => {
  const p = leftovers();
  p.state.jobs = [job("a")];
  await soon();
  p.state.jobs = [job("a"), job("b")];
  p.view.focus?.();
  await soon();
  assert.equal(p.cards(), 2);
});

// ---- pannello File ----

test("dal pannello File si vede il terminale su cui si agisce", async (t) => {
  const log = [];
  const el = h("div", { hidden: true });
  body.append(el);
  t.after(() => el.remove());
  const pane = { id: "p", live: true, folder: null, go: (p) => log.push(`go ${p}`), term: { focus: () => log.push("focus") } };
  const tab = { el, session: {}, connected: true, connId: "c", path: "", current: pane, split: (_p, _d, cmd) => log.push(`split ${cmd}`) };
  pane.tab = tab;
  const file = { host: tab };
  const terminal = { active: file, tabs: [tab, file], applySettings() {}, openTab() {}, activate: (x) => { log.push("davanti"); terminal.active = x; el.hidden = false; } };
  let items;
  // Qui gli elenchi sono corti: si disegnano per intero. Quelli lunghi sono in prove-velocita.mjs.
  class Rows {
    constructor(list) { this.list = list; }
    fill(n, make) { this.list.replaceChildren(...Array.from({ length: n }, (_, i) => make(i))); }
    paint() {}
  }
  const files = load("files", {
    "./rows": { Rows },
    "@tauri-apps/api/core": { invoke: async () => ({ path: "/srv", entries: [{ path: "/srv/a", name: "a", perms: "", size: 1 }] }) },
    "./access": access, "./admin": { isAdmin: () => false, banner: () => h("div"), adminHooks: [] }, "./api": { isSsh: () => true, bytes: String, write: async (_, s) => log.push(`write ${s}`) }, "./drag": {}, "./folder": load("folder"), "./i18n": i18n,
    "./settings": { settings: {} }, "./terminal": terminal, "./ui": { ...ui, menu: (_, list) => { items = Object.fromEntries(list.filter(Boolean)); } },
  });
  const root = files.filesView();
  await soon();
  const act = (name) => {
    terminal.active = file;
    el.hidden = true;
    log.length = 0;
    items[name]();
    return [...log];
  };
  button(root, "Terminale in questa cartella").onclick({});
  assert.deepEqual(act("Apri un terminale qui"), ["davanti", "split cd '/srv'"]);
  assert.deepEqual(act("Vai qui nel terminale"), ["davanti", "go /srv"]);
  // Se è già davanti non si riattiva: spegnerebbe l'invio multiplo.
  log.length = 0;
  items["Vai qui nel terminale"]();
  assert.deepEqual(log, ["go /srv"]);
  root.querySelectorAll("div").find((d) => d.className === "row").oncontextmenu({});
  assert.deepEqual(act("Inserisci nel terminale"), ["davanti", "write '/srv/a'", "focus"]);
});

// ---- gestore file ----

test("come amministratore il gestore file cambia comandi e non copia", async () => {
  const [calls, said, asked] = [[], [], []];
  let denied = false;
  const invoke = async (cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === "place_info") return { byShell: true, commands: true };
    if (cmd === "admin_list" && denied) throw "Permission denied";
    if (cmd.endsWith("_list")) return { path: args.path || "/srv", entries: [{ path: "/srv/a", name: "a", size: 1 }] };
  };
  class Rows {
    constructor(list) { this.list = list; }
    fill(n, make) { this.list.replaceChildren(...Array.from({ length: n }, (_, i) => make(i))); }
    paint() {}
  }
  const change = async (connId, what, args) => calls.push([`change ${what}`, { connId, ...args }]);
  const opened = [];
  const core = { invoke };
  const loud = { ...ui, fail: (e) => said.push(e), confirm: async (title) => (asked.push(title), true) };
  const api = { address: (s) => s.name, bytes: String, explain: String, isMac: false, isSsh: () => true, hasFiles: () => true, PLACES: [], label: (s) => s.name, lookup: {} };
  const defaults = load("defaults", { "./api": api, "./settings": { settings: { folders: { Clienti: { env: "prod" } } } } });
  const admin = load("admin", { "@tauri-apps/api/core": core, "./api": api, "./defaults": defaults, "./i18n": i18n, "./ui": loud });
  globalThis.localStorage = {};
  const session = { id: "1", name: "web", env: "", folder: "Clienti/Acme" };
  const tab = { session, connId: "c", connected: false, connect: async () => { tab.connected = true; }, changed() {} };
  let view;
  const commander = load("commander", {
    "./access": access, "@tauri-apps/api/core": core, "./admin": admin, "./api": api, "./defaults": defaults, "./drag": {}, "./i18n": i18n, "./palette": {}, "./rows": { Rows },
    "./files": { moving: () => false, change, edit: async (...a) => opened.push(a), transfer: async () => said.push("copia") }, "./sessions": { allSessions: () => [session] }, "./settings": { settings: {} },
    "./sides": load("sides", { "./api": api, "./i18n": i18n }), "./sync": {}, "./terminal": { closeHooks: [], guests: [], tabs: [tab], openers: {}, openExtra: (_, __, make) => { view = make(tab); }, PERSONAL: /x/ }, "./ui": loud,
  });
  commander.openFiles(session);
  body.append(view.el);
  view.start();
  await soon();
  const right = view.el.querySelectorAll("section")[1];
  const row = () => right.querySelectorAll("div").find((d) => d.className === "row" && d.title);
  const upload = view.el.querySelectorAll("button").filter((b) => b.className === "primary")[1];
  row().onclick({});
  assert.equal(upload.disabled, false);

  const shield = button(right, "Modalità amministratore");
  // Se la password non arriva si resta con il proprio utente.
  denied = true;
  shield.onclick({});
  await soon();
  assert.deepEqual([admin.isAdmin("c"), said.splice(0)], [false, ["Permission denied"]]);
  denied = false;
  shield.onclick({});
  await soon();
  assert.ok(admin.isAdmin("c") && asked.length === 2 && calls.at(-1)[0] === "admin_list", "la produzione detta dalla cartella chiede conferma");
  row().onclick({});
  assert.ok(upload.disabled && upload.title.startsWith("I trasferimenti usano il tuo utente"));
  row().ondblclick();
  assert.equal(opened[0][4], true);
  const list = right.querySelectorAll("div").find((d) => d.className === "list");
  const press = (key) => list.onkeydown({ key, preventDefault() {} });
  press("F5");
  await soon();
  assert.ok(said.splice(0).join().startsWith("I trasferimenti usano il tuo utente"));
  press("Delete");
  await soon();
  assert.deepEqual([calls.at(-2), asked.length], [["change delete", { connId: "c", path: "/srv/a" }], 4]);

  // Spegnerla da un'altra vista sulla stessa connessione si vede anche qui.
  admin.leave("c");
  assert.equal(shield.attrs["aria-pressed"], "false");
  view.dispose();
  assert.equal(admin.adminHooks.length, 0);
  view.el.remove();
});

test("in un luogo di soli file ciò che non si può fare è spento, con il motivo", async () => {
  const calls = [], said = [], shown = [];
  const invoke = async (cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === "place_info") return { byShell: false, commands: false, only: { kind: "s3", top: "/foto", modes: false, dates: false, folders: false, open: true } };
    if (cmd.endsWith("_list")) return { path: "/foto", entries: [{ path: "/foto/2027", name: "2027", size: 0, isDir: true }, { path: "/foto/a", name: "a", size: 1 }] };
  };
  class Rows {
    constructor(list) { this.list = list; }
    fill(n, make) { this.list.replaceChildren(...Array.from({ length: n }, (_, i) => make(i))); }
    paint() {}
  }
  const core = { invoke }, viewFor = {};
  const loud = { ...ui, fail: (e) => said.push(e), toast: (e) => said.push(e), menu: (_, items) => shown.push(items.filter(Boolean)) };
  const api = { address: (s) => s.name, bytes: String, explain: String, isMac: false, isSsh: () => false, hasFiles: () => true, PLACES: ["s3"], label: (s) => s.name, lookup: {} };
  const defaults = load("defaults", { "./api": api, "./settings": { settings: { folders: {} } } });
  globalThis.localStorage = {};
  const session = { id: "1", name: "foto", env: "", folder: "" };
  const tab = { session, connId: "c", connected: false, connect: async () => { tab.connected = true; }, changed() {} };
  load("commander", {
    "./access": access, "@tauri-apps/api/core": core, "./admin": load("admin", { "@tauri-apps/api/core": core, "./api": api, "./defaults": defaults, "./i18n": i18n, "./ui": loud }), "./api": api, "./defaults": defaults, "./drag": {}, "./i18n": i18n, "./palette": {}, "./rows": { Rows },
    "./files": { moving: () => false }, "./sessions": { allSessions: () => [session] }, "./settings": { settings: {} }, "./sides": load("sides", { "./api": api, "./i18n": i18n }), "./sync": {},
    "./terminal": { closeHooks: [], guests: [], tabs: [tab], openers: {}, viewFor, PERSONAL: /x/ }, "./ui": loud,
  });
  const view = viewFor.s3(tab);
  body.append(view.el);
  view.start();
  await soon();
  const right = view.el.querySelectorAll("section")[1];
  const mute = right.querySelectorAll("button").filter((x) => x.title?.startsWith("Questo server non esegue comandi"));
  assert.deepEqual(mute.map((b) => b.disabled), [true, true], "ricerca e modalità amministratore");
  assert.ok(view.el.textContent.includes("Senza protezione") && view.el.textContent.includes("data e permessi"));
  const rows = right.querySelectorAll("div").filter((d) => d.className === "row" && d.title);
  rows[0].oncontextmenu({ preventDefault() {} });
  assert.ok(shown.at(-1).find(([t]) => t === "Rinomina…")[3].startsWith("Su S3 una cartella"));
  rows[1].oncontextmenu({ preventDefault() {} });
  assert.equal(shown.at(-1).find(([t]) => t === "Rinomina…")[3], undefined);
  assert.ok(shown.at(-1).find(([t]) => t === "Apri come amministratore")[3]);
  // Anche dalla tastiera si dice perché, senza chiedere un nome.
  rows[0].onclick({});
  right.querySelectorAll("div").find((d) => d.className === "list").onkeydown({ key: "F2", preventDefault() {} });
  await soon();
  assert.ok(said.at(-1).startsWith("Su S3 una cartella"));
  // Oltre la cartella più alta non si sale.
  const before = calls.length;
  right.querySelectorAll("button").find((x) => x.title === "Cartella superiore").onclick({});
  await soon();
  assert.equal(calls.length, before);
  view.dispose();
  view.el.remove();
  // Nel menu la voce spenta si raggiunge e si legge, ma non fa nulla.
  let ran = 0;
  ui.menu({ preventDefault() {}, clientX: 1, clientY: 1 }, [["Voce", () => ran++, undefined, "Il motivo"]]);
  const off = body.querySelectorAll("button").find((b) => b.textContent.startsWith("Voce"));
  off.onclick();
  assert.ok(off.attrs["aria-disabled"] === "true" && off.textContent.includes("Il motivo") && !ran);
  body.querySelectorAll("div").find((d) => d.className === "menu").remove();
});

// ---- Flotta e log ----

/** Le due viste vere con un motore finto. `answer[comando]` risponde al posto suo. */
function many(name, answer = {}, more = {}, args = []) {
  const calls = [];
  class Channel { onmessage() {} }
  const invoke = async (cmd, args) => { calls.push([cmd, args]); return answer[cmd]?.(args); };
  const list = [{ id: "1", name: "uno" }, { id: "2", name: "due" }];
  const api = { explain: String, uid: () => `id${++many.ids}`, label: (s) => s.name, address: () => "anna@10.0.0.1:22", bytes: String, ENVS: {} };
  const defaults = { envOf: () => "" };
  let view;
  const tab = { changed() {} };
  const mod = load(name, {
    "@tauri-apps/api/core": { Channel, invoke }, "@tauri-apps/plugin-dialog": {}, "./access": access, "./api": api, "./defaults": defaults, "./i18n": { ...i18n, locale: "it" },
    "./answers": load("answers", { "./api": api, "./defaults": defaults, "./i18n": i18n }), "./stream": load("stream"), "./editor": { segs: () => Object.assign(new EventTarget(), { el: h("div"), value: "command" }) },
    "./hosts": { hostList: () => ({ el: h("div"), chosen: () => list, only() {}, dispose() {} }) }, "./logs": {}, "./story": {},
    "./terminal": { otherConns: new Set(), PERSONAL: /negat/, openView: (_, make) => { view = make(tab); } }, "./ui": { ...ui, confirm: async () => true, fail: (e) => calls.push(["fail", e]) }, ...more,
  });
  (mod.openFleet ?? mod.openLogs ?? mod.openCheckup ?? mod.openReplay)(...args);
  body.append(view.el);
  view.focus();
  return { calls, view, list, click: async (text) => { button(body, text).onclick({}); await soon(); }, sent: (cmd) => calls.filter((c) => c[0] === cmd).map((c) => c[1]) };
}
many.ids = 0;
const page = (t) => {
  Object.assign(globalThis, { requestAnimationFrame: (f) => setTimeout(f, 0), ResizeObserver: class { observe() {} disconnect() {} }, dispatchEvent() {} });
  t.after(() => { body.replaceChildren(); document.activeElement = body; });
};
const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));

function fleet() {
  let end;
  const p = many("fleet", {
    fleet_run: () => new Promise((ok) => { end = ok; }), fleet_saved: () => ({ a: { at: 1, title: "vecchio", servers: 1, bad: 0 } }),
    fleet_load: () => ({ at: 1, kind: "command", title: "vecchio", groups: [{ key: "v", state: "done", code: 0, note: "", head: "RISPOSTA VECCHIA", tail: "", skipped: 0, servers: [{ name: "x", address: "x", env: "" }] }] }),
  });
  p.view.el.querySelectorAll("textarea")[0].value = "uptime";
  const go = p.view.el.querySelectorAll("button").find((b) => b.className === "primary");
  const say = (state, text) => p.sent("fleet_run").at(-1).onEvent.onmessage(["1", "2"].map((id) => ({ sessionId: id, state, code: state === "done" ? 0 : null, text: text && `${text} ${id}`, tail: "", skipped: 0, mark: id, note: "" })));
  return { ...p, go, say, end: async () => { end(); await soon(); }, start: async () => { go.focus(); go.onclick(); await soon(); }, shown: () => p.view.el.querySelectorAll("pre").map((x) => x.textContent) };
}

test("Flotta: due server con lo stesso indirizzo si vedono entrambi", async (t) => {
  page(t);
  const p = fleet();
  await p.start();
  p.say("running", "risposta");
  await soon();
  assert.deepEqual(p.shown().sort(), ["risposta 1", "risposta 2"]);
});

test("Flotta: un risultato salvato non butta via quelli di adesso", async (t) => {
  page(t);
  const p = fleet();
  await p.start();
  assert.equal(button(body, "Risultati salvati").disabled, true);
  p.say("done", "nuova");
  await p.end();
  await p.click("Risultati salvati");
  await p.click("Apri");
  assert.deepEqual([p.shown(), button(body, "Salva").disabled], [["RISPOSTA VECCHIA"], true]);
  await p.click("Torna ai risultati di adesso");
  assert.deepEqual([p.shown().sort(), button(body, "Salva").disabled], [["nuova 1", "nuova 2"], false]);
  await p.click("Salva");
  assert.equal(p.sent("fleet_save")[0].run.groups.length, 2);
  assert.ok(button(body, "Salva").disabled && !JSON.stringify(p.sent("fleet_save")).includes("vecchio"));
});

test("Flotta: la tastiera arriva subito a Interrompi, e poi torna a Esegui", async (t) => {
  page(t);
  const p = fleet();
  await p.start();
  assert.equal(document.activeElement.textContent, "Interrompi");
  await p.end();
  assert.equal(document.activeElement, p.go);
});

test("Flotta: chiudere la scheda aspetta il motore", async (t) => {
  page(t);
  const p = fleet();
  await p.start();
  assert.ok(p.view.dispose() instanceof Promise);
  assert.equal(p.sent("pool_close").length, 1);
});

/** Un file di log per ogni nome in `files`, sul primo server. */
async function logs(answer, files = ["/a"]) {
  const follows = [];
  const p = many("logs", {
    log_clock: () => ({ offset: 0, slack: 0, zone: 0 }), log_sources: () => ({ services: null, containers: null, files }),
    log_follow: (a) => new Promise((ok, no) => follows.push({ ...a, ok, no })), ...answer,
  });
  p.list.length = 1;
  // Un menu vero parte dalla prima voce.
  p.view.el.querySelectorAll("select")[0].value = "7";
  p.view.el.querySelectorAll("select")[0].onchange();
  await p.click("Scegli i log…");
  const boxes = () => body.querySelectorAll("input").filter((i) => i.dataset.pick);
  for (const b of boxes()) { b.checked = true; b.onchange(); }
  button(body, `Segui ${files.length} log`).onclick();
  await soon();
  let n = 0;
  const line = (text, i = -1) => follows.at(i).onBatch.onmessage({ lines: [{ at: null, level: null, text, aside: false }], lost: 0 });
  const list = p.view.el.querySelectorAll("div").find((d) => d.className === "log-list");
  Object.assign(list, { scrollTop: 0, scrollHeight: 0, clientHeight: 400 });
  return { ...p, follows, line, more: () => line(`riga ${n++}`), rows: () => list.querySelectorAll("div").filter((d) => d.className.startsWith("log-row")), text: () => list.textContent, list };
}

test("Log: riprendendo un file non si perde la storia e non si ripete", async (t) => {
  page(t);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const turn = async (ms) => { for (let i = 0; i < 5; i++) await Promise.resolve(); t.mock.timers.tick(ms); for (let i = 0; i < 9; i++) await Promise.resolve(); };
  let down = true;
  const opening = logs({ log_clock: () => { if (down) throw "Rete assente"; return { offset: 0, slack: 0, zone: 0 }; } });
  for (let i = 0; i < 4; i++) await turn(5);
  const p = await opening;
  assert.equal(p.follows.length, 0);
  down = false;
  await turn(2000);
  // Il primo tentativo era caduto: la storia non si è mai vista.
  assert.equal(p.follows[0].lines, 200);
  p.line("uno");
  p.follows[0].ok({ why: "lost", text: "Connessione interrotta" });
  await turn(0);
  button(body, "Riprova").onclick();
  await turn(0);
  assert.deepEqual(p.follows.map((f) => f.lines), [200, 0]);
  p.view.dispose();
});

test("Log: le righe già disegnate restano le stesse", async (t) => {
  page(t);
  const p = await logs();
  p.more();
  await wait(200);
  const first = p.rows()[0];
  p.list.onkeydown({ key: "Home", preventDefault() {} });
  const id = p.list.attrs["aria-activedescendant"];
  p.more();
  await wait(200);
  assert.equal(p.rows().length, 2);
  assert.ok(p.rows()[0] === first && first.id === id && p.list.attrs["aria-activedescendant"] === id && first.attrs["aria-setsize"] === "2");
  // In pausa cambia soltanto il pulsante.
  await p.click("Pausa");
  p.more();
  await wait(200);
  assert.ok(button(body, "Riprendi (1 nuove)") && p.rows().length === 2);
  // Un filtro rifà l'immagine ferma: le nuove ora ci sono.
  const level = p.view.el.querySelectorAll("select")[0];
  level.onchange();
  assert.ok(button(body, "Riprendi") && p.rows().length === 3);
  p.view.dispose();
});

test("Log: sotto un clic a metà le righe non scorrono", async (t) => {
  page(t);
  const p = await logs();
  p.more();
  await wait(200);
  const box = p.rows()[0].parentElement;
  box.onpointerdown();
  p.more();
  await wait(250);
  assert.equal(p.rows().length, 1);
  box.onpointerup();
  await wait(250);
  assert.equal(p.rows().length, 2);
  p.view.dispose();
});

test("Log: la tastiera resta sulla fonte", async (t) => {
  page(t);
  const p = await logs({}, ["/a", "/b"]);
  const at = () => document.activeElement.dataset.key;
  const press = (text) => { const b = button(body, text) ?? body.querySelectorAll("button").find((x) => x.dataset.key === text); b.focus(); b.onclick(); };
  press("0:eye");
  assert.deepEqual([at(), document.activeElement.attrs["aria-pressed"]], ["0:eye", "false"]);
  // Cade un'altra fonte mentre si è qui.
  p.follows[1].ok({ why: "failed", text: "Il file non c'è" });
  await soon();
  assert.equal(at(), "0:eye");
  press("Riprova");
  assert.equal(at(), "1:eye");
  press("1:close");
  assert.equal(at(), "0:eye");
  press("0:close");
  assert.notEqual(document.activeElement, body);
  p.view.dispose();
});

// ---- controllo dei server e guide ripetute ----

test("Controllo: la tastiera resta dov'è mentre arrivano gli altri server", async (t) => {
  page(t);
  const ends = {};
  const p = many("checkup", {
    checkup_commands: () => [], picture_list: () => ({}), checkup_look: (a) => new Promise((ok) => { ends[a.session.id] = () => ok([]); }),
  }, {
    "./admin": { badge: () => h("b") }, "./risks": { risks: () => [] }, "./portrait": { changes: () => {}, PARTS: [], portrait: () => ({ parts: {} }) },
    "./rules": { examine: () => ({ findings: [], gaps: [], fine: ["tutto"] }) },
  });
  const go = p.view.el.querySelectorAll("button").find((b) => b.className === "primary");
  go.focus();
  go.onclick();
  await soon();
  assert.equal(document.activeElement.textContent, "Interrompi");
  ends[1]();
  await soon();
  const first = () => p.view.el.querySelectorAll("details").find((d) => d.dataset.key === "1");
  first().open = true;
  first().querySelector("summary").focus();
  ends[2]();
  await soon();
  assert.ok(document.activeElement === first().querySelector("summary") && first().open);
  assert.ok(p.view.dispose() instanceof Promise);
});

test("Guida ripetuta: mentre il comando risponde i pulsanti restano gli stessi", async (t) => {
  page(t);
  const deps = { "./folder": load("folder"), "./i18n": i18n, "./interactive": { trouble: () => null }, "./risks": { risks: () => [] } };
  const text = load("replay-text", deps);
  let end;
  const p = many("replay", { replay_step: () => new Promise((ok) => { end = ok; }) }, {
    "./guides": {}, "./replay-text": text, "./tape": { mask: (acts) => ({ acts }), typedSecrets: new Set() },
    "./replay-run": load("replay-run", { "./answers": {}, "./api": { label: (s) => s.name }, "./i18n": i18n, "./replay-text": text }),
  }, [{ title: "Prova", goal: "", steps: [{ title: "Uno", text: "", cmd: "uptime", out: [], code: 0, check: false }] }, { acts: [] }]);
  p.list.length = 1;
  El.prototype.scrollIntoView = () => {};
  t.after(() => { delete El.prototype.scrollIntoView; });
  p.view.focus();
  button(body, "Comincia dal primo server").onclick();
  await wait(20);
  assert.equal(document.activeElement.textContent, "Esegui");
  document.activeElement.onclick();
  await wait(20);
  const say = async (state, out) => {
    p.sent("replay_step")[0].onEvent.onmessage([{ sessionId: "1", state, code: state === "done" ? 0 : null, text: out, tail: "", skipped: 0, mark: "", note: "" }]);
    await wait(20);
  };
  await say("running", "prima ");
  const stop = button(body, "Interrompi il passo");
  stop.focus();
  await say("running", "seconda");
  assert.ok(button(body, "Interrompi il passo") === stop && document.activeElement === stop);
  assert.ok(p.view.el.querySelectorAll("pre").some((x) => x.textContent === "prima seconda"));
  await say("asking", "");
  assert.ok(document.activeElement === stop && body.textContent.includes("Sembra aspettare una risposta"));
  button(body, "Interrompi tutto").focus();
  await say("done", "");
  end();
  await wait(30);
  assert.equal(document.activeElement.textContent, "Torna ai passi");
  document.activeElement.onclick();
  assert.equal(document.activeElement.textContent, "Comincia dal primo server");
  assert.ok(p.view.dispose() instanceof Promise);
});

test("Spiega: la tastiera resta nella finestra, anche riprovando", async (t) => {
  page(t);
  let fails = true;
  const { openExplain } = load("explain", {
    "@tauri-apps/api/core": { invoke: async () => {} }, "./ai": { ai: { phase: "ready" }, ask: async () => ({}), useModel: async (f) => { if (fails) throw "Interrotto"; return f(); } }, "./api": { bytes: String },
    "./causes": { clean: (x) => x, prompt: () => [], accept: () => ({ what: "Spiegato", causes: [], hints: [], dropped: 0 }) }, "./i18n": i18n, "./tape": { outcome: String }, "./ui": ui,
  });
  openExplain({ term: { hasSelection: () => true, getSelection: () => "errore" } });
  await soon();
  button(body, "Riprova").focus();
  button(body, "Riprova").onclick();
  await soon();
  assert.equal(document.activeElement.textContent, "Riprova");
  fails = false;
  document.activeElement.onclick();
  assert.equal(document.activeElement.className, "answer");
  await soon();
  assert.ok(document.activeElement.className === "answer" && body.textContent.includes("Spiegato"));
});

test("Modifica sicura: la tastiera segue i passi", async (t) => {
  page(t);
  let end;
  const invoke = async (cmd) => ({ safe_files: () => ["/etc/sudoers"], admin_read_text: () => ({ text: "prima", mark: "m", encoding: "utf-8" }), safe_run: () => new Promise((ok) => { end = ok; }) })[cmd]?.();
  const { openSafe } = load("safe", {
    "@tauri-apps/api/core": { Channel: class {}, invoke }, "./admin": { sure: async () => true }, "./api": { explain: String, label: (s) => s.name, uid: () => "1" }, "./i18n": i18n, "./risks": { risks: () => [] },
    "./story": { diff: () => [], diffRows: () => [] }, "./terminal": { otherConns: new Set() }, "./ui": ui,
  });
  await openSafe({ name: "web", port: 22 }, "c");
  body.querySelectorAll("select")[0].value = "sudo";
  const text = body.querySelectorAll("textarea")[0];
  text.value = "dopo";
  body.querySelectorAll("input")[0].value = "22";
  const press = async (name) => { const b = button(body, name); b.focus(); b.onclick(); await soon(); };
  await press("Rivedi");
  assert.equal(document.activeElement.textContent, "Applica con il ritorno");
  await press("Indietro");
  assert.equal(document.activeElement, text);
  await press("Rivedi");
  await press("Applica con il ritorno");
  assert.equal(document.activeElement.className, "safe-steps");
  end({ state: "back", why: "", out: "" });
  await soon();
  assert.equal(document.activeElement.textContent, "Chiudi");
});

test("Controllo: arriva un server e degli altri resta tutto com'era", async (t) => {
  page(t);
  const ends = {};
  let past = [20, 10];
  const p = many("checkup", {
    checkup_commands: () => [], picture_list: () => ({ 1: past }), picture_load: ({ at }) => ({ was: at }), picture_forget: () => { past = []; },
    checkup_look: (a) => new Promise((ok) => { ends[a.session.id] = () => ok([]); }),
  }, {
    "./admin": { badge: () => h("b") }, "./risks": { risks: () => [] }, "./portrait": { changes: (was) => { if (was.was) compared = was; return { parts: [], gaps: [] }; }, PARTS: {}, portrait: () => ({ parts: {} }) },
    "./rules": { examine: () => ({ findings: [{ level: "bad", title: "Disco", why: "", look: "df", fix: "", run: "" }], gaps: [], fine: [] }) },
  });
  let compared;
  const row = (id) => p.view.el.querySelectorAll("details").find((d) => d.dataset.key === id);
  p.view.el.querySelectorAll("button").find((b) => b.className === "primary").onclick();
  await soon();
  ends[1]();
  await soon();
  const one = row("1");
  one.open = true;
  const finding = one.querySelectorAll("details").find((d) => d.className.startsWith("finding"));
  finding.open = true;
  const pick = one.querySelector("select");
  pick.value = "d10";
  pick.onchange();
  await soon();
  pick.focus();
  ends[2]();
  await soon();
  assert.ok(row("1") === one && one.isConnected && finding.isConnected && finding.open && one.open);
  assert.deepEqual([pick.value, document.activeElement === pick, compared.was], ["d10", true, 10]);
  // Il server appena arrivato si può scegliere per il confronto.
  assert.deepEqual(pick.children.map((o) => o.value), ["d20", "d10", "s2"]);
  // Tolti i ritratti si aggiorna solo quel riquadro.
  const drop = button(one, "Elimina i ritratti…");
  drop.focus();
  await drop.onclick();
  await soon();
  assert.ok(row("1") === one && finding.open && drop.hidden && document.activeElement === pick);
  assert.deepEqual(pick.children.map((o) => o.value), ["s2"]);
});

test("Impostazioni: per conservare di meno si chiede prima", async (t) => {
  page(t);
  const settings = { ...load("settings", { "./i18n": i18n }).DEFAULT_SETTINGS, historyDays: 0, versionsDays: 90 };
  const log = [];
  let yes = false;
  let broken = false;
  const theme = new Proxy({}, { get: () => "#000" });
  const some = (more = {}) => new Proxy(more, { get: (o, k) => (k in o ? o[k] : () => h("div")) });
  const loadSettings = load("preferences", {
    "@tauri-apps/api/app": { getVersion: async () => "1" }, "@tauri-apps/api/core": { invoke: async (cmd) => { log.push([cmd, settings.historyDays, settings.versionsDays]); if (cmd === "history_usage" && broken) throw "chiusa"; return { history_usage: 9, past_usage: [3, 9] }[cmd]; } },
    "./api": { bytes: String, explain: String, isMac: true }, "./ai": some({ ai: { phase: "off" }, speed: () => 0 }), "./backup": some({ KINDS: {} }), "./colors": { colorTools: () => ({ el: h("div"), reload() {} }) }, "./keyboard": some({ shortcutList: () => ({ el: h("div"), reload() {}, stop() {} }) }), "./remember": { flushDiary: async () => {} },
    "./words": { wordList: () => ({ el: h("div"), reload() {} }) }, "./shortcuts": { shown: String }, "./sessions": { folders: () => [] }, "./shells": { loadShells: async () => {}, shells: [], sameShell: () => false, shellName: String },
    "./settings": { ACCENTS: {}, allSchemes: () => [], DEFAULT_SETTINGS: settings, flushSettings: async () => {}, isLight: () => false, lightTerminal: () => false, SCHEMES: { giorno: { theme }, notte: { theme } }, settings, terminalFont: () => "", terminalTheme: () => theme },
    "./terminal": { applySettings() {}, openView: (_, make) => { view = make({ changed() {} }); } }, "./tools": some(), "./trouble": some(), "./report": some(), "./closing": some(), "./updates": some({ updateState: () => "" }), "./secrets": some({ vaultRows: () => ({ rows: [], dispose() {} }) }),
    "./ui": { ...ui, confirm: async (title) => { log.push([title, settings.historyDays, settings.versionsDays]); return yes; }, fail: (e) => log.push(["fail", e]) }, "./i18n": { ...i18n, LANGUAGES: [] },
  });
  let view;
  loadSettings.openSettings();
  body.append(view.el);
  await soon();
  const choose = async (box, v) => { log.length = 0; box.value = v; box.onchange(); await soon(); return log.map((x) => x[0]); };
  const history = view.el.querySelectorAll("select").find((s) => s.children.some((o) => o.value === "0" && o.textContent === "Per sempre") && s.children.some((o) => o.value === "30") && s.value === "0" && s.children[0].value !== "0");
  const versions = view.el.querySelectorAll("select").find((s) => s.attrs["aria-label"] === "Durata delle versioni");
  // Un no non cambia nulla, e la scelta torna quella di prima.
  assert.ok((await choose(history, "30")).includes("Conservare di meno?"));
  assert.deepEqual([settings.historyDays, history.value], [0, "0"]);
  assert.ok((await choose(versions, "30")).includes("Conservare di meno?"));
  assert.deepEqual([settings.versionsDays, versions.value], [90, "90"]);
  // Prima del sì il motore vede ancora il limite di prima.
  yes = true;
  await choose(history, "30");
  assert.ok(log.filter((x) => x[1] === 30).every((x) => x[0] === "history_usage") && settings.historyDays === 30);
  // Di più non elimina nulla.
  assert.ok(!(await choose(history, "365")).includes("Conservare di meno?") && settings.historyDays === 365);
  // Se non si sa che cosa c'è, resta com'era ma si può eliminare tutto.
  broken = true;
  assert.ok((await choose(history, "30")).includes("fail"));
  assert.deepEqual([settings.historyDays, history.value], [365, "365"]);
  loadSettings.openSettings();
  await soon();
  assert.equal(button(view.el, "Elimina tutta…").disabled, false);
});

test("Cronologia: se una parte non si legge si dice accanto ai risultati", async (t) => {
  page(t);
  El.prototype.scrollIntoView = () => {};
  t.after(() => { delete El.prototype.scrollIntoView; });
  let unread = 2;
  const { openHistory } = load("history", {
    "@tauri-apps/api/core": { invoke: async () => ({ hits: [{ server: "1", name: "web", at: 1, cmd: "uptime", times: 1 }], total: 1, servers: { 1: "web" }, unread }) },
    "./access": access, "./api": { label: (s) => s.name }, "./remember": { day: () => 0, flushDiary: async () => {} }, "./sessions": { allSessions: () => [] }, "./settings": { settings: {} }, "./ui": ui, "./i18n": i18n,
  });
  await openHistory();
  assert.match(body.textContent, /uptime.*Una parte della cronologia non si può leggere/);
  body.replaceChildren();
  unread = 0;
  await openHistory();
  assert.doesNotMatch(body.textContent, /non si può leggere/);
});

// ---- finestra "Modifica connessione" ----

/** La finestra vera, con il catalogo e il gestore di password finti. `s`: che cosa si modifica. */
function editing(t, s = {}, { reference = null, translate = i18n, connect = false } = {}) {
  // Quel poco di un modulo che la pagina finta non ha.
  const more = { checked: false, required: false, placeholder: "", selectedIndex: 0, checkValidity: () => true, setCustomValidity() {}, options: { get() { return this.children; } }, firstElementChild: { get() { return this.children[0]; } } };
  for (const [k, v] of Object.entries(more)) Object.defineProperty(El.prototype, k, { configurable: true, ...(v.get ? v : { value: v, writable: true }) });
  t.after(() => { for (const k of Object.keys(more)) delete El.prototype[k]; body.replaceChildren(); });
  const api = load("api", { "./i18n": translate, "./diary": { trace() {} } });
  const catalog = { sessions: [], identities: [] }, w = { saved: catalog.sessions, sent: [], said: [], asked: [], opened: [], locked: true, broken: "", yes: true };
  const invoke = async (cmd, a) => {
    if (cmd === "reference_get") return reference;
    if (cmd === "managers_list") return [{ id: "pass", name: "pass", here: true }];
    if (cmd === "reference_set") { if (w.locked) throw "La cassaforte è bloccata"; w.reference = a; return true; }
    if (cmd !== "session_save") return null;
    w.sent.push(a);
    if (w.broken) throw w.broken;
    const at = catalog.sessions.findIndex((x) => x.id === a.session.id);
    catalog.sessions.splice(at < 0 ? catalog.sessions.length : at, 1, a.session);
    return a.session;
  };
  const core = { "@tauri-apps/api/core": { invoke } }, quiet = { ...ui, fail: (e) => w.said.push(e), toast() {}, confirm: async (...q) => { w.asked.push(q[1]); return w.yes; } };
  const defaults = load("defaults", { "./api": api, "./settings": { settings: { folders: {} } } });
  const proxy = load("proxy", { "./api": api, "./i18n": translate, "./defaults": defaults });
  const secrets = load("secrets", { ...core, "./i18n": translate, "./ui": { ...quiet, dialog: async () => ({ manager: "pass", item: "web/server", code: "" }) } });
  const sessions = { ago: String, allSessions: () => catalog.sessions, allTags: () => [], cleanFolder: (x) => x, folders: () => [], parseTags: () => [], tone: () => "", usage: {}, reload: async () => {}, removeSessions: async (l) => { for (const x of l) catalog.sessions.splice(catalog.sessions.findIndex((y) => y.id === x.id), 1); } };
  const code = readFileSync(new URL("../src/sessions.ts", import.meta.url), "utf8").match(/export async function saveSession[\s\S]*?\n}\n/)[0];
  const out = {};
  new Function("exports", "invoke", "fail", "reload", "sessions", "uid", ts.transpile(code, { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(out, invoke, quiet.fail, sessions.reload, catalog.sessions, api.uid);
  const { editSession } = load("editor", {
    ...core, "./api": api, "./i18n": translate, "./ui": quiet, "./defaults": defaults, "./proxy": proxy, "./secrets": secrets, "./sessions": { ...sessions, saveSession: out.saveSession },
    "./recipe-format": {}, "./identity": { wayOf: () => "" }, "./rdp-keys": { LAYOUTS: [] }, "./settings": { allSchemes: () => [] }, "./terminal": { openSession: (x) => w.opened.push(x.id) }, "./graphics": {},
    "./wizard": { BAUDS: [9600], field: (text, input, hint = "") => h("label", {}, h("span", {}, text), input, hint && h("small", {}, hint)), portPicker: () => ({ el: h("div"), value: "" }), tester: () => ({ el: h("div"), say() {}, paint() {} }) },
  });
  const first = { ...api.emptySession(), ...s };
  if (first.id) catalog.sessions.push(first);
  w.done = editSession(first, "Salva", connect);
  const d = body.querySelector("dialog"), form = d.querySelector("form");
  w.input = (name) => form.querySelectorAll("label").find((l) => l.children[0].textContent === name).children[1];
  w.write = (name, v) => { w.input(name).value = v; form.oninput(); };
  w.pick = async () => { button(form, "Scegli…").onclick(); await soon(); };
  // Un pulsante spento perde il fuoco, come nel browser.
  w.send = () => { document.activeElement = body; return form.onsubmit({ preventDefault() {}, submitter: null }); };
  w.kind = (v) => { for (const i of form.querySelectorAll("input")) if (i.type === "radio" && ["ssh", "ftp", "webdav", "s3"].includes(i.value)) i.checked = i.value === v; form.oninput(); };
  w.isOpen = () => d.isConnected;
  w.remove = async () => { button(form, "Elimina").onclick(); await soon(); };
  w.leave = async () => { button(d, "Chiudi").onclick(); await soon(); };
  return w;
}

test("Connessione nuova: se la voce del gestore non si salva, riprovando non se ne crea un'altra", async (t) => {
  const w = editing(t);
  w.write("Indirizzo", "srv.example.com");
  w.write("Nome utente", "root");
  await w.pick();
  await w.send();
  assert.deepEqual([w.isOpen(), w.saved.length, w.said], [true, 1, ["La cassaforte è bloccata"]]);
  assert.equal(document.activeElement.textContent, "Salva");
  // Rinunciando si sa che la connessione c'è già.
  w.yes = false;
  await w.leave();
  assert.match(w.asked[0], /è già nel catalogo/);
  // Un ritocco tra i due tentativi parte da ciò che è stato salvato.
  w.write("Nome", "Sito");
  await w.leave();
  assert.match(w.asked[1], /non è stato salvato/);
  w.locked = false;
  await w.send();
  const [one] = w.saved;
  assert.deepEqual([w.isOpen(), w.saved.length, one.name, w.sent[1].base.id, w.reference.id], [false, 1, "Sito", one.id, one.id]);
  assert.equal((await w.done).id, one.id);
});

test("Connessione: chi rinuncia alla voce del gestore riceve quella già salvata, senza aprirla", async (t) => {
  // `connect`: dalla guida, dove salvare vuol dire anche connettersi.
  for (const connect of [false, true]) {
    const w = editing(t, { host: "web", user: "root" }, { connect });
    await w.pick();
    await w.send();
    assert.deepEqual([w.isOpen(), w.saved.length], [true, 1]);
    // Ciò che si scarta dopo non conta: vale il catalogo.
    w.write("Nome", "Scartato");
    await w.leave();
    const got = await w.done;
    assert.deepEqual([w.isOpen(), got?.id, got?.name, w.opened], [false, w.saved[0].id, "", []]);
    // Senza intoppi si connette solo chi lo ha chiesto.
    const ok = editing(t, { host: "web", user: "root" }, { connect });
    await ok.send();
    assert.deepEqual([(await ok.done).id, ok.opened], [ok.saved[0].id, connect ? [ok.saved[0].id] : []]);
  }
  // Annullata senza salvare, o eliminata: non c'è nulla da dare.
  const none = editing(t, { host: "web", user: "root" });
  await none.leave();
  assert.equal(await none.done, null);
  const gone = editing(t, { id: "1", host: "web", user: "root" });
  await gone.pick();
  await gone.send();
  await gone.remove();
  assert.deepEqual([gone.isOpen(), await gone.done], [false, null]);
});

test("Connessione: una modifica che il motore rifiuta resta nella finestra", async (t) => {
  const w = editing(t, { id: "1", host: "web", user: "root" });
  w.write("Nome", "Sito");
  w.write("Password o passphrase", "scritta");
  w.broken = "La cassaforte è bloccata";
  await w.send();
  assert.deepEqual([w.isOpen(), w.input("Nome").value, w.said], [true, "Sito", [w.broken]]);
  [w.broken, w.locked] = ["", false];
  await w.send();
  assert.deepEqual([w.isOpen(), w.saved[0].name, w.saved.length], [false, "Sito", 1]);
});

test("Connessione: la password che dà il gestore non si scrive, neanche dopo altre modifiche", async (t) => {
  const w = editing(t, { id: "1", host: "web", user: "root" }, { reference: { manager: "pass", item: "web/server", code: "" } });
  await soon();
  const secret = w.input("Password o passphrase");
  assert.equal(secret.disabled, true);
  w.write("Nome", "Sito");
  assert.equal(secret.disabled, true);
});

test("Connessione: gli esempi di indirizzo si traducono", (t) => {
  const { UI } = load("en");
  const english = { ...i18n, tr: (s, ...v) => tr(typeof s === "string" && s.includes("esempio.it") ? UI[s] ?? s : s, ...v) };
  const w = editing(t, {}, { translate: english });
  for (const [kind, want] of [["ftp", "ftp.example.com"], ["webdav", "cloud.example.com"], ["s3", "s3.example.com"], ["ssh", "server.example.com"]]) {
    w.kind(kind);
    assert.equal(w.input("Indirizzo").placeholder, want);
  }
});

// ---- gli stessi dati su più computer ----

test("Dati su più computer: da bloccata la cassaforte ferma il giro automatico, e si dice", async (t) => {
  const page = new EventTarget(), before = [globalThis.addEventListener, globalThis.removeEventListener];
  [globalThis.addEventListener, globalThis.removeEventListener] = [page.addEventListener.bind(page), page.removeEventListener.bind(page)];
  t.after(() => { [globalThis.addEventListener, globalThis.removeEventListener] = before; body.replaceChildren(); });
  const vault = { locked: true };
  const status = { place: { kind: "folder", path: "/x", session: "" }, passwords: false, last: 1 };
  const { openDevices } = load("devices", { "@tauri-apps/api/core": { invoke: async () => status }, "./api": { label: String }, "./defaults": { catalog: { sessions: [] } }, "./i18n": i18n, "./secrets": { vault }, "./ui": ui });
  await openDevices();
  const said = () => /cassaforte è bloccata/.test(body.textContent);
  assert.equal(said(), true);
  vault.locked = false;
  page.dispatchEvent(new Event("vault"));
  assert.equal(said(), false);
  body.replaceChildren();
  // Con un server non c'è nulla di automatico.
  [vault.locked, status.place.kind] = [true, "server"];
  await openDevices();
  assert.equal(said(), false);
});

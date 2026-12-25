// Prove della pagina: attesa dei nuovi tasti, domanda alla chiusura, campi affiancati.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const read = (path) => readFileSync(new URL(`../src/${path}`, import.meta.url), "utf8");
const load = (name, deps = {}) => {
  const out = {};
  const code = ts.transpile(read(`${name}.ts`), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", code)(out, (k) => deps[k] ?? {});
  return out;
};
const tr = (s, ...v) => (typeof s === "string" ? s : s.reduce((a, p, i) => a + v[i - 1] + p));

// ---- scelta dei nuovi tasti ----

/** Il minimo di una pagina: elementi con figli, e la finestra che riceve gli eventi. */
function shortcutPage(t) {
  const win = new EventTarget();
  const page = { visible: true, dialog: false };
  // Per togliere un ascoltatore Node riconosce { capture: true }, non il solo true dei browser.
  const listen = (how) => (type, f, capture = false) => win[how](type, f, { capture });
  const globals = { addEventListener: listen("addEventListener"), removeEventListener: listen("removeEventListener"), document: { querySelector: () => (page.dialog ? {} : null) }, CSS: { escape: (s) => s } };
  const before = Object.fromEntries(Object.keys(globals).map((k) => [k, Object.getOwnPropertyDescriptor(globalThis, k)]));
  for (const [k, value] of Object.entries(globals)) Object.defineProperty(globalThis, k, { value, configurable: true, writable: true });
  t.after(() => { for (const [k, d] of Object.entries(before)) d ? Object.defineProperty(globalThis, k, d) : delete globalThis[k]; });
  const h = (tag, props = {}, ...kids) => {
    const el = { tag, value: "", ...props, kids: kids.flat().filter(Boolean), focus() {} };
    el.all = () => [el, ...el.kids.flatMap((k) => k.all?.() ?? [])];
    el.contains = (x) => el.all().includes(x);
    el.replaceChildren = (...k) => { el.kids = k; };
    el.querySelector = () => null;
    el.getClientRects = () => (page.visible ? [{}] : []);
    return el;
  };
  const settings = { keys: {} };
  const capture = { on: false };
  const { shortcutList } = load("keyboard", {
    "./settings": { settings }, "./terminal": { applySettings() {} }, "./i18n": { tr }, "./ui": { h, iconButton: () => h("button") },
    "./shortcuts": {
      capture, actions: () => [{ id: "new", title: "Nuovo" }], owners: () => [], reserved: () => false, usable: () => true, show: (x) => x, shown: () => "", keysOf: () => [], original: () => "",
      combos: (e) => [`Ctrl+${e.key}`], assign: (id, combo) => ({ [id]: combo }),
    },
  });
  const { el, reload } = shortcutList(() => {});
  reload();
  const button = () => el.all().find((x) => x.className === "keys-now");
  const send = (type, props) => {
    const e = new Event(type, { cancelable: true });
    for (const [k, value] of Object.entries(props)) Object.defineProperty(e, k, { value });
    win.dispatchEvent(e);
    return e;
  };
  return { page, settings, capture, button, send, other: h("div"), press: (key) => send("keydown", { key, ctrlKey: true }) };
}

test("l'attesa dei nuovi tasti finisce quando si va altrove", (t) => {
  const p = shortcutPage(t);
  const free = (why) => {
    assert.equal(p.capture.on, false, why);
    assert.equal(p.press("c").defaultPrevented, false, why);
    assert.deepEqual(p.settings.keys, {}, why);
  };
  for (const type of ["pointerdown", "focusin"]) {
    p.button().onclick();
    p.send(type, { target: p.button() });
    assert.equal(p.capture.on, true, `${type} nell'elenco`);
    p.send(type, { target: p.other });
    free(`${type} fuori dall'elenco`);
  }
  // Senza un clic: la scheda cambia da sola, o compare una domanda.
  for (const [change, back] of [[{ visible: false }, { visible: true }], [{ dialog: true }, { dialog: false }]]) {
    p.button().onclick();
    Object.assign(p.page, change);
    assert.equal(p.press("c").defaultPrevented, false, JSON.stringify(change));
    free(JSON.stringify(change));
    Object.assign(p.page, back);
  }
  p.button().onclick();
  assert.equal(p.press("c").defaultPrevented, true);
  assert.deepEqual(p.settings.keys, { new: "Ctrl+c" });
});

// ---- chiusura dell'app ----

function closing({ tabs = [], kept = 0, copies = 0, held = 0 } = {}) {
  const log = [];
  const asked = [];
  const { onClose, reloadPage, keepPage } = load("closing", {
    "@tauri-apps/api/window": { getCurrentWindow: () => ({ destroy: async () => log.push("chiusa") }) },
    "./files": { transferCount: () => copies }, "./tunnels": { keptCount: () => kept }, "./terminal": { tabs, abandon: async () => log.push("lasciate") }, "./i18n": { tr },
    "./log": { endLogs: async () => log.push("registri") }, "./remember": { flushDiary: async () => log.push("cronologia"), heldBack: () => held }, "./settings": { flushSettings: async () => log.push("impostazioni") },
    "./ui": { dialog: (o) => new Promise((ok) => asked.push({ ...o, answer: ok })) },
  });
  return { log, asked, reloadPage, keepPage, close: () => { const e = { stopped: false, preventDefault() { this.stopped = true; } }; return { e, done: onClose(e) }; } };
}
const tab = (o) => ({ panes: [], live: false, ...o });
const session = {};

test("senza nulla in corso l'app si chiude subito, ma i registri si finiscono di scrivere", async () => {
  const c = closing({ tabs: [tab({ session, panes: [{ live: false, log: {} }] })] });
  const { e, done } = c.close();
  await done;
  assert.deepEqual([e.stopped, c.asked.length, c.log], [false, 0, ["registri", "cronologia", "impostazioni"]]);
});

test("ogni cosa in corso basta da sola a chiedere", async () => {
  for (const [state, text] of [
    [{ tabs: [tab({ session, live: true })] }, /una sessione attiva/],
    // La linea è caduta: nessuna sessione, ma il testo è ancora lì.
    [{ tabs: [tab({ session, from: "c", view: { unsaved: true } })] }, /^Un file ha modifiche non salvate/],
    [{ tabs: [tab({ panes: [{ taping: {} }] })] }, /registrazione è in corso/],
    // Flotta, Log, controlli e agenti AI non hanno una sessione, ma lavorano.
    [{ tabs: [tab({ view: {}, live: true })] }, /^Una scheda ha qualcosa in corso/],
    [{ tabs: [tab({ view: {}, live: true }), tab({ view: {}, live: true })] }, /^2 schede hanno qualcosa in corso/],
    [{ held: 1 }, /^Un comando aspetta che sblocchi la cassaforte/], [{ held: 3 }, /^3 comandi aspettano/], [{ kept: 1 }, /Un tunnel/], [{ copies: 2 }, /2 trasferimenti/],
  ]) {
    const c = closing(state);
    const { e } = c.close();
    assert.equal(e.stopped, true, String(text));
    assert.match(c.asked[0].message, text);
  }
});

test("una sola domanda per tutto, anche chiudendo due volte", async () => {
  const c = closing({
    kept: 2, copies: 1,
    tabs: [tab({ session, live: true, panes: [{ live: true, kept: true, taping: {} }] }), tab({ session, live: true }), tab({ session, from: "c", live: true, view: { unsaved: true } })],
  });
  const first = c.close();
  const second = c.close();
  await second.done;
  assert.deepEqual([second.e.stopped, c.asked.length], [true, 1]);
  for (const text of ["Un file ha modifiche", "2 sessioni attive", "Un terminale continua sul server", "2 tunnel", "Un trasferimento", "Una registrazione"]) assert.ok(c.asked[0].message.includes(text), text);
  c.asked[0].answer(null);
  await first.done;
  assert.deepEqual(c.log, []);
  // Dopo un ripensamento si può chiedere di nuovo.
  const again = c.close();
  c.asked[1].answer({});
  await again.done;
  assert.deepEqual(c.log, ["registri", "cronologia", "impostazioni", "chiusa"]);
});

// ---- ricarica della pagina ----

/** Ogni punto che ricarica: la lingua e le impostazioni recuperate. */
function reloading(state) {
  const c = closing(state);
  const settings = { language: "it" };
  const note = (x) => async () => { c.log.push(x); };
  const { applyLanguage } = load("preferences", {
    "./closing": c, "./i18n": { tr }, "./settings": { settings, flushSettings: note("impostazioni") }, "./terminal": { tabs: state.tabs ?? [] }, "./ui": { toast: (x) => c.log.push(x) },
  });
  const { checkBackups } = load("backup", {
    "@tauri-apps/api/core": { invoke: async (cmd) => (cmd === "backup_check" ? [{ name: "settings", last: { at: 1 } }] : c.log.push(cmd)) },
    "./closing": c, "./i18n": { tr }, "./settings": { loadSettings: note("rilette") }, "./terminal": { applySettings: () => c.log.push("applicate") }, "./ui": { confirm: async () => true },
  });
  return { ...c, applyLanguage, checkBackups };
}

test("nessuna ricarica fa perdere qualcosa senza chiederlo", async (t) => {
  const before = Object.getOwnPropertyDescriptor(globalThis, "location");
  const page = { count: 0, reload() { this.count++; } };
  for (const [k, value] of Object.entries({ location: page, sessionStorage: { removeItem(k) { delete this[k]; } } })) Object.defineProperty(globalThis, k, { value, configurable: true, writable: true });
  t.after(() => { before ? Object.defineProperty(globalThis, "location", before) : delete globalThis.location; delete globalThis.sessionStorage; });
  const tick = () => new Promise((ok) => setTimeout(ok, 5));
  for (const [state, text] of [
    [{ tabs: [tab({ session, from: "c", view: { unsaved: true } })] }, /Un file ha modifiche non salvate/],
    [{ tabs: [tab({ session, live: true })] }, /una sessione attiva/],
    // Alla chiusura una shell di questo computer non si chiede, ma una ricarica nessuno se l'aspetta.
    [{ tabs: [tab({ live: true })] }, /una sessione attiva/],
    [{ copies: 1 }, /Un trasferimento/],
    [{ held: 2 }, /2 comandi aspettano/],
  ]) for (const what of ["applyLanguage", "checkBackups"]) {
    const why = `${what} ${text}`;
    const c = reloading(state);
    page.count = 0;
    let done = c[what]();
    await tick();
    assert.equal(c.asked.length, 1, why);
    assert.match(c.asked[0].message, text);
    c.asked[0].answer(null);
    await done;
    assert.equal(page.count, 0, why);
    // Le impostazioni recuperate valgono comunque: al primo salvataggio quelle vecchie le coprirebbero.
    if (what === "checkBackups") assert.deepEqual(c.log, ["backup_restore", "rilette", "applicate"]);
    else assert.ok(!sessionStorage.settings && c.log.some((x) => x.includes("prossimo avvio")), why);
    done = c[what]();
    await tick();
    c.asked[1].answer({});
    await done;
    assert.equal(page.count, 1, why);
    assert.ok(c.log.includes("lasciate") && c.log.includes("cronologia"), why);
  }
  // I tunnel tenuti dal motore restano aperti: non c'è nulla da chiedere.
  const c = reloading({ kept: 1 });
  page.count = 0;
  await c.applyLanguage();
  assert.deepEqual([page.count, c.asked.length], [1, 0]);
});

test("i comandi del sistema non ricaricano la pagina", () => {
  const { keepPage } = closing();
  const page = new EventTarget();
  keepPage(page);
  const stopped = (type, props) => {
    const e = new Event(type, { cancelable: true });
    for (const [k, value] of Object.entries(props)) Object.defineProperty(e, k, { value });
    page.dispatchEvent(e);
    return e.defaultPrevented;
  };
  for (const [props, want] of [[{ key: "F5" }, true], [{ key: "r", ctrlKey: true }, true], [{ key: "R", ctrlKey: true, shiftKey: true }, true], [{ key: "r", metaKey: true }, true], [{ key: "r" }, false], [{ key: "c", ctrlKey: true }, false]])
    assert.equal(stopped("keydown", props), want, JSON.stringify(props));
  const target = (field) => ({ closest: () => (field ? {} : null) });
  globalThis.getSelection = () => null;
  assert.equal(stopped("contextmenu", { target: target(false) }), true);
  // Nei campi il menu del sistema serve per copiare e incollare.
  assert.equal(stopped("contextmenu", { target: target(true) }), false);
  globalThis.getSelection = () => ({ isCollapsed: false, containsNode: () => true });
  assert.equal(stopped("contextmenu", { target: target(false) }), false);
  delete globalThis.getSelection;
});

// ---- stile ----

test("i campi affiancati si adattano a quanti sono", () => {
  const rules = [...read("style.css").matchAll(/^\.pair\.even \{(.*)\}/gm)].map((m) => m[1]);
  assert.equal(rules.length, 1);
  assert.match(rules[0], /repeat\(auto-fit, minmax\(90px, 1fr\)\)/);
});

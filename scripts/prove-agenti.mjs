// La pagina degli agenti AI, con una pagina e un motore finti: chi decide, che cosa si copre, che cosa resta scritto.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

// ---- il minimo di una pagina ----

class El extends EventTarget {
  kids = []; attrs = {}; dataset = {}; className = ""; title = ""; hidden = false; disabled = false; open = false; checked = false; value = ""; tabIndex = -1; parentElement = null;
  classList = { add() {}, remove() {}, toggle() {} };
  constructor(tag) { super(); this.tag = tag; }
  get children() { return this.kids.filter((k) => k instanceof El); }
  get isConnected() { return this === body || !!this.parentElement?.isConnected; }
  get textContent() { return this.kids.map((k) => (k instanceof El ? k.textContent : k)).join(""); }
  set textContent(t) { this.replaceChildren(t); }
  append(...all) { for (const k of all) { if (k instanceof El) { k.remove(); k.parentElement = this; } this.kids.push(k); } }
  replaceChildren(...all) { for (const k of this.children) k.remove(); this.kids = []; this.append(...all); }
  remove() {
    if (this.contains(document.activeElement)) document.activeElement = body;
    if (this.parentElement) this.parentElement.kids = this.parentElement.kids.filter((k) => k !== this);
    this.parentElement = null;
  }
  contains(x) { for (; x; x = x.parentElement) if (x === this) return true; return false; }
  querySelectorAll(tag) { return this.children.flatMap((k) => [...(k.tag === tag ? [k] : []), ...k.querySelectorAll(tag)]); }
  focus() { document.activeElement = this; }
}
const body = new El("body");
Object.assign(globalThis, { document: { body, activeElement: body, hasFocus: () => true } });
const win = new EventTarget();
globalThis.dispatchEvent = (e) => win.dispatchEvent(e);
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "Mac" }, configurable: true });
let now = 10_000;
Object.defineProperty(performance, "now", { value: () => now });

const load = (name, deps = {}) => {
  const out = {};
  const code = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", code)(out, (k) => deps[k] ?? {});
  return out;
};
const tr = (s, ...v) => (typeof s === "string" ? s : s.reduce((a, p, i) => a + v[i - 1] + p));
const i18n = { tr, engine: String, locale: "it" };
const h = (tag, props = {}, ...kids) => {
  const el = new El(tag);
  for (const [k, v] of Object.entries(props)) k.startsWith("data-") ? (el.dataset[k.slice(5)] = v) : k.includes("-") ? (el.attrs[k] = v) : (el[k] = v);
  el.append(...kids.filter((k) => k || k === 0));
  return el;
};
const saved = [];
const tape = load("tape", { "./i18n": i18n, "./data": { load: async () => [], save: async (_, v) => { saved.push(v); } }, "./api": { uid: () => `r${saved.length}` }, "./ui": {} });
const risks = load("risks", { "./i18n": i18n });

/** Una pagina nuova, con ciò che ha chiesto al motore e a chi la guarda. */
function page({ refuse = [], answer = () => ({ name: "Sito" }), yes = true } = {}) {
  const calls = [], toasts = [], questions = [];
  let hear, view;
  const sessions = [{ id: "s", name: "Sito", host: "web.example.com", folder: "", env: "" }, { id: "p", name: "Cassa", host: "10.0.0.9", folder: "", env: "prod" }];
  const terminal = { active: null, activate() {}, otherConns: new Set(), openView: (_, make) => { view = make(tab); } };
  const tab = { activity: false, changed() {} };
  terminal.active = tab;
  const agents = load("agents", {
    "@tauri-apps/api/core": { invoke: async (cmd, args) => { calls.push([cmd, args]); if (cmd === "agents_setup") return { program: "/x/shellhen", reads: ["df -h"] }; if (cmd === "agents_allow" && refuse.length) throw refuse.shift(); } },
    "@tauri-apps/api/event": { listen: async (_, f) => { hear = (payload) => f({ payload }); return () => { hear = null; }; } },
    "@tauri-apps/api/window": { getCurrentWindow: () => ({ requestUserAttention: async () => {} }), UserAttentionType: {} },
    "@tauri-apps/plugin-clipboard-manager": {}, "./access": { announce() {}, redraw: (_, f) => f() },
    "./api": { address: (s) => `io@${s.host}`, ENVS: { prod: "Produzione" }, explain: String, isSsh: () => true, label: (s) => s.name },
    "./defaults": { envOf: (s) => s.env }, "./risks": risks, "./sessions": { allSessions: () => sessions, changeHooks: [] }, "./tape": tape, "./terminal": terminal,
    "./ui": { h, icon: () => new El("svg"), iconButton: () => new El("button"), toast: (t) => toasts.push(t), fail: (e) => toasts.push(String(e)), confirm: async (t) => { questions.push(t); return yes; }, dialog: async (o) => { questions.push(o.title); return answer(o); } },
    "./i18n": i18n,
  });
  agents.openAgents();
  body.append(view.el);
  const button = (text) => view.el.querySelectorAll("button").filter((b) => b.textContent === text).at(-1);
  const turn = async (n, on = true) => { const b = view.el.querySelectorAll("input")[n]; b.checked = on; b.onchange(); await soon(); };
  return { agents, calls, toasts, questions, tab, view, terminal, button, turn, hear: (e) => hear(e), of: (cmd) => calls.filter(([c]) => c === cmd).map(([, a]) => a) };
}
const soon = () => new Promise((ok) => setTimeout(ok, 5));
const ask = (id, command, listed = false) => ({ kind: "ask", id, agent: "Prova", sessionId: "s", command, listed });

test("si accende una connessione alla volta, e la produzione chiede di più", async () => {
  const p = page();
  assert.equal(p.button("Ferma tutto").disabled, true);
  // Le connessioni sono in ordine di cartella, poi come nel catalogo.
  await p.turn(0);
  assert.deepEqual(p.of("agents_allow"), [{ id: "s", name: "Sito", prod: false }]);
  assert.equal(p.questions.length, 1);
  await p.turn(1);
  assert.deepEqual(p.of("agents_allow")[1], { id: "p", name: "Sito", prod: true });
  assert.match(p.questions[1], /produzione/);
  const no = page({ yes: false });
  await no.turn(1);
  assert.equal(no.of("agents_allow").length, 0);
  assert.equal(no.view.el.querySelectorAll("input")[1].checked, false);
  // Un nome che il motore rifiuta si può correggere.
  const names = ["10.0.0.9", "Cassa"];
  const again = page({ refuse: ["Questo nome contiene l'indirizzo"], answer: () => ({ name: names.shift() }) });
  await again.turn(1);
  assert.deepEqual(again.of("agents_allow").map((a) => a.name), ["10.0.0.9", "Cassa"]);
  assert.equal(p.agents.suggested({ name: "WEB.example.com nuovo", host: "web.example.com" }), "");
});

test("un comando si legge per intero e aspetta un sì", async () => {
  const p = page();
  await p.turn(0);
  now += 5000;
  p.hear(ask("1", "rm -rf /srv/x"));
  assert.equal(p.view.live, true);
  assert.ok(p.view.el.querySelectorAll("pre").some((x) => x.textContent === "rm -rf /srv/x"));
  assert.match(p.view.el.textContent, /Cancella file/);
  // Appena comparso, un clic partito prima non vale; un no sì.
  p.button("Esegui una volta").onclick();
  assert.equal(p.of("agents_say").length, 0);
  now += 1000;
  p.button("Esegui una volta").onclick();
  p.button("Esegui una volta").onclick();
  assert.equal(p.of("agents_say")[0].say, "once");
  assert.ok(p.button("Esegui una volta").disabled);
  assert.equal(p.button("Sì, e permetti le letture"), undefined);
  // Finita la prima, la tastiera non si trova sul sì della seconda.
  p.hear(ask("2", "df -h", true));
  assert.ok(p.button("Sì, e permetti le letture"));
  p.view.el.querySelectorAll("button").find((b) => b.textContent === "Rifiuta").focus();
  p.hear({ kind: "start", id: "1", agent: "Prova", sessionId: "s", command: "rm -rf /srv/x", free: false });
  assert.equal(document.activeElement.textContent, "Aspettano te");
  p.button("Esegui una volta").onclick();
  assert.equal(p.of("agents_say").filter((a) => a.call === "2").length, 0);
});

test("all'agente arriva il testo coperto, e la registrazione è uguale", async () => {
  const p = page();
  await p.turn(0);
  const command = "cat .env # token=abc123def";
  p.hear({ kind: "start", id: "1", agent: "Prova", sessionId: "s", command, free: false });
  p.hear({ kind: "raw", id: "1", text: "DB_PASSWORD=hunter2hunter\nvisto abc123def e hunter2hunter", skipped: 7, code: 0, late: false });
  const [sent] = p.of("agents_cover");
  assert.equal(sent.text, "DB_PASSWORD=‹segreto›\nvisto ‹segreto› e ‹segreto›");
  p.hear({ kind: "end", id: "1", state: "done", note: "" });
  p.hear(ask("2", "echo password=segretissima"));
  p.hear({ kind: "end", id: "2", state: "refused", note: "" });
  await soon();
  const [rec] = saved.at(-1);
  assert.equal(rec.acts.length, 2);
  assert.deepEqual([rec.acts[0].code, rec.acts[0].keep, rec.acts[1].keep, rec.acts[1].out], [0, true, false, ["Rifiutato"]]);
  assert.doesNotMatch(JSON.stringify(saved), /hunter2|abc123def|segretissima/);
  // Ciò che si legge è ciò che è partito.
  assert.ok(p.view.el.querySelectorAll("pre").some((x) => x.textContent === sent.text));
  assert.equal(p.view.live, false);
});

test("Ferma e la chiusura spengono tutto, e nulla resta senza una fine", async () => {
  const p = page();
  await p.turn(0);
  assert.ok(p.terminal.otherConns.has("agents"));
  p.button("Ferma tutto").onclick();
  await soon();
  assert.equal(p.of("agents_stop").length, 1);
  assert.match(p.view.el.textContent, /Spento: nessun agente/);
  await p.turn(0);
  p.hear(ask("9", "sleep 5"));
  await p.view.dispose();
  await soon();
  assert.equal(p.of("agents_stop").length, 2);
  assert.ok(!p.terminal.otherConns.has("agents"));
  assert.deepEqual(saved.at(-1)[0].acts.map((a) => a.out), [["Interrotto"]]);
  // La scheda si chiude mentre si sceglie il nome: niente resta acceso.
  let name;
  const late = page({ answer: () => new Promise((ok) => { name = ok; }) });
  await late.turn(0);
  await late.view.dispose();
  name({ name: "Sito" });
  await soon();
  assert.equal(late.of("agents_allow").length, 0);
});

test("spenta dal motore: si vede e si dice perché", async () => {
  const p = page();
  await p.turn(0);
  p.hear({ kind: "off", sessionId: "s", note: "La connessione ora è di produzione" });
  assert.match(p.toasts.at(-1), /Sito.*produzione/);
  assert.equal(p.view.el.querySelectorAll("input")[0].checked, false);
  assert.ok(p.button("Ferma tutto").disabled);
});

test("spenta con un comando in corso: si può ancora fermare", async () => {
  const p = page();
  await p.turn(0);
  const halt = p.button("Ferma tutto");
  p.hear({ kind: "start", id: "1", agent: "Prova", sessionId: "s", command: "sleep 9", free: false });
  halt.focus();
  p.hear({ kind: "off", sessionId: "s", note: "La connessione ora è di produzione" });
  assert.deepEqual([halt.disabled, document.activeElement === halt], [false, true]);
  assert.doesNotMatch(p.view.el.textContent, /Spento: nessun agente/);
  assert.match(p.view.el.textContent, /un comando in corso/);
  halt.onclick();
  await soon();
  assert.equal(p.of("agents_stop").length, 1);
  p.hear({ kind: "end", id: "1", state: "stopped", note: "" });
  assert.equal(halt.disabled, true);
  assert.equal(document.activeElement.textContent, "Aspettano te");
  assert.match(p.view.el.textContent, /Spento: nessun agente/);
});

test("gli avvisi non dipendono dall'agente", () => {
  const { notes } = page().agents;
  assert.deepEqual(notes("df -h"), []);
  assert.match(notes("systemctl restart nginx").join(), /Può cambiare/);
  assert.match(notes("ls /tmp/аbc").join(), /lettere non comuni/);
});

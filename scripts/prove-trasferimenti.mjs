// Prova di chi segue i trasferimenti: cadute della linea, domande, file non riusciti, annullamento.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import ts from "typescript";

const rows = [];
const el = (over) => ({ style: {}, append() {}, replaceChildren() {}, setAttribute() {}, remove() { this.gone = true; }, ...over });
globalThis.document = { getElementById: () => ({ append: (r) => rows.push(r) }) };
const said = [];
const asked = [];
const calls = [];
/** Risposte del motore, in ordine, e azioni dei pulsanti della riga. */
let engine = [];
let buttons = {};
const tabs = [];
const tr = (x, ...v) => (typeof x === "string" ? x : x.reduce((a, p, i) => a + v[i - 1] + p));
const deps = {
  "@tauri-apps/api/core": {
    Channel: class {},
    invoke: async (cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === "sftp_transfer") return engine.shift()(args);
    },
  },
  "./admin": { isAdmin: () => false, banner: () => el(), adminHooks: [] },
  "./api": { bytes: String, label: (s) => s.name, isMac: false, uid: () => "t1" },
  "./i18n": { tr, engine: String, locale: "it" },
  "./settings": { settings: { keepMeta: true, maxSpeed: 0 } },
  "./terminal": { tabs, active: null, tabOf: (id) => tabs.find((t) => t.connId === id), inUse: (t) => tabs.includes(t) },
  "./rows": { Rows: class {} },
  "./ui": {
    h: (tag, props) => el({ tag, ...props }), icon: () => el(), toast: (t) => said.push(t), fail: (e) => said.push(`! ${e}`),
    iconButton: (name, _, run) => (buttons[name] = run, el()), dialog: async (o) => (asked.push(o), o.answer ?? answers.shift() ?? null),
    confirm: async (...a) => (asked.push(a), answers.shift() ?? false),
  },
};
let answers = [];
const files = {};
new Function("exports", "require", ts.transpile(readFileSync("src/files.ts", "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(files, (k) => deps[k] ?? {});

const report = (over = {}) => ({ done: 5, copied: 1, skipped: 0, kept: 0, renamed: [], saved: [], missed: [], ask: [], clash: [], failed: [], lost: false, late: true, ...over });
const run = async (tab, replies, given = []) => {
  for (const a of [said, asked, calls, rows]) a.length = 0;
  (engine = replies), (answers = given);
  tabs.splice(0, 9, tab);
  const r = await files.transfer(tab.connId, true, ["/x/a", "/x/b"], "/dati");
  assert.equal(files.transferCount(), 0);
  assert.ok(rows[0].gone && calls.at(-1)[0] === "transfer_end");
  return { r, sent: calls.filter((c) => c[0] === "sftp_transfer").map((c) => c[1]) };
};

// La linea cade: si aspetta la connessione nuova, e si continua senza ripetere l'ordine.
const tab = { connId: "c1", connected: true, live: false };
let { r, sent } = await run(tab, [
  () => {
    assert.ok(files.transferCount() === 1 && files.moving(tab));
    setTimeout(() => { tab.connId = "c2"; }, 50);
    return report({ lost: true, copied: 0 });
  },
  () => report({ copied: 2 }),
]);
assert.equal(r.copied, 2);
assert.deepEqual(sent.map((s) => [s.connId, !!s.order]), [["c1", true], ["c2", false]]);
assert.ok(said.length === 1 && !said[0].startsWith("!"));

// Annullato mentre aspetta la linea; scheda chiusa mentre aspetta.
({ r } = await run(tab, [() => (setTimeout(() => buttons.close(), 50), report({ lost: true }))]));
assert.ok(r === null && said[0] === "! Trasferimento annullato");
({ r } = await run(tab, [() => (setTimeout(() => tabs.pop(), 50), report({ lost: true }))]));
assert.ok(r === null && said[0].startsWith("! Trasferimento interrotto"));

// Tre file ci sono già: una risposta per il primo, poi una per tutti gli altri.
const clash = ["a", "b", "c"].map((path) => ({ path, size: 1, mtime: 1, oldSize: 2, oldMtime: null }));
({ sent } = await run(tab, [() => report({ clash, late: false }), () => report()], [{ what: "skip", all: "" }, { what: "both", all: "1" }]));
assert.deepEqual(sent[1].answer, { each: { a: "skip", b: "both" }, rest: "both" });
({ r, sent } = await run(tab, [() => report({ clash, late: false })]));
assert.ok(r === null && sent.length === 1, "rinuncia");

// Non riusciti: il motivo si legge, e si riprovano solo se la persona vuole.
const failed = [{ path: "/dati/a", reason: "sola lettura" }];
({ r, sent } = await run(tab, [() => report({ failed }), () => report({ failed })], [{}]));
assert.ok(sent.length === 2 && sent[1].answer.retry && r.failed.length === 1 && asked[0].message.includes("/dati/a: sola lettura"));

// Consenso negato prima di cominciare, e un errore definitivo.
({ r } = await run(tab, [() => report({ ask: ["/dati/a"], late: false })]));
assert.equal(r, null);
({ r } = await run(tab, [() => { throw "guasto"; }]));
assert.ok(r === null && said[0] === "! guasto");

// ---- da un server a un altro ----

const [web, copie] = ["web", "copie"].map((name) => ({ connId: name, connected: true, live: false, session: { name } }));
const cross = async (replies, given = []) => {
  for (const a of [said, asked, calls, rows]) a.length = 0;
  (engine = replies), (answers = given);
  tabs.splice(0, 9, web, copie);
  const r = await files.between(web, copie, ["/srv/sito"], "/dati");
  assert.ok(files.transferCount() === 0 && !files.moving(web) && calls.at(-1)[0] === "transfer_end");
  return { r, sent: calls.filter((c) => c[0] === "sftp_transfer").map((c) => c[1]) };
};
// Cade prima la partenza, poi l'arrivo: si aspetta ogni volta quella giusta, e gli id sono sempre quelli nuovi.
({ r, sent } = await cross([
  () => {
    assert.ok(files.moving(web) && files.moving(copie), "le connessioni servono tutte e due");
    setTimeout(() => { web.connId = "web2"; }, 50);
    return report({ lost: true, lostFrom: true });
  },
  () => (setTimeout(() => { copie.connId = "copie2"; }, 50), report({ lost: true, lostFrom: false })),
  () => report(),
]));
assert.deepEqual(sent.map((s) => [s.from, s.connId, !!s.order]), [["web", "copie", true], ["web2", "copie", false], ["web2", "copie2", false]]);
assert.ok(r.copied === 1 && said[0].startsWith("Copiato in copie, dati: sito"), said[0]);
// Si legge sempre da dove a dove, e su quale server c'è già il file.
({ sent } = await cross([() => report({ clash: clash.slice(0, 1), late: false }), () => report()], [{ what: "newer" }]));
assert.ok(asked[0].message.startsWith("copie: a\n") && asked[0].fields[0].options[1][1].includes("quello da copiare"));
assert.deepEqual(sent[1].answer, { each: { a: "newer" } });
// Il server di partenza si chiude mentre lo si aspetta.
({ r } = await cross([() => (setTimeout(() => tabs.shift(), 50), report({ lost: true, lostFrom: true }))]));
assert.ok(r === null && said[0].startsWith("! Trasferimento interrotto"));

// Verso dei pulsanti, ed elenco dei server.
const sides = {};
const isSsh = (s) => !!s && s.protocol !== "vnc";
new Function("exports", "require", ts.transpile(readFileSync("src/sides.ts", "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(
  sides, (k) => ({ "./i18n": { tr }, "./api": { hasFiles: isSsh, label: (s) => s.name || s.host, address: (s) => s.host } })[k]);
assert.deepEqual(sides.arrow(null, "web", true), ["Carica →", "Da Questo computer a web"]);
assert.deepEqual(sides.arrow("web", null, false), ["← Scarica", "Da web a Questo computer"]);
assert.deepEqual(sides.arrow("web", null, true), ["Scarica →", "Da web a Questo computer"]);
assert.deepEqual(sides.arrow("web", "copie", true), ["Copia →", "Da web a copie"]);
const saved = [{ id: "1", name: "web", host: "a" }, { id: "2", name: "web", host: "b" }, { id: "3", name: "schermo", host: "c", protocol: "vnc" }];
assert.deepEqual(sides.choices(saved, [null, saved[0], { id: "", host: "d" }]).map(([k, n]) => [k, n]), [["1", "web (a)"], ["2", "web (b)"], ["d", "d"]]);

console.log("Prove dei trasferimenti superate.");

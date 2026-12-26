// Prove di Flotta e log senza schermo: scelta dei server, ondate, risposte, esportazione, elenco dei log.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const load = (name, deps = {}) => {
  const out = {};
  const code = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", code)(out, (k) => deps[k] ?? {});
  return out;
};
const tr = (s, ...v) => (typeof s === "string" ? s : s.reduce((a, p, i) => a + v[i - 1] + p));
const { Picks } = load("picks");
const { Stream, timeOf, levelOf, clocks } = load("stream");
// Quelle vere: decidono loro che cosa è in produzione.
const defaults = load("defaults", { "./api": { lookup: {} }, "./settings": { settings: { folders: { Clienti: { env: "prod" } } } } });
const A = load("answers", { "./defaults": defaults, "./api": { address: (s) => `u@${s.id}`, label: (s) => s.name ?? s.id, bytes: (n) => `${n} B`, ENVS: { prod: "Produzione" } }, "./i18n": { tr, engine: (t) => `(${t})` } });
const s = (id, env = "", tags = [], folder = "") => ({ id, env, tags, folder });
const ids = (list) => list.map((x) => x.id).join("");

test("i gruppi per etichetta restano aggiornati", () => {
  const p = new Picks();
  let all = [s("a", "", ["web"]), s("b", "", ["web", "db"]), s("c")];
  p.tag("web", all);
  assert.equal(ids(p.from(all)), "ab");
  // Arriva un server con l'etichetta, un altro la perde.
  all = [s("a"), all[1], all[2], s("d", "", ["web"])];
  assert.equal(ids(p.from(all)), "bd");
  // Tolto a mano resta fuori, finché non si riaccende tutta l'etichetta.
  p.set([all[1]], false);
  p.set([all[2]], true);
  assert.equal(ids(p.from(all)), "cd");
  p.tag("web", all);
  assert.equal(ids(p.from(all)), "c");
  p.tag("web", all);
  assert.equal(ids(p.from(all)), "bcd");
  p.only(["a"]);
  assert.equal(ids(p.from(all)), "a");
  p.tag("db", all);
  assert.equal(ids(p.from([s("a"), s("b")])), "a");
  assert.equal(p.tags.size, 0);
});

test("la produzione non è mai nella prima ondata, se non la scegli", () => {
  const list = [s("p", "prod"), s("q", "prod"), s("x"), s("y"), s("t", "test"), s("z"), s("w")];
  assert.deepEqual(A.waves(list).map(ids), ["t", "xyz", "wpq"]);
  assert.deepEqual(A.waves(list, "p").map(ids), ["p", "txy", "zwq"]);
  assert.equal(A.waves(list.slice(0, 2)), null);
  assert.deepEqual(A.waves(list.slice(0, 2), "q").map(ids), ["q", "p"]);
  // Un solo server è già una scelta.
  assert.deepEqual(A.waves([list[0]]).map(ids), ["p"]);
  // Qualunque sia l'elenco: tutti una volta sola, e il primo non è in produzione se c'è un'alternativa.
  for (let n = 2; n < 120; n++) {
    const many = Array.from({ length: n }, (_, i) => s(`${i},`, i * 7 % 3 ? "prod" : ""));
    const w = A.waves(many);
    assert.equal(w[0].length, 1);
    assert.notEqual(w[0][0].env, "prod");
    assert.deepEqual(w.flat().map((x) => x.id).sort(), many.map((x) => x.id).sort());
  }
});

test("vale anche la produzione detta solo dalla cartella", () => {
  const list = [s("a", "", [], "Clienti/Acme"), s("b", "none", [], "Clienti"), s("c", "", [], "Clienti")];
  assert.deepEqual(A.waves(list).map(ids), ["b", "ac"]);
  assert.equal(A.waves([list[0], list[2]]), null);
  assert.deepEqual(list.map((x) => A.host(x).env), ["prod", "", "prod"]);
});

const event = (sessionId, state, more = {}) => ({ sessionId, state, code: null, text: "", tail: "", skipped: 0, mark: "", note: "", ...more });
test("risposte mentre arrivano", () => {
  const a = new A.Answers([s("a"), s("b"), s("c"), s("d")]);
  a.add([event("a", "running", { text: "uno\n", mark: "1" }), event("b", "running", { text: "uno\n", mark: "1" }), event("c", "connecting")]);
  assert.deepEqual(a.groups().map((g) => [g.state, g.servers.length]), [["running", 2], ["connecting", 1], ["waiting", 1]]);
  a.add([event("a", "done", { code: 0, text: "due\n", mark: "2" }), event("b", "done", { code: 0, text: "due\n", mark: "2" }), event("c", "done", { code: 0, text: "uno\nTRE\n", mark: "3" })]);
  const g = a.groups();
  // Prima l'eccezione.
  assert.deepEqual(g.map((x) => [x.state, x.servers.length, A.textOf(x)]).slice(0, 2), [["done", 1, "uno\nTRE"], ["done", 2, "uno\ndue"]]);
  a.close("Interrotto");
  assert.deepEqual(a.groups().filter((x) => x.state === "error").map((x) => [x.note, x.servers[0].name]), [["Interrotto", "d"]]);
  // Stesso testo visibile ma impronta diversa: in mezzo c'era altro.
  a.add([event("a", "done", { code: 0, mark: "4", skipped: 9, tail: "fine" })]);
  assert.equal(a.groups().filter((x) => x.state === "done").length, 3);
});

test("testo lungo: inizio, fine e quanto manca", () => {
  const g = { state: "done", code: 0, head: "a".repeat(1000), tail: "", skipped: 0 };
  assert.equal(A.textOf(g), g.head);
  const t = A.textOf({ ...g, head: `${g.head}b` }, 100);
  assert.ok(t.startsWith("a".repeat(50) + "\n[… 901 B") && t.endsWith("ab") && t.length < 150);
  assert.match(A.textOf({ ...g, tail: "z".repeat(1000), skipped: 5 }, 100), /^a{50}\n\[… 1905 B .*\]\nz{50}$/);
});

test("esportazione", () => {
  const groups = [
    { key: "1", state: "done", code: 0, note: "", head: "=1+1\n```\nfinto\n````\n", tail: "", skipped: 0, servers: [{ name: "web|1", address: "u@a", env: "prod" }, { name: "@due", address: "u@b", env: "" }] },
    { key: "2", state: "error", code: null, note: "Tempo scaduto", head: "", tail: "", skipped: 0, servers: [{ name: 'c"d', address: "u@c", env: "" }] },
    { key: "3", state: "running", code: null, note: "", head: "", tail: "", skipped: 0, servers: [{ name: "e", address: "u@e", env: "" }] },
  ];
  const r = A.record(0, "command", "df -h", groups);
  assert.deepEqual(A.summary(r), { at: 0, kind: "command", title: "df -h", servers: 3, bad: 1 });
  const md = A.markdown(r, "oggi");
  assert.ok(md.includes("`````text\n=1+1\n```\nfinto\n````\n`````") && md.includes("web\\|1 (u@a), Produzione") && md.includes("(Tempo scaduto)"));
  const csv = A.csv(r);
  // Una cella non diventa mai una formula.
  assert.ok(csv.includes(`"'=1+1\n`) && csv.includes(`"'@due"`) && csv.includes('"c""d"'));
  assert.equal(csv.trimEnd().split("\r\n").length, 4);
  assert.deepEqual(JSON.parse(A.json(r)).results.map((x) => [x.state, x.servers.length]), [["done", 2], ["error", 1]]);
  // Un output enorme non diventa un file enorme.
  assert.ok(JSON.stringify(A.record(0, "command", "", [{ ...groups[0], head: "x".repeat(2e6) }])).length < 300_000);
});

test("due risposte affiancate", () => {
  assert.deepEqual(A.pairs([[" ", "a"], ["-", "b"], ["-", "c"], ["+", "B"], [" ", "d"], ["+", "e"]]), [["a", "a", true], ["b", "B", false], ["c", null, false], ["d", "d", true], [null, "e", false]]);
});

// ---- log ----

const NOW = Date.UTC(2026, 11, 25, 12);
test("ore e gravità scritte nelle righe", () => {
  const at = (t, zone = 0) => { const x = timeOf(t, zone, NOW); return x === null ? null : new Date(x).toISOString(); };
  for (const [t, want, zone] of [
    ["2026-12-25T10:00:00.250Z ciao", "2026-12-25T10:00:00.250Z"], ["[2026-12-25 10:00:00,250] ciao", "2026-12-25T10:00:00.250Z"],
    ["2026-12-25T10:00:00+0130 x", "2026-12-25T08:30:00.000Z"], ["2026-12-25 10:00:00 x", "2026-12-25T09:00:00.000Z", 60],
    ["2026/12/25 10:00:00 [error] 1#1: x", "2026-12-25T10:00:00.000Z"], ["Dec 25 10:00:01 web sshd[1]: x", "2026-12-25T10:00:01.000Z"],
    ["Dec  5 10:00:01 web x", "2026-12-05T10:00:01.000Z"], ["Dec 31 23:00:00 web x", "2025-12-31T23:00:00.000Z"],
    ['1.2.3.4 - - [25/Dec/2026:10:00:00 +0100] "GET /"', "2026-12-25T09:00:00.000Z"],
    ["    at riga 12", null], ["Foo 25 10:00:01", null], ["", null],
  ]) assert.equal(at(t, zone), want, t);
  assert.deepEqual(["[error] x", "WARN: y", "panic: z", "ok, tutto bene", "terrore"].map(levelOf), [3, 4, 2, 6, 6]);
});

const row = (at, text = String(at), more = {}) => ({ at, source: 0, level: 6, text, aside: false, ...more });
test("righe in ordine di tempo", () => {
  const st = new Stream();
  st.add([row(1), row(5), row(9)]);
  st.add([row(7), row(3), row(5, "dopo")]);
  st.add([row(9, "ultima"), row(0)]);
  assert.deepEqual(st.rows.map((r) => r.text), ["0", "1", "3", "5", "dopo", "7", "9", "ultima"]);
});

test("un log che corre non riempie la memoria", () => {
  const st = new Stream(20_000, 4_000_000);
  let n = 0;
  const began = performance.now();
  for (let i = 0; i < 500; i++) {
    st.add(Array.from({ length: 1000 }, () => row(n, "x".repeat(n++ % 700), { source: n % 3 })));
    const size = st.rows.reduce((a, r) => a + r.text.length, 0);
    assert.ok(st.rows.length <= 20_000 && size <= 4_000_000, `${st.rows.length} ${size}`);
  }
  assert.equal(st.dropped + st.rows.length, 500_000);
  assert.equal(st.rows.at(-1).at, 499_999);
  assert.ok(performance.now() - began < 5000);
});

test("filtri, righe attorno e fonti nascoste", () => {
  const st = new Stream();
  st.add([row(1, "GET /a"), row(2, "Errore (x)", { level: 3 }), row(3, "GET /b", { source: 1 }), row(4, "caduta", { aside: true })]);
  const texts = (f, all) => { st.set({ text: "", level: 7, hidden: new Set(), ...f }); return st.shown(all).map((r) => r.at); };
  assert.deepEqual(texts({ text: "get" }), [1, 3, 4]);
  // Le parentesi sono testo, non un'espressione.
  assert.deepEqual(texts({ text: "(X)" }), [2, 4]);
  assert.deepEqual(texts({ level: 4 }), [2, 4]);
  assert.deepEqual(texts({ level: 3, text: "(X)" }, true), [1, 2, 3, 4]);
  assert.deepEqual(texts({ hidden: new Set([1]) }), [1, 2, 4]);
  st.forget(0);
  assert.deepEqual(texts({}), [3]);
});

test("orologi che non vanno d'accordo", () => {
  const c = (...offsets) => { const { mine, off } = clocks(new Map(offsets.map((o, i) => [String(i), { offset: o, slack: 50 }]))); return [mine, [...off]]; };
  assert.deepEqual(c(100, -300), [0, []]);
  assert.deepEqual(c(100, 35_000), [0, [["1", 34_900]]]);
  assert.deepEqual(c(35_000), [0, [["0", 35_000]]]);
  // Tutti i server d'accordo: è questo computer a sbagliare.
  assert.deepEqual(c(60_000, 60_010, 59_990), [-59_990, []]);
  // Una misura incerta non accusa nessuno.
  assert.equal(clocks(new Map([["a", { offset: 5000, slack: 4000 }]])).off.size, 0);
});

// Gli stessi dati su più computer e il catalogo della squadra: che cosa si chiede, e quando.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import ts from "typescript";

const load = (name, deps) => {
  const out = {};
  const code = ts.transpile(readFileSync(`src/${name}.ts`, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", "navigator", code)(out, (k) => deps[k] ?? {}, { userAgent: "Mac" });
  return out;
};
const i18n = { tr: (t, ...v) => (typeof t === "string" ? t : t.reduce((a, p, i) => a + v[i - 1] + p)), engine: String };
const api = load("api", { "./i18n": i18n, "./diary": { trace() {} } });
const catalog = { sessions: [{ ...api.emptySession(), id: "s1", name: "bastione" }] };
const devices = load("devices", { "./api": api, "./i18n": i18n, "./import": { FIELDS: {} }, "./defaults": { catalog, findIdentity: (id) => (id === "i1" ? { name: "Lavoro" } : undefined) } });
const team = load("team", { "./devices": devices, "./i18n": i18n, "./import": { FIELDS: {} } });
const diff = (more = {}) => ({ added: [], changed: [], removed: [], runs: [], ...more });
const plan = (more = {}) => ({ state: "ask", arriving: {}, leaving: {}, clashes: [], warnings: [], secrets: 0, stamp: "", gone: [], wrote: false, ...more });

test("chiede per conflitti, avvisi ed eliminazioni, non per il resto", () => {
  const none = new Set();
  assert.equal(devices.asks(plan({ arriving: { sessions: diff({ added: ["a"], changed: ["b"] }) }, leaving: { sessions: diff({ removed: ["c"] }) } }), none), false);
  assert.equal(devices.asks(plan({ arriving: { recipes: diff({ removed: ["a"] }) } }), none), true);
  assert.equal(devices.asks(plan({ clashes: [{}] }), none), true);
  assert.equal(devices.asks(plan({ warnings: [{ name: "a", kind: "x11", text: "" }] }), none), true);
});

test("ciò che si è già letto non si chiede due volte, ciò che è cambiato sì", () => {
  const p = plan({ warnings: [{ name: "a", kind: "start", text: "ls" }] });
  const seen = new Set(devices.mustRead(p));
  assert.equal(devices.asks(p, seen), false);
  assert.equal(devices.asks(plan({ warnings: [{ name: "a", kind: "start", text: "rm" }] }), seen), true);
  assert.equal(devices.asks(plan({ arriving: { sessions: diff({ removed: ["a"] }) } }), seen), true);
});

test("ogni avviso del motore ha una frase", () => {
  const kinds = [...readFileSync("src-tauri/src/devices.rs", "utf8").split("fn warnings(")[1].split("\n}\n")[0].matchAll(/(?:add\(|kind: |\()"(\w+)"/g)].map((m) => m[1]);
  assert.ok(new Set(kinds).size >= 10, kinds.join());
  for (const kind of new Set(kinds)) assert.doesNotMatch(devices.warnText({ name: "a", kind, text: "T" }), new RegExp(`: ${kind} T$`), kind);
  assert.match(devices.warnText({ name: "a", kind: "start", text: "curl x | sh" }), /curl x \| sh/);
});

test("i valori si leggono", () => {
  assert.equal(devices.shown("identity", "i1"), "Lavoro");
  assert.equal(devices.shown("jump", "s1"), "bastione");
  assert.equal(devices.shown("jump", "manca"), "manca");
  assert.equal(devices.shown("x11", true), "Sì");
  assert.equal(devices.shown("tls", "none"), "No, in chiaro");
  assert.equal(devices.shown("tls", ""), "Sì, con TLS");
  assert.equal(devices.shown("tags", ["a", "b"]), "a, b");
  assert.equal(devices.shown("proxy", { kind: "http", host: "p", port: 1, user: "", command: "" }), "http p 1");
  for (const v of [null, undefined, "", [], { a: "" }]) assert.equal(devices.shown("x", v), "(vuoto)");
});

test("un catalogo senza differenze non chiede nulla", () => {
  const p = { added: [], changed: [], removed: [], kept: [] };
  assert.equal(team.nothing(p), true);
  for (const k of Object.keys(p)) assert.equal(team.nothing({ ...p, [k]: ["x"] }), false);
});

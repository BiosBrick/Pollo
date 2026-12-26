// Proxy delle connessioni e delle cartelle, e consigli su chi non ha risposto.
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
const settings = { folders: {} };
const api = load("api", { "./i18n": i18n, "./diary": { trace() {} } });
const { proxyOf, tidyProxy, noProxy } = load("proxy", { "./api": api, "./defaults": load("defaults", { "./api": api, "./settings": { settings } }), "./i18n": i18n });
const of = (kind, more = {}) => ({ ...noProxy(), kind, ...more });

test("vale il proxy della connessione, poi quello della cartella più vicina", () => {
  settings.folders = { A: { proxy: of("http", { host: "p", port: 1 }) }, "A/B": { proxy: of("none") }, "A/B/z": { env: "dev" }, B: { jump: "x", proxy: of("http") } };
  const s = (folder, more = {}) => ({ ...api.emptySession(), folder, ...more });
  assert.equal(proxyOf(s("A")).host, "p");
  assert.equal(proxyOf(s("A/x/y")).host, "p");
  for (const no of [s(""), s("AB"), s("A/B/z"), s("A", { proxy: of("none") }), s("A", { jump: "x" }), s("B"), s("A", { protocol: "vnc" })]) assert.equal(proxyOf(no), null);
  assert.equal(proxyOf(s("A/B", { proxy: of("command", { command: "x" }) })).command, "x");
});

test("cambiando tipo non resta nulla di quello di prima", () => {
  const full = { kind: "socks5", host: " h ", port: 1, user: " u ", command: "rm" };
  assert.deepEqual(tidyProxy(full), { kind: "socks5", host: "h", port: 1, user: "u", command: "" });
  assert.deepEqual(tidyProxy({ ...full, kind: "command" }), of("command", { command: "rm" }));
  assert.deepEqual(tidyProxy({ ...full, kind: "" }), noProxy());
});

test("il consiglio riguarda chi non ha risposto davvero", () => {
  const hint = (t) => api.explain(t).split("\n")[1] ?? "";
  assert.match(hint("h:22: Il proxy p:1 non risponde: Connection refused"), /Il server non c'entra/);
  assert.match(hint("h:22: Il proxy risponde, ma non raggiunge il server: tempo scaduto"), /Il proxy funziona/);
  assert.equal(hint("h:22: Il comando del proxy non raggiunge il server: timed out"), "");
  assert.match(hint("h:22: No common key exchange algorithm"), /compatibilità/);
});

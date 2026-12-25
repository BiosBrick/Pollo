// S3, WebDAV e FTP nell'interfaccia: indirizzi incollati, porte, scelte e testi.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const load = (name, deps) => {
  const out = {};
  new Function("exports", "require", "navigator", ts.transpile(readFileSync(`src/${name}.ts`, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(out, (k) => deps[k] ?? {}, { userAgent: "" });
  return out;
};
const tr = (x, ...v) => (typeof x === "string" ? x : x.reduce((a, p, i) => a + v[i - 1] + p));
const api = load("api", { "./i18n": { tr, engine: String } });
const { address, emptySession, hasFiles, isPlace, isSsh, parsePlace, usualPort } = api;
const make = (over) => ({ ...emptySession(), id: over.protocol, host: "h.esempio.it", ...over });

test("un indirizzo incollato riempie i campi, senza la password", () => {
  const dav = parsePlace(" https://anna:segreta@cloud.esempio.it:8443/dav/file%20miei/?x=1 ", "webdav");
  assert.deepEqual(dav, { protocol: "webdav", tls: "", host: "cloud.esempio.it", port: 8443, base: "/dav/file miei", user: "anna" });
  assert.deepEqual(parsePlace("http://nas.lan/dav", "webdav"), { protocol: "webdav", tls: "none", host: "nas.lan", port: 80, base: "/dav" });
  assert.deepEqual(parsePlace("https://[::1]:9000/foto", "s3"), { protocol: "s3", tls: "", host: "::1", port: 9000, base: "/foto" });
  assert.equal(parsePlace("davs://cloud.esempio.it", "ssh").protocol, "webdav");
  // `ftp://` non dice "in chiaro": si prova sempre con TLS.
  assert.deepEqual([parsePlace("ftp://h/", "ssh"), parsePlace("ftps://h/", "ssh")].map((p) => [p.protocol, p.tls, p.port]), [["ftp", "", 21], ["ftp", "implicit", 990]]);
});

test("ciò che non è un indirizzo di file resta com'è", () => {
  for (const t of ["cloud.esempio.it", "https://", "https://h:99999/", "ssh://h", "javascript:x"]) assert.equal(parsePlace(t, "webdav"), null, t);
  assert.equal(parsePlace("https://h/", "ssh"), null);
  assert.equal(parsePlace("https://h/%E0%A4%A", "webdav").base, "/%E0%A4%A");
});

test("la porta solita segue la protezione", () => {
  assert.deepEqual([["ftp"], ["ftp", "implicit"], ["ftp", "none"], ["s3"], ["s3", "none"], ["webdav", "none"], ["ssh"]].map((a) => usualPort(...a)), [21, 990, 21, 443, 80, 80, 22]);
});

test("l'indirizzo mostrato non porta la chiave di accesso", () => {
  assert.equal(address(make({ protocol: "s3", port: 443, user: "AKIDESEMPIO", base: "foto/2027" })), "s3 h.esempio.it/foto/2027");
  assert.equal(address(make({ protocol: "webdav", port: 80, tls: "none", user: "anna", base: "/dav" })), "webdav anna@h.esempio.it/dav");
  assert.equal(address(make({ protocol: "ssh", port: 22, user: "anna" })), "anna@h.esempio.it");
});

test("i luoghi stanno nel gestore file, non tra i terminali", () => {
  const all = ["ssh", "telnet", "serial", "vnc", "rdp", "s3", "webdav", "ftp"].map((protocol) => make({ protocol }));
  assert.deepEqual(all.filter(isPlace).map((s) => s.id), ["s3", "webdav", "ftp"]);
  assert.deepEqual(all.filter(hasFiles).map((s) => s.id), ["ssh", "s3", "webdav", "ftp"]);
  assert.deepEqual(all.filter(isSsh).map((s) => s.id), ["ssh"]);
  const { choices } = load("sides", { "./api": api, "./i18n": { tr } });
  const listed = JSON.stringify(choices(all, []));
  assert.ok(["s3", "webdav", "ftp"].every((k) => listed.includes(`"${k}"`)) && !listed.includes('"vnc"'));
});

test("l'interfaccia e il motore parlano degli stessi luoghi", () => {
  const store = readFileSync("src-tauri/src/store.rs", "utf8");
  const [, list] = /fn is_place[\s\S]*?matches!\([^,]*,([^)]*)\)/.exec(store);
  assert.deepEqual([...list.matchAll(/"(\w+)"/g)].map((m) => m[1]).sort(), [...api.PLACES].sort());
  // Un certificato o una connessione in chiaro si accettano con il fuoco su Annulla.
  assert.match(readFileSync("src/main.ts", "utf8"), /danger: \["command", "certificate", "open"\]/);
});

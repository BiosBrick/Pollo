// Prove dell'editor dei file remoti: fine riga e rientri conservati, linguaggi,
// testi tradotti, file da 5 MB e caricamento solo quando serve.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import test from "node:test";
import ts from "typescript";

const real = createRequire(import.meta.url);
const cache = {};
/** Carica un modulo di src/ con le vere dipendenze npm; `i18n` risponde in italiano. */
function get(name) {
  if (cache[name]) return cache[name];
  const exports = (cache[name] = {});
  const js = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", js)(exports, (p) => (p === "./settings" ? { isLight: () => false } : p === "./i18n" ? { tr: (t) => t } : p.startsWith("./") ? get(p.slice(2)) : real(p)));
  return exports;
}
const { endings, indentOf, languageOf } = get("text-format");
const { setup, phrases } = get("code-text");
const state = (text, path = "/x.conf") => setup(text, path, [], [], () => {});
const back = ({ state, eol }) => state.doc.sliceString(0, state.doc.length, eol);

test("fine riga riconosciuti e conservati", () => {
  for (const [text, eol, mixed] of [["", "\n", false], ["a", "\n", false], ["a\nb\n", "\n", false], ["a\r\nb\r\n", "\r\n", false], ["a\rb", "\r", false], ["a\r\nb\n", "\n", true], ["a\rb\n", "\n", true]]) {
    assert.deepEqual(endings(text), { eol, mixed }, JSON.stringify(text));
    assert.equal(back(state(text)), text, JSON.stringify(text));
    // Una riga aggiunta in un punto non cambia le altre.
    const s = state(text);
    assert.equal(back({ ...s, state: s.state.update({ changes: { from: 0, insert: "z" } }).state }), `z${text}`);
  }
  const s = state("a\r\nb");
  const pasted = s.state.update(s.state.replaceSelection("uno\ndue\n")).state;
  assert.equal(back({ state: pasted, eol: s.eol }), "uno\r\ndue\r\na\r\nb");
});

test("rientro come nel file", () => {
  assert.equal(indentOf("a:\n  b: 1\n  c:\n    d: 1\n", "yaml"), "  ");
  assert.equal(indentOf("def f():\n    pass\n", "python"), "    ");
  assert.equal(indentOf("server {\n\tlisten 80;\n}\n", "nginx"), "\t");
  assert.equal(indentOf("a: 1\n", "yaml"), "  ");
  assert.equal(indentOf("a=1\n", "properties"), "\t");
});

test("linguaggi", () => {
  for (const [path, want, text = ""] of [
    ["/etc/nginx/sites-enabled/sito", "nginx"], ["/etc/nginx/nginx.conf.bak", "nginx"], ["/srv/docker-compose.yml", "yaml"], ["/srv/config.yaml.old", "yaml"],
    ["/srv/Dockerfile", "dockerfile"], ["/etc/systemd/system/a.service", "properties"], ["/etc/ssh/sshd_config", "properties"], ["/srv/.env", "properties"], ["/srv/.env.local", "properties"],
    ["/home/a/.bashrc", "shell"], ["/usr/local/bin/lavoro", "shell", "#!/bin/bash\n"], ["/usr/local/bin/lavoro", "python", "#!/usr/bin/env python3\n"],
    ["/srv/package.json", "json"], ["/srv/a.TS", "typescript"], ["/srv/leggimi", null], ["/srv/note.txt", null], ["/srv/a", "xml", "<?xml version='1.0'?>"], ["/srv/json", null],
  ]) assert.equal(languageOf(path, text), want, path);
});

test("ogni testo di CodeMirror è tradotto", () => {
  const known = phrases();
  for (const pack of ["search", "view", "commands"]) {
    const code = readFileSync(new URL(`../node_modules/@codemirror/${pack}/dist/index.js`, import.meta.url), "utf8");
    for (const [, text] of code.matchAll(/\bphrase\((?:view, |[a-z.]+, )?"([^"]+)"/g)) {
      assert.ok(text in known, `${pack}: ${text}`);
    }
  }
});

test("un file da 5 MB", () => {
  const line = "192.168.1.10 - - [10/Oct/2026:13:55:36 +0000] \"GET /pagina HTTP/1.1\" 200 2326\r\n";
  const text = line.repeat(Math.floor((5 * 1024 * 1024) / line.length));
  let at = performance.now();
  const s = state(text, "/var/log/access.log");
  const open = performance.now() - at;
  const saved = s.state.doc;
  at = performance.now();
  let now = s.state;
  for (let i = 0; i < 200; i++) {
    now = now.update({ changes: { from: (i * 26_000) % now.doc.length, insert: "x" } }).state;
    assert.ok(!now.doc.eq(saved));
  }
  const key = (performance.now() - at) / 200;
  assert.equal(back(s), text);
  assert.ok(open < 2000 && key < 16, `apertura ${open.toFixed()} ms, tasto ${key.toFixed(2)} ms`);
});

test("CodeMirror non si carica all'avvio", () => {
  for (const f of readdirSync(new URL("../src/", import.meta.url)).filter((n) => n.endsWith(".ts"))) {
    const code = readFileSync(new URL(`../src/${f}`, import.meta.url), "utf8");
    if (!["code.ts", "code-text.ts"].includes(f)) assert.doesNotMatch(code, /@codemirror|@lezer|from "\.\/code(-text)?"/, f);
  }
  assert.match(readFileSync(new URL("../src/files.ts", import.meta.url), "utf8"), /await import\("\.\/code"\)/);
});

// ---- salvataggio ----

/** L'editor vero con un server finto; `answers` risponde alle domande, nell'ordine. */
async function editing(server, answers) {
  const { EditorView: Real } = real("@codemirror/view");
  class EditorView {
    static scrollIntoView = Real.scrollIntoView;
    setState(s) { this.state = s; }
    dispatch(t) { this.state = this.state.update(t).state; }
    focus() {}
  }
  const h = (tag, props = {}, ...kids) => ({ tag, ...props, kids, textContent: kids.filter((k) => typeof k === "string").join(""), addEventListener() {} });
  const all = (x) => (x?.kids ? [x, ...x.kids.flatMap(all)] : []);
  const writes = [];
  const next = async () => answers.shift();
  const invoke = async (cmd, a) => {
    const root = cmd.startsWith("admin_");
    if (cmd.endsWith("read_text")) {
      if (server.secret && !root) throw "Permission denied: Permission denied";
      return { text: server[a.path], mark: `m:${server[a.path]}`, mode: 0o644, encoding: "utf-8" };
    }
    writes.push(root ? [a.path, a.base, "admin"] : [a.path, a.base]);
    if ((server.closed || server.secret) && !root) throw "Permission denied: Permission denied";
    const now = server[a.path];
    if (a.path === server.direct && !a.direct) return { state: "direct" };
    if (a.path === server.broken) throw "Disco pieno";
    if (a.base === "" ? now !== undefined : a.base !== `m:${now}`) return { state: a.base ? "changed" : "exists", mark: `m:${now}`, text: now };
    server[a.path] = a.text;
    return { state: "saved", mark: `m:${a.text}` };
  };
  const tr = (s, ...v) => (typeof s === "string" ? s : s.reduce((a, p, i) => a + v[i - 1] + p));
  const from = { connId: "c", live: true, session: { id: "s", env: server.env } };
  from.host = from;
  const admin = { badge: () => h("strong", { className: "admin-tag" }), denied: (e) => /permission denied/i.test(e), sure: async (s) => s.env !== "prod" || next() };
  const tab = { from, host: from, session: from.session, changed() {} };
  const deps = {
    "@tauri-apps/api/core": { invoke }, "@codemirror/view": { EditorView }, "./api": { isMac: false }, "./i18n": { tr }, "./past": {}, "./admin": admin, "./code-text": get("code-text"), "./text-format": get("text-format"),
    "./files": { askDirect: next, askName: next, clash: next, baseName: (p) => p.split("/").pop(), parent: () => "/e", join: (d, n) => `${d}/${n}` },
    "./terminal": { tabs: [from, tab], activate() {}, openFileTab: (_f, name, make) => { tab.name = name; tab.view = make(tab); } },
    "./ui": { h, icon: () => null, fail: () => {}, confirm: next },
  };
  const out = {};
  const js = ts.transpile(readFileSync(new URL("../src/code.ts", import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", js)(out, (p) => deps[p] ?? real(p));
  await out.openFile(from, "/e/a.conf", () => {});
  if (!tab.view) return { tab, writes };
  const parts = all(tab.view.el);
  return { tab, writes, root: () => !parts.find((x) => x.className === "admin-tag").hidden, title: () => parts.find((x) => x.className === "name").textContent, save: async () => { parts.find((x) => x.className === "primary").onclick(); await new Promise((ok) => setTimeout(ok, 5)); } };
}

test("\"Salva con un altro nome\" vale solo se il salvataggio riesce", async () => {
  for (const [what, extra, answers] of [["il nome esiste", {}, ["other", "b.conf", null]], ["errore", { broken: "/e/b.conf" }, ["other", "b.conf"]], ["consenso negato", { direct: "/e/b.conf" }, ["other", "b.conf", false]]]) {
    const server = { "/e/a.conf": "di A", ...(what === "il nome esiste" && { "/e/b.conf": "di B" }), ...extra };
    const e = await editing(server, answers);
    // Cambiato da un collega.
    server["/e/a.conf"] = "di un altro";
    await e.save();
    assert.deepEqual([e.tab.name, e.title()], ["a.conf", "/e/a.conf"], what);
    // Si salva ancora sull'originale, e il conflitto è sempre quello di prima.
    answers.push("");
    await e.save();
    assert.deepEqual(e.writes.at(-1), ["/e/a.conf", "m:di A"], what);
  }
  const server = { "/e/a.conf": "di A" };
  const e = await editing(server, ["other", "c.conf"]);
  server["/e/a.conf"] = "di un altro";
  await e.save();
  assert.deepEqual([e.tab.name, e.title(), server["/e/c.conf"], server["/e/a.conf"]], ["c.conf", "/e/c.conf", "di A", "di un altro"]);
  await e.save();
  assert.deepEqual(e.writes.at(-1), ["/e/c.conf", "m:di A"]);
});

test("come amministratore solo quando serve e con il sì della persona", async () => {
  const conf = { "/e/a.conf": "di A" };
  // Si legge ma non si scrive: la proposta arriva al salvataggio, il controllo dei conflitti resta quello.
  let answers = [false];
  let server = { ...conf, closed: true };
  let e = await editing(server, answers);
  assert.equal(e.root(), false);
  await e.save();
  assert.deepEqual([e.root(), e.writes], [false, [["/e/a.conf", "m:di A"]]]);
  answers.push(true);
  await e.save();
  assert.deepEqual([e.root(), e.writes.at(-1)], [true, ["/e/a.conf", "m:di A", "admin"]]);
  // Da qui in poi si salva così, senza altre domande.
  await e.save();
  assert.deepEqual([e.writes.length, e.writes.at(-1)[2]], [4, "admin"]);

  // Cambiato da un collega: non si sovrascrive nemmeno da amministratore.
  answers = [true, ""];
  server = { ...conf, closed: true };
  e = await editing(server, answers);
  server["/e/a.conf"] = "di un altro";
  await e.save();
  assert.deepEqual([server["/e/a.conf"], answers.length], ["di un altro", 0]);

  // Non si può nemmeno leggere.
  assert.equal((await editing({ ...conf, secret: true }, [false])).tab.view, undefined);
  assert.equal((await editing({ ...conf, secret: true }, [true])).root(), true);

  // In produzione un sì in più, a ogni salvataggio.
  answers = [true, false];
  e = await editing({ ...conf, closed: true, env: "prod" }, answers);
  await e.save();
  assert.deepEqual([answers.length, e.writes.length], [0, 1]);
  answers.push(true);
  await e.save();
  assert.deepEqual(e.writes.at(-1), ["/e/a.conf", "m:di A", "admin"]);
  assert.equal((await editing({ ...conf, secret: true, env: "prod" }, [true, false])).tab.view, undefined);
});

// Prove di impostazioni lette da un file e di "Importa tutto", senza finestra.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

/** Carica un modulo di src/: `fake` prende il posto di quelli che toccano la pagina. */
function load(name, engine, fake = {}) {
  const browser = { localStorage: {}, matchMedia: () => ({ matches: false }), dispatchEvent() {}, Event: class {}, window: globalThis };
  const cache = {};
  const get = (path) => {
    if (path === "@tauri-apps/api/core") return { invoke: async (cmd, args) => engine(cmd, args) ?? null };
    const id = path.replace("./", "");
    if (path in fake) return fake[path];
    if (cache[id]) return cache[id];
    const exports = (cache[id] = {});
    const js = ts.transpile(readFileSync(new URL(`../src/${id}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
    new Function("exports", "require", ...Object.keys(browser), js)(exports, get, ...Object.values(browser));
    return exports;
  };
  return get(`./${name}`);
}

test("delle impostazioni valgono solo le parti con la forma giusta", async () => {
  let saved;
  const s = load("settings", (cmd) => (cmd === "data_load" ? saved : null));
  const theme = { ...s.SCHEMES.notte.theme, background: "#ffffff" };
  delete theme.cursorAccent;
  const good = { name: "Mio", theme };
  saved = { scheme: "x", custom: { x: {}, y: null, z: { name: "a", theme: { ...theme, red: "url(x)" } }, mio: good }, keys: { a: "F5", b: 3 }, logFolders: ["Clienti", null], layouts: { a: 1, b: [] }, fontSize: 15, shell: null, ignota: 1 };
  await s.loadSettings();
  const { custom, keys, logFolders, layouts, fontSize, shell } = s.settings;
  assert.deepEqual({ custom, keys, logFolders, layouts, fontSize, shell }, { custom: { mio: good }, keys: { a: "F5" }, logFolders: ["Clienti"], layouts: { b: [] }, fontSize: 15, shell: null });
  assert.equal("ignota" in s.settings, false);
  assert.equal(s.terminalTheme().background, "#12181f");
  assert.deepEqual([s.lightTerminal(), s.lightTerminal("mio")], [false, true]);
  // Uno schema rovinato in memoria non deve impedire di sceglierne un altro.
  s.settings.custom = { x: {} };
  assert.equal(s.terminalTheme("x").background, "#12181f");
  saved = { custom: null, keys: [], logFolders: null, words: null, folders: "x", highlight: {} };
  await s.loadSettings();
  assert.deepEqual(s.settings, s.DEFAULT_SETTINGS);
});

/** "Importa tutto" con un motore finto: cosa si legge nella conferma e cosa succede dopo. */
async function importing(parts, after, refuses = false) {
  const calls = [];
  const errors = [];
  let shown = "";
  const settings = { language: "it", links: false };
  const nothing = async () => {};
  const { importAll } = load("backup", (cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === "import_preview") return parts;
    if (cmd === "links_enable" && refuses) throw "no";
  }, {
    "@tauri-apps/plugin-dialog": { open: async () => "/x.json" },
    "./i18n": { locale: "it", tr: (s, ...v) => (typeof s === "string" ? s : String.raw({ raw: s }, ...v)) },
    "./closing": {}, "./preferences": { applyLanguage: nothing }, "./recipes": { loadRecipes: nothing }, "./tape": { loadRecordings: nothing },
    "./sessions": { loadUsage: nothing, reload: nothing }, "./terminal": { applySettings() {} },
    "./settings": { settings, flushSettings: nothing, loadSettings: async () => { Object.assign(settings, after); } },
    "./ui": { confirm: async (_, message) => { shown = message; return true; }, toast() {}, fail: (e) => errors.push(e) },
  });
  await importAll();
  return { shown, settings, errors, links: calls.filter(([c]) => c === "links_enable").map(([, a]) => a.on) };
}
const diff = (d) => ({ added: [], changed: [], removed: [], runs: [], ...d });

test("prima di importare si leggono i comandi per intero", async () => {
  const long = `curl x; ${"a".repeat(3000)}`;
  const { shown } = await importing({ sessions: diff({ added: ["web"], runs: [{ name: "we\n\nb", kind: "start", command: long }, { name: "db", kind: "proxy", command: "nc %h" }, { name: "db", kind: "vars", command: "PROMPT_COMMAND=id" }] }) });
  assert.ok(shown.includes(`we b, sul server appena connessi:\n${long}`) && shown.includes("db, su questo computer per connettersi:\nnc %h"));
  assert.ok(shown.includes("db, variabili per la shell del server:\nPROMPT_COMMAND=id"));
});

test("ogni impostazione che cambia ha un nome leggibile", async () => {
  const keys = Object.keys(load("settings", () => null).DEFAULT_SETTINGS);
  for (const k of keys) {
    const { shown } = await importing({ settings: diff({ changed: [k] }) });
    assert.ok(!shown.includes(`: ${k}\n`), k);
  }
});

test("il sistema sa se i collegamenti ssh:// sono accesi", async () => {
  const parts = { settings: diff({ changed: ["links"] }) };
  assert.deepEqual((await importing(parts, { links: true })).links, [true]);
  assert.deepEqual((await importing(parts, { links: false })).links, []);
  const no = await importing(parts, { links: true }, true);
  assert.deepEqual([no.settings.links, no.errors], [false, ["no"]]);
});

test("importando si legge che cosa resta di questo computer", async () => {
  const { shown } = await importing({ settings: diff({ changed: ["theme"] }), sessions: diff({ changed: ["web"] }) });
  assert.match(shown, /cronologia dei comandi e durata di ciò che si conserva restano quelli di questo computer/);
  assert.match(shown, /non accende cronologia e registri e non spegne le versioni dei file, nemmeno per una sola connessione/);
  assert.match(shown, /cambia indirizzo, jump host o proxy/);
  assert.match(shown, /non si accendono inoltro dell'agent/);
});

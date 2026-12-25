// Cassaforte e gestori di password, dal lato della pagina: le domande, lo spostamento, ciò che resta in attesa.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import ts from "typescript";

const tick = () => new Promise((ok) => setTimeout(ok));
const i18n = { tr: (t, ...v) => (typeof t === "string" ? t : t.reduce((a, p, i) => a + v[i - 1] + p)), engine: String };

/** Carica un file con dipendenze finte. `engine`: risposte del motore; `answers`: ciò che la persona scrive nelle domande. */
function load(name, engine = {}, answers = [], more = {}) {
  const calls = [], asked = [], said = [], heard = new Map(), page = new EventTarget(), out = {};
  const deps = {
    "@tauri-apps/api/core": { invoke: async (cmd, args) => { calls.push([cmd, args]); return engine[cmd]?.(args); } },
    "@tauri-apps/api/event": { listen: async (e, f) => heard.set(e, f) },
    "./i18n": i18n,
    "./ui": { dialog: async (q) => { asked.push(q); return answers.shift() ?? null; }, confirm: async (...q) => { asked.push(q); return answers.shift() ?? false; }, toast: (t) => said.push(t), fail: (e) => said.push(`errore: ${e}`), h: () => ({}) },
    ...more,
  };
  const code = ts.transpile(readFileSync(`src/${name}.ts`, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", "window", "addEventListener", "dispatchEvent", code)(out, (k) => deps[k] ?? {}, globalThis, page.addEventListener.bind(page), page.dispatchEvent.bind(page));
  return { ...out, calls, asked, said, heard, page, did: (cmd) => calls.filter(([c]) => c === cmd).map(([, a]) => a) };
}

test("una domanda sola per tutti, finché la password è giusta", async () => {
  const s = load("secrets", { vault_state: () => ({ place: "vault", locked: true, minutes: 15, sleep: true }), vault_unlock: ({ password }) => { if (password !== "giusta") throw "sbagliata"; } }, [{ password: "no" }, { password: "giusta" }]);
  await s.startVault();
  s.heard.get("unlock")();
  s.heard.get("unlock")();
  assert.equal(await s.unlock(), true);
  assert.deepEqual(s.asked.map((q) => q.message).slice(1), ["sbagliata"]);
  assert.deepEqual([s.did("vault_unlock").length, s.did("vault_dismiss").length], [2, 0]);
  // "Non ora" sveglia chi aspetta; la volta dopo si chiede di nuovo.
  assert.equal(await s.unlock(), false);
  assert.equal(s.did("vault_dismiss").length, 1);
  await s.unlock();
  assert.equal(s.asked.length, 4);
});

test("usare l'app rimanda il blocco, senza chiamare il motore a ogni tasto", async () => {
  const state = { place: "keychain", locked: false, minutes: 15, sleep: true };
  const s = load("secrets", { vault_state: () => state });
  await s.startVault();
  s.touch(1e6);
  assert.equal(s.did("vault_touch").length, 0);
  s.heard.get("vault")({ payload: { ...state, place: "vault" } });
  for (const at of [1e6, 1e6 + 1, 1e6 + 9999, 1e6 + 10000]) s.touch(at);
  assert.equal(s.did("vault_touch").length, 2);
  s.heard.get("vault")({ payload: { ...state, place: "vault", locked: true } });
  s.touch(2e6);
  assert.equal(s.did("vault_touch").length, 2);
});

test("i testi dicono il posto vero", async () => {
  const s = load("secrets", { vault_state: () => ({ place: "vault", locked: false, minutes: 0, sleep: false }) });
  assert.equal(s.rememberLabel(), "Ricorda nel portachiavi");
  await s.loadVault();
  assert.equal(s.rememberLabel(), "Ricorda nella cassaforte");
  assert.match(s.savedNote(), /cassaforte/);
});

test("un comando con la cassaforte bloccata aspetta, e si salva dopo lo sblocco", async () => {
  const LOCKED = "La cassaforte è bloccata", vault = { locked: true }, saved = [];
  let broken = LOCKED;
  const r = load("remember", { history_add: ({ list }) => { if (broken) throw broken; saved.push(...list.map((x) => x.cmd)); } }, [], {
    "./secrets": { vault, isLocked: async () => vault.locked }, "./api": { label: () => "" }, "./tape": { mask: (acts) => ({ acts }) },
    "./settings": { settings: { history: true, historyAll: true, historyFolders: [], historyResult: true } },
  });
  const d = r.diaryOf({ id: "web", folder: "", history: "" }, true);
  for (const cmd of ["uno", "due"]) d.add({ cmd, at: 1 });
  await r.flushDiary();
  d.add({ cmd: "tre", at: 2 });
  await r.flushDiary();
  assert.deepEqual([saved, r.said, r.heldBack()], [[], [], 3]);
  [vault.locked, broken] = [false, ""];
  r.page.dispatchEvent(new Event("vault"));
  await tick();
  assert.deepEqual([saved, r.heldBack()], [["uno", "due", "tre"], 0]);
  // Un guasto vero invece si dice, una volta sola.
  broken = "Portachiavi: chiuso";
  for (let i = 0; i < 2; i++) { d.add({ cmd: "x", at: 3 }); await r.flushDiary(); }
  assert.deepEqual(r.said, ["errore: Portachiavi: chiuso"]);
});

// Avviso delle versioni nuove: si chiede una volta, e senza un sì non si chiede niente a nessuno.
// Che dal computer non parta nulla lo prova il motore, contro un server vero (src-tauri/src/update.rs).
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const read = (path) => readFileSync(path, "utf8").replace(/\r\n/g, "\n");
/** Il modulo con una pagina finta; `seen` è ciò che risponde il motore. */
function start(updates, seen, hidden = false) {
  const calls = [], toasts = [], settings = { updates };
  let saved = updates;
  globalThis.localStorage = {};
  globalThis.dispatchEvent = () => true;
  globalThis.document = { getElementById: () => ({ hidden }), body: { append() {} } };
  const h = (tag, props, ...kids) => ({ tag, ...props, kids: kids.flat().filter(Boolean) });
  const deps = {
    "@tauri-apps/api/core": { invoke: async (cmd, args) => { calls.push([cmd, args, saved]); return cmd === "update_look" ? seen : null; } },
    "./access": { reachable: () => [] },
    "./settings": { settings, flushSettings: async () => { saved = settings.updates; } },
    "./terminal": { applySettings() {} },
    "./ui": { h, icon: (n) => n, iconButton: (n, label, onclick) => ({ tag: "button", label, onclick }), fail: (e) => { throw e; }, toast: (...a) => toasts.push(a) },
    "./i18n": { locale: "it", tr: (t, ...v) => (typeof t === "string" ? t : t.reduce((a, p, i) => a + v[i - 1] + p)) },
  };
  const out = {};
  new Function("exports", "require", ts.transpile(read("src/updates.ts"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(out, (k) => deps[k] ?? {});
  let painted = 0;
  const card = () => out.updateCard(() => painted++);
  const press = (c, text) => c.kids.find((k) => k.tag === "button" && (k.label === text || k.kids?.includes(text))).onclick();
  return { ...out, calls, toasts, settings, card, press, painted: () => painted };
}
const NEWS = { at: 1.8e9, ok: true, news: { version: "0.2.0", notes: "Novità", link: "https://github.com/BiosBrick/Shellhen/releases/tag/v0.2.0", manager: "" } };
const settled = () => new Promise((r) => setTimeout(r));

test("finché non si risponde, e dopo un no, il motore non riceve richieste", async () => {
  const p = start("", NEWS);
  await p.lookForUpdates();
  assert.ok(p.card());
  p.press(p.card(), "No, grazie");
  await settled();
  await p.lookForUpdates();
  assert.deepEqual([p.calls, p.toasts, p.settings.updates, p.card(), p.updateState(), p.painted()], [[], [], "no", null, "", 1]);
});

test("con un sì la risposta è salvata prima di chiedere, e la domanda non torna", async () => {
  const p = start("", { at: 1.8e9, ok: true, news: null });
  p.press(p.card(), "Sì, avvisami");
  assert.equal(p.card(), null);
  await settled();
  assert.deepEqual(p.calls, [["update_look", undefined, "yes"]]);
  assert.match(p.updateState(), /^Hai l'ultima versione/);
});

test("la versione nuova si vede, si chiude, e quella dopo si vede di nuovo", async () => {
  const p = start("yes", structuredClone(NEWS));
  await p.lookForUpdates();
  p.press(p.card(), "Non ora");
  assert.equal(p.card(), null);
  assert.equal(p.updateNews().version, "0.2.0");
  localStorage.updateHidden = "0.1.9";
  assert.ok(p.card());
  // Sulla pagina iniziale basta la scheda; altrove un avviso, una volta per versione.
  assert.equal(p.toasts.length, 0);
  const away = start("yes", NEWS, true);
  await away.lookForUpdates();
  await away.lookForUpdates();
  assert.equal(away.toasts.length, 1);
});

test("se GitHub non risponde si dice, senza parlare di versioni", async () => {
  const p = start("yes", { at: 1.8e9, ok: false, news: null });
  await p.lookForUpdates();
  assert.match(p.updateState(), /^GitHub non ha risposto/);
  assert.equal(p.card(), null);
});

test("la risposta non si perde ripristinando le impostazioni e non arriva da un file", () => {
  const reset = read("src/preferences.ts").split("const reset = async")[1].split("applySettings();")[0];
  assert.equal(reset.match(/\bupdates\b/g).length, 2);
  assert.match(read("src-tauri/src/backup.rs"), /const OWN: [^;]*;?[^;]*"updates"/);
});

test("prima di scaricare il modello si dice che cosa aspettarsi da questo computer", async () => {
  let status;
  const out = {};
  const deps = { "@tauri-apps/api/core": { invoke: async () => status, Channel: class {} }, "@tauri-apps/api/event": { listen: async () => () => {} }, "./api": { bytes: (n) => `${n / 2 ** 30} GB` }, "./ui": { fail: (e) => { throw e; } }, "./i18n": { tr: (t, ...v) => (typeof t === "string" ? t : t.reduce((a, p, i) => a + v[i - 1] + p)) } };
  new Function("exports", "require", ts.transpile(read("src/ai.ts"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(out, (k) => deps[k] ?? {});
  const refresh = Object.values(out).find((f) => typeof f === "function" && /ai_status/.test(f.toString()));
  const say = async (s) => { status = { phase: "unsupported", have: 0, total: 1, why: "", memory: 0, slow: "", ...s }; await refresh(); return [out.unfit(), out.pace()]; };
  assert.match((await say({ why: "memory", memory: 4 * 2 ** 30 }))[0], /almeno 8 GB.*ne ha 4 GB/);
  assert.match((await say({ why: "cpu" }))[0], /AVX2/);
  assert.match((await say({ why: "engine" }))[0], /non contiene il motore/);
  assert.deepEqual([(await say({}))[1], /diversi minuti/.test((await say({ slow: "yes" }))[1]), /non ne vale la pena/.test((await say({ slow: "very" }))[1])], ["", true, true]);
});

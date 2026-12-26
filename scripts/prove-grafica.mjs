// Prove del controllo sulle finestre grafiche prima di connettersi.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const js = ts.transpile(readFileSync(new URL("../src/graphics.ts", import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
globalThis.devicePixelRatio = 1.5;
/** Il modulo con un motore finto: dice che cosa ha chiamato e che cosa ha mostrato. */
function load(state, answers = {}) {
  const seen = [];
  const deps = {
    "@tauri-apps/api/core": { invoke: async (cmd, args) => {
      seen.push(args ? [cmd, args] : cmd);
      if (answers[cmd] instanceof Error) throw answers[cmd].message;
      return cmd === "x11_status" ? { state, program: "VcXsrv", page: "https://esempio.it", ...answers.status } : null;
    } },
    "./i18n": { tr: (t, ...v) => (typeof t === "string" ? t : t.reduce((a, s, i) => a + v[i - 1] + s)) },
    "./ui": { toast: (t) => seen.push(`avviso: ${t}`), fail: (e) => seen.push(`errore: ${e}`), dialog: async (o) => { seen.push(o); return null; } },
  };
  const out = {};
  new Function("exports", "require", js)(out, (k) => deps[k]);
  return { ...out, seen };
}

test("se è tutto pronto non si dice nulla", async () => {
  const { prepareGraphics, seen } = load("ready");
  await prepareGraphics();
  assert.deepEqual(seen, ["x11_status"]);
});

test("se il programma c'è lo si avvia, con i punti per pollice dello schermo", async () => {
  const { prepareGraphics, seen } = load("installed");
  await prepareGraphics();
  assert.deepEqual(seen, ["x11_status", "avviso: Avvio VcXsrv per le finestre grafiche…", ["x11_start", { dpi: 144 }]]);
});

test("se manca lo si spiega in una frase, una volta sola", async () => {
  const { prepareGraphics, seen } = load("missing");
  await prepareGraphics();
  await prepareGraphics();
  assert.deepEqual(seen.map((x) => x.title ?? x), ["x11_status", "Finestre grafiche", "x11_status"]);
  assert.match(seen[1].message, /^[^.]*VcXsrv[^.]*\.$/);
  assert.equal(seen[1].cancel, "Connetti senza");
  // Su Linux non c'è una pagina da aprire: si dice solo che cosa installare.
  const linux = load("missing", { status: { program: "", page: "" } });
  await linux.prepareGraphics();
  assert.equal(linux.seen[1].ok, undefined);
  assert.match(linux.seen[1].message, /xwayland/);
});

test("un errore non impedisce di connettersi", async () => {
  for (const cmd of ["x11_status", "x11_start"]) {
    const { prepareGraphics, seen } = load("installed", { [cmd]: new Error("non parte") });
    await prepareGraphics();
    assert.equal(seen.at(-1), "errore: non parte");
  }
});

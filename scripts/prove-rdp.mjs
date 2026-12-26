// Tastiera, gesti e disegni del Desktop remoto.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const out = {};
new Function("exports", ts.transpile(readFileSync("src/rdp-keys.ts", "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(out);
const { guess, Keyboard, LAYOUTS, Sender, zones } = out;

/** Una tastiera di prova: `did` è ciò che è partito, senza i blocchi. */
function board({ chosen = "", layout = "00000410", unicode = true, mac = false } = {}) {
  const did = [];
  const k = new Keyboard((g) => { if (!g.locks) did.push(g === "release" ? g : g.text ?? `${g.key[1] ? "+" : "-"}${g.key[0].toString(16)}`); }, chosen, layout, unicode, mac);
  const held = new Set();
  const ev = (code, key, extra) => ({
    code, key, isComposing: false, keyCode: 0, ctrlKey: held.has("Control"), altKey: held.has("Alt"), metaKey: held.has("Meta"),
    getModifierState: (m) => m === "AltGraph" && held.has("AltGraph"), ...extra,
  });
  const mod = (key) => ["Control", "Alt", "Meta", "AltGraph"].includes(key);
  return {
    did, k,
    down: (code, key, extra) => { if (mod(key)) held.add(key); return k.down(ev(code, key, extra)); },
    up: (code, key) => { held.delete(key); k.up(ev(code, key)); },
    take: () => did.splice(0).join(" "),
  };
}

test("si scrive ciò che c'è sui tasti, qualunque tastiera abbia il server", () => {
  const b = board();
  for (const [code, key] of [["Semicolon", "ò"], ["BracketLeft", "è"], ["KeyA", "a"], ["Digit7", "/"]]) { b.down(code, key); b.up(code, key); }
  assert.equal(b.take(), "ò è a /");
  // Maiuscole: il server vede Maiusc, che serve per selezionare, e il carattere giusto.
  b.down("ShiftLeft", "Shift"); b.down("BracketLeft", "é"); b.up("BracketLeft", "é"); b.up("ShiftLeft", "Shift");
  assert.equal(b.take(), "+2a é -2a");
  // Ciò che non scrive resta un tasto.
  b.down("Enter", "Enter"); b.up("Enter", "Enter"); b.down("ArrowLeft", "ArrowLeft"); b.up("ArrowLeft", "ArrowLeft"); b.down("Space", " "); b.up("Space", " ");
  assert.equal(b.take(), "+1c -1c +e04b -e04b +39 -39");
});

test("AltGr e Opzione scelgono un carattere senza aprire i menu del server", () => {
  // Windows: AltGr arriva come Ctrl e Alt insieme.
  const w = board();
  w.down("ControlLeft", "Control"); w.down("AltRight", "AltGraph"); w.down("Semicolon", "@"); w.up("Semicolon", "@"); w.up("ControlLeft", "Control"); w.up("AltRight", "AltGraph");
  assert.equal(w.take(), "+1d -1d @");
  const m = board({ mac: true });
  m.down("AltLeft", "Alt"); m.down("Semicolon", "@"); m.up("Semicolon", "@"); m.up("AltLeft", "Alt");
  assert.equal(m.take(), "@");
});

test("Alt da solo, nelle scorciatoie e con il mouse arriva", () => {
  const b = board();
  b.down("AltLeft", "Alt"); b.up("AltLeft", "Alt");
  assert.equal(b.take(), "+38 -38");
  b.down("AltLeft", "Alt"); b.down("Tab", "Tab"); b.up("Tab", "Tab"); b.up("AltLeft", "Alt");
  assert.equal(b.take(), "+38 +f -f -38");
  b.down("AltLeft", "Alt"); b.down("KeyF", "f"); b.up("KeyF", "f"); b.up("AltLeft", "Alt");
  assert.equal(b.take(), "+38 +21 -21 -38");
  b.down("AltLeft", "Alt"); b.k.flush(); b.up("AltLeft", "Alt");
  assert.equal(b.take(), "+38 -38");
});

test("le scorciatoie seguono la lettera, non il posto", () => {
  const press = (layout, code, key) => {
    const b = board({ layout });
    b.down("ControlLeft", "Control"); b.down(code, key); b.up(code, key); b.up("ControlLeft", "Control");
    return b.take();
  };
  // Ctrl+Z con tastiera tedesca: la Z sta dove altrove c'è la Y.
  assert.equal(press("00000407", "KeyY", "z"), "+1d +15 -15 -1d");
  assert.equal(press("0000040c", "KeyQ", "a"), "+1d +10 -10 -1d");
  assert.equal(press("00000410", "KeyC", "c"), "+1d +2e -2e -1d");
  // Una lettera di un altro alfabeto: vale il posto.
  assert.equal(press("00000419", "KeyC", "с"), "+1d +2e -2e -1d");
});

test("accenti e ideogrammi li compone la pagina", () => {
  const b = board();
  for (const e of [{ key: "Dead" }, { key: "e", isComposing: true }, { key: "Process", keyCode: 229 }]) assert.equal(b.down("KeyE", e.key, e), false);
  assert.equal(b.take(), "");
  b.k.type("ê"); b.k.type("");
  assert.equal(b.take(), "ê");
});

test("con una tastiera scelta, o un server senza caratteri, partono solo i tasti", () => {
  for (const o of [{ chosen: "00000407", layout: "00000407" }, { unicode: false }]) {
    const b = board(o);
    assert.equal(b.down("BracketLeft", "Dead"), true);
    b.up("BracketLeft", "Dead"); b.down("AltRight", "AltGraph"); b.down("KeyQ", "@"); b.up("KeyQ", "@"); b.up("AltRight", "AltGraph");
    assert.equal(b.take(), "+1a -1a +e038 +10 -10 -e038");
    b.k.type("ê");
    assert.equal(b.take(), "");
  }
});

test("nessun tasto resta premuto", () => {
  // macOS non dice quando si lascia un tasto con Comando premuto.
  const m = board({ mac: true });
  m.down("ShiftLeft", "Shift"); m.down("MetaLeft", "Meta"); m.down("KeyR", "r"); m.up("MetaLeft", "Meta");
  assert.equal(m.take(), "+2a +e05b +13 -e05b -13");
  m.k.release(); m.up("ShiftLeft", "Shift");
  assert.equal(m.take(), "release");
  // Un tasto lasciato senza averlo visto premere non arriva.
  m.up("KeyA", "a");
  assert.equal(m.take(), "");
});

test("blocco numeri e maiuscole", () => {
  const locks = [];
  const state = (on) => ({ code: "Enter", key: "Enter", getModifierState: (m) => on.includes(m) });
  const k = new Keyboard((g) => { if (g.locks) locks.push(g.locks); }, "00000410", "00000410", true, false);
  k.sync(state(["CapsLock"])); k.sync(state(["CapsLock"])); k.sync(state(["NumLock"]));
  assert.deepEqual(locks, [[false, false, true], [false, true, false]]);
  locks.length = 0;
  // Con i caratteri le maiuscole sono già nel testo; sul Mac il tastierino scrive sempre numeri.
  new Keyboard((g) => { if (g.locks) locks.push(g.locks); }, "", "00000410", true, true).sync(state(["CapsLock"]));
  assert.deepEqual(locks, [[false, true, false]]);
});

test("disposizioni: numeri veri, senza doppioni, e una per ogni lingua", () => {
  for (const [id] of LAYOUTS) assert.match(id, /^[0-9a-f]{8}$/);
  for (const i of [0, 1, 2]) assert.equal(new Set(LAYOUTS.map((l) => l[i])).size, LAYOUTS.length);
  assert.deepEqual(["it-IT", "en-US", "en-GB", "de-CH", "fr-FR", "xx", ""].map(guess), ["00000410", "00000409", "00000809", "00000807", "0000040c", "00000409", "00000409"]);
});

test("mentre un invio è in corso di molti movimenti resta l'ultimo, e l'ordine non cambia", async () => {
  const sent = [];
  let free;
  const s = new Sender((l) => { sent.push(l); return new Promise((ok) => { free = ok; }); });
  s.add({ move: [0, 0] });
  for (let i = 1; i < 50; i++) s.add({ move: [i, i] });
  s.add({ button: [0, true] }); s.add({ move: [60, 60] }); s.add({ move: [61, 61] });
  free();
  await new Promise((ok) => setTimeout(ok));
  assert.deepEqual(sent, [[{ move: [0, 0] }], [{ move: [49, 49] }, { button: [0, true] }, { move: [61, 61] }]]);
  // Un invio che non riesce non ferma i prossimi.
  const bad = new Sender(() => Promise.reject(new Error("no")));
  bad.add("release");
  await new Promise((ok) => setTimeout(ok));
  assert.equal(bad.busy, false);
});

test("le zone si leggono come le scrive il motore", () => {
  const px = (n, v) => Array(n * 4).fill(v);
  const b = new Uint8Array([1, 2, 0, 5, 0, 6, 0, 2, 0, 1, 0, ...px(2, 7), 0, 1, 0, 0, 1, 0, 3, 0, ...px(3, 9)]);
  const all = [...zones(b.buffer)].map((z) => ({ ...z, pixels: [...z.pixels] }));
  assert.deepEqual(all, [{ x: 5, y: 6, w: 2, h: 1, pixels: px(2, 7) }, { x: 256, y: 0, w: 1, h: 3, pixels: px(3, 9) }]);
});

test("ogni disegno e ogni freccia si confermano, anche quando non si possono mostrare", async () => {
  const asked = [];
  let channel;
  const node = () => ({
    style: {}, classList: { toggle() {} }, clientWidth: 800, clientHeight: 600, addEventListener() {}, focus() {}, checkVisibility: () => false,
    getContext: () => ({ putImageData() {} }), toDataURL: () => "data:,",
  });
  const stubs = {
    "@tauri-apps/api/core": { Channel: class { constructor() { channel = this; } }, invoke: async (name, args) => { asked.push(args.action ?? name); } },
    "./api": { address: () => "pc", isMac: false, uid: () => "u" }, "./defaults": { jumpOf: () => null }, "./rdp-keys": out,
    "./ui": { fail() {}, toast() {}, h: node }, "./i18n": { engine: String, tr: String },
  };
  const page = {};
  // Come il browser: una misura che non torna è un errore.
  const Picture = class { constructor(d, w, h) { if (d.length !== w * h * 4) throw new RangeError("misura"); } };
  new Function("exports", "require", "ImageData", "ResizeObserver", "document", "navigator", ts.transpile(readFileSync("src/rdp.ts", "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(
    page, (n) => stubs[n] ?? {}, Picture, class { observe() {} disconnect() {} }, { body: {} }, { language: "it" });
  const view = page.rdpTab({ session: { keyboard: "" }, connect: async () => {}, changed() {} }, async () => {});
  view.start();
  await new Promise((ok) => setTimeout(ok));
  const arrow = (w, dots) => new Uint8Array([2, w, 0, w, 0, 0, 0, 0, 0, ...Array(dots * 4).fill(9)]).buffer;
  const shown = (m) => { asked.length = 0; try { channel.onmessage(m); } catch { /* conta la conferma */ } return asked.filter((a) => a === "shown").length; };
  assert.equal(shown(new Uint8Array([1, 0, 0]).buffer), 1);
  for (const m of [arrow(2, 4), arrow(200, 1), arrow(0, 0), arrow(2, 1), { cursor: "none" }]) assert.equal(shown(m), 1);
  for (const m of [{ size: [8, 8] }, { note: "x" }]) assert.equal(shown(m), 0);
});

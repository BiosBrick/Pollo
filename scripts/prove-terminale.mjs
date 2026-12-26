// Prove dei moduli dell'interfaccia che non hanno bisogno della finestra:
// schemi di colori, scorciatoie con tastiere diverse e appunti scritti dal server.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

/** Carica i moduli di src/ come se girassero su un certo sistema. */
function load(agent, saved = {}) {
  const store = {};
  const browser = {
    navigator: { userAgent: agent, language: "it" }, localStorage: store, document: { documentElement: {} },
    matchMedia: () => ({ matches: false }), addEventListener: () => {},
  };
  const cache = {};
  const get = (name) => {
    if (cache[name]) return cache[name];
    const exports = (cache[name] = {});
    const js = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 })
      // L'elenco dei file delle lingue lo prepara Vite.
      .replace(/import\.meta\.glob\(.*?\);/, '{ "./lingue/it.ts": require("./lingue/it") };');
    new Function("exports", "require", ...Object.keys(browser), js)(exports, (p) => (p.startsWith("./") ? get(p.slice(2)) : { invoke: async () => {} }), ...Object.values(browser));
    // Nell'app le impostazioni arrivano dal motore, prima del resto.
    if (name === "settings") Object.assign(exports.settings, { language: "it", ...saved });
    return exports;
  };
  return get;
}
const mac = load("Macintosh; Intel Mac OS X");
const win = load("Windows NT 10.0");
const linux = load("X11; Linux x86_64");

// ---- schemi ----

const { parseSchemes, contrast, hardToRead, COLORS } = mac("schemes");
const says = (pattern) => (e) => { assert.match(String(e), pattern); return true; };

const wt = {
  name: "Prova", background: "#101010", foreground: "#EEE", cursorColor: "#ff0000", selectionBackground: "#333333",
  black: "#000000", red: "#010000", green: "#020000", yellow: "#030000", blue: "#040000", purple: "#050000", cyan: "#060000", white: "#070000",
  brightBlack: "#080000", brightRed: "#090000", brightGreen: "#0a0000", brightYellow: "#0b0000", brightBlue: "#0c0000", brightPurple: "#0d0000", brightCyan: "#0e0000", brightWhite: "#0f0000",
};

test("Windows Terminal: schema singolo, elenco e file con commenti", () => {
  const [s] = parseSchemes(JSON.stringify(wt), "a.json");
  assert.equal(s.name, "Prova");
  assert.deepEqual(Object.keys(s.theme), [...COLORS]);
  assert.deepEqual([s.theme.foreground, s.theme.cursor, s.theme.magenta, s.theme.brightMagenta], ["#eeeeee", "#ff0000", "#050000", "#0d0000"]);
  const all = parseSchemes(`// impostazioni\n{ "url": "http://x/*no*/", /* due */ "schemes": [${JSON.stringify(wt)}, ${JSON.stringify({ ...wt, name: "a, ]" })},], }`, "settings.json");
  assert.deepEqual(all.map((x) => x.name), ["Prova", "a, ]"]);
});

test("cursore e selezione mancanti si ricavano dagli altri", () => {
  const { cursorColor, selectionBackground, name, ...rest } = wt;
  const [s] = parseSchemes(JSON.stringify(rest), "Il mio.json");
  assert.deepEqual([s.name, s.theme.cursor], ["Il mio", "#eeeeee"]);
  assert.match(s.theme.selectionBackground, /^#[\da-f]{6}$/);
});

const plist = (over = {}) => {
  const names = ["Background Color", "Foreground Color", "Cursor Color", "Selection Color", ...Array.from({ length: 16 }, (_, i) => `Ansi ${i} Color`)];
  return `<?xml version="1.0"?><plist version="1.0"><dict>${names.map((n) => `<key>${n}</key><dict><key>Alpha Component</key><real>1</real>
    <key>Blue Component</key><real>0</real><key>Color Space</key><string>${over.space ?? "sRGB"}</string>
    <key>Green Component</key><real>${n === over.bad ? "abc" : "0.5"}</real><key>Red Component</key><integer>1</integer></dict>`).join("")}</dict></plist>`;
};
test("iTerm2, anche in Display P3", () => {
  const [s] = parseSchemes(plist(), "Tramonto.itermcolors");
  assert.deepEqual([s.name, s.theme.background, s.theme.brightWhite], ["Tramonto", "#ff8000", "#ff8000"]);
  // Lo stesso arancio in P3 è più vivo di quanto lo schermo sRGB sappia dire.
  const [p] = parseSchemes(plist({ space: "P3" }), "x.itermcolors");
  assert.equal(p.theme.background.slice(0, 3), "#ff");
  assert.ok(parseInt(p.theme.background.slice(3, 5), 16) < 0x80);
});

const yaml = (extra = "") => `scheme: "Sabbia"\nauthor: "io"\n${"0123456789ABCDEF".split("").map((d) => `base0${d}: "${d.toLowerCase()}0${d.toLowerCase()}0${d.toLowerCase()}0" # ruolo`).join("\n")}\n${extra}`;
test("base16, vecchio e nuovo formato", () => {
  const [s] = parseSchemes(yaml(), "a.yaml");
  assert.deepEqual([s.name, s.theme.background, s.theme.foreground, s.theme.red, s.theme.blue, s.theme.brightWhite], ["Sabbia", "#000000", "#505050", "#808080", "#d0d0d0", "#707070"]);
  const nuovo = `system: "base16"\nname: Duna\npalette:\n${"0123456789ABCDEF".split("").map((d) => `  base0${d}: '#112233'`).join("\r\n")}`;
  assert.deepEqual([parseSchemes(nuovo, "a.yaml")[0].name, parseSchemes(nuovo, "a.yaml")[0].theme.cyan], ["Duna", "#112233"]);
});

test("un file con errori è rifiutato con un messaggio chiaro", () => {
  assert.throws(() => parseSchemes(JSON.stringify({ ...wt, purple: undefined }), "a.json"), says(/Prova.*purple/));
  assert.throws(() => parseSchemes(JSON.stringify({ ...wt, red: "rosso" }), "a.json"), says(/\(red\)/));
  assert.throws(() => parseSchemes(JSON.stringify({ ...wt, cursorColor: 5 }), "a.json"), says(/cursorColor/));
  assert.throws(() => parseSchemes(JSON.stringify({ schemes: [wt, { ...wt, name: "Rotto", cyan: "#12" }] }), "a.json"), says(/Rotto.*cyan/));
  assert.throws(() => parseSchemes("{ rotto", "a.json"), says(/danneggiato/));
  for (const t of ["[]", "[null]", "[3]"]) assert.throws(() => parseSchemes(t, "a.json"), says(/non ci sono schemi/));
  assert.throws(() => parseSchemes(plist({ bad: "Ansi 3 Color" }), "x.itermcolors"), says(/x.*Ansi 3 Color/));
  assert.throws(() => parseSchemes("<plist><dict/></plist>", "x.itermcolors"), says(/Background Color/));
  assert.throws(() => parseSchemes("bplist00…", "x.itermcolors"), says(/binario/));
  assert.throws(() => parseSchemes(yaml().replace(/base0D.*/, ""), "a.yaml"), says(/base0D/));
  assert.throws(() => parseSchemes(yaml().replace(/base08.*/, "base08: zzz"), "a.yaml"), says(/base08/));
  for (const t of ["", "ciao", "\0\x01"]) assert.throws(() => parseSchemes(t, "a.txt"), says(/non riconosciuto/));
});

test("avviso quando testo e sfondo si somigliano", () => {
  assert.equal(Math.round(contrast("#000000", "#ffffff")), 21);
  assert.equal(contrast("#123456", "#123456"), 1);
  assert.ok(hardToRead({ background: "#777777", foreground: "#888888" }));
  for (const s of Object.values(mac("settings").SCHEMES)) assert.ok(!hardToRead(s.theme), s.name);
});

test("colori della singola connessione", () => {
  const mio = { name: "Mio", theme: { background: "#010203" } };
  const s = load("Mac", { scheme: "bosco", custom: { x: mio } })("settings");
  assert.equal(s.terminalTheme("x").background, "#010203");
  assert.equal(s.terminalTheme("auto"), s.SCHEMES.notte.theme);
  // Schema eliminato, o un nome che esiste in ogni oggetto: vale quello generale.
  for (const id of ["", "sparito", "constructor"]) assert.equal(s.terminalTheme(id), s.SCHEMES.bosco.theme);
});

// ---- scorciatoie ----

const press = (key, code, mods = "", keyCode = 0, altGr = false) => ({
  key, code, keyCode, ctrlKey: mods.includes("C"), altKey: mods.includes("A"), shiftKey: mods.includes("S"), metaKey: mods.includes("M"),
  getModifierState: (m) => m === "AltGraph" && altGr,
});
const m = mac("shortcuts");
const w = win("shortcuts");

test("le scorciatoie originali restano quelle di prima", () => {
  const same = { k: "palette", n: "new", t: "local", o: "home", w: "close", d: "right", f: "find", j: "story" };
  for (const [k, id] of Object.entries(same)) {
    const code = `Key${k.toUpperCase()}`;
    assert.deepEqual(m.pressed(press(k, code, "M")), [id]);
    assert.deepEqual(w.pressed(press(k.toUpperCase(), code, "CS")), [id]);
  }
  assert.deepEqual(m.pressed(press("d", "KeyD", "MS")), ["down"]);
  assert.deepEqual(w.pressed(press("E", "KeyE", "CS")), ["down"]);
  assert.deepEqual(w.pressed(press("I", "KeyI", "CS")), ["settings"]);
  assert.deepEqual(m.pressed(press("ArrowUp", "ArrowUp", "M")), ["previous"]);
  assert.deepEqual(w.pressed(press("ArrowDown", "ArrowDown", "CS")), ["next"]);
  assert.deepEqual([m.shown("down"), m.shown("settings"), w.shown("down"), w.shown("palette")], ["⌘⇧D", "⌘,", "Ctrl+Shift+E", "Ctrl+Shift+K"]);
});

test("tastiera italiana", () => {
  assert.deepEqual(m.pressed(press("+", "BracketRight", "M")), ["bigger"]);
  assert.deepEqual(m.pressed(press("-", "Slash", "M")), ["smaller"]);
  assert.deepEqual(w.pressed(press("*", "BracketRight", "CS")), ["bigger"]);
  assert.deepEqual(w.pressed(press("_", "Slash", "CS")), ["smaller"]);
  assert.deepEqual(w.pressed(press("!", "Digit1", "CS")), ["tab:1"]);
  // @ e € si scrivono con AltGr, che su Windows arriva come Ctrl+Alt.
  assert.deepEqual(w.combos(press("@", "Semicolon", "CA", 192, true)), []);
});

test("tastiera tedesca", () => {
  // Z e Y scambiate: conta la lettera stampata, non la posizione.
  assert.deepEqual(m.combos(press("z", "KeyY", "M", 90)), ["Meta+z"]);
  assert.deepEqual(w.combos(press("Z", "KeyY", "CS", 90)), ["Ctrl+Shift+z"]);
  assert.deepEqual(m.pressed(press("+", "BracketRight", "M")), ["bigger"]);
  assert.deepEqual(w.pressed(press("*", "BracketRight", "CS")), ["bigger"]);
  assert.equal(m.combos(press("ö", "Semicolon", "M"))[0], "Meta+ö");
});

test("tastiera francese", () => {
  // La virgola sta dove gli americani hanno la M, le cifre vogliono Maiusc.
  assert.deepEqual(m.pressed(press(",", "KeyM", "M", 188)), ["settings"]);
  assert.deepEqual(m.pressed(press("&", "Digit1", "M")), ["tab:1"]);
  assert.deepEqual(m.pressed(press("à", "Digit0", "M")), ["normal"]);
  assert.deepEqual(w.pressed(press("1", "Digit1", "CS")), ["tab:1"]);
  assert.deepEqual(m.pressed(press("w", "KeyZ", "M", 87)), ["close"]);
  // Con Option il carattere cambia, la lettera del tasto no.
  assert.deepEqual(m.combos(press("æ", "KeyQ", "MA", 65)), ["Alt+Meta+a"]);
});

test("alfabeti senza lettere latine", () => {
  assert.deepEqual(m.pressed(press("в", "KeyD", "M")), ["right"]);
  assert.deepEqual(m.pressed(press("б", "Comma", "M")), ["settings"]);
});

test("un tasto senza azione arriva sempre al terminale", () => {
  for (const e of [press("a", "KeyA"), press("A", "KeyA", "S"), press("c", "KeyC", "C"), press("r", "KeyR", "C"), press("x", "KeyX", "A"), press("ArrowUp", "ArrowUp"), press("F5", "F5"), press("Enter", "Enter"), press("Dead", "Quote"), press("Shift", "ShiftLeft", "S")]) {
    for (const s of [m, w, linux("shortcuts")]) assert.deepEqual(s.pressed(e), [], e.key);
  }
  // Prima questi venivano presi lo stesso.
  assert.deepEqual(m.pressed(press("˜", "KeyN", "MA", 78)), []);
  assert.deepEqual(w.pressed(press("N", "KeyN", "CSA", 78)), []);
  // Ctrl+- serve ad annullare in bash.
  assert.deepEqual(w.pressed(press("-", "Minus", "C")), []);
});

test("tasti nuovi, conflitti e ritorno all'originale", () => {
  const get = load("Macintosh");
  const s = get("shortcuts");
  const { settings } = get("settings");
  settings.keys = s.assign("fleet", "Meta+d");
  assert.deepEqual([s.owners("Meta+d"), s.shown("fleet"), s.shown("right")], [["fleet"], "⌘D", ""]);
  settings.keys = s.assign("open:1", "Meta+d");
  assert.deepEqual([s.owners("Meta+d"), s.shown("fleet")], [["open:1"], ""]);
  // Ridando l'originale a "right", le eccezioni non servono più.
  settings.keys = s.assign("right", s.original("right"));
  assert.deepEqual([s.owners("Meta+d"), settings.keys.right], [["right"], undefined]);
  settings.keys = s.assign("palette", "");
  assert.deepEqual(s.pressed(press("k", "KeyK", "M")), []);
  settings.keys = s.assign("theme", "F5");
  assert.deepEqual(s.pressed(press("F5", "F5")), ["theme"]);
  assert.ok(!s.usable("a") && !s.usable("Shift+a") && !s.usable("Enter") && s.usable("F5") && s.usable("Ctrl+Alt+a"));
  assert.ok(s.reserved("Meta+c") && w.reserved("Ctrl+Shift+v") && !s.reserved("Meta+d"));
});

// ---- comodità ----

const { clipboardText, optionIsMeta } = mac("comfort");
const b64 = (t) => Buffer.from(t).toString("base64");

test("il server può solo scrivere negli appunti", () => {
  assert.equal(clipboardText(`c;${b64("perché ✓\ndue")}`), "perché ✓\ndue");
  assert.equal(clipboardText(`;${b64("tmux")}`), "tmux");
  for (const d of ["c;?", ";?", "c;", "c", "", "c;!!!", "c;a;b", `c;${"A".repeat(1_500_000)}`]) assert.equal(clipboardText(d), null, d.slice(0, 20));
});

test("Option come Meta, per lato", () => {
  const [l, r] = [new Set(["AltLeft"]), new Set(["AltRight"])];
  assert.deepEqual(["no", "left", "right", "both"].map((x) => [optionIsMeta(x, l), optionIsMeta(x, r)]), [[false, false], [true, false], [false, true], [true, true]]);
});

test("aggiornando non cambia nulla e gli appunti restano spenti", () => {
  const { settings } = load("Mac", { fontSize: 15 })("settings");
  const { optionMeta, rightClick, middleClick, bell, confirmPaste, serverClipboard, clipboardHosts, keys, custom, scheme } = settings;
  assert.deepEqual({ optionMeta, rightClick, middleClick, bell, confirmPaste, serverClipboard, clipboardHosts, keys, custom, scheme },
    { optionMeta: "no", rightClick: "menu", middleClick: "system", bell: "none", confirmPaste: false, serverClipboard: false, clipboardHosts: {}, keys: {}, custom: {}, scheme: "auto" });
});

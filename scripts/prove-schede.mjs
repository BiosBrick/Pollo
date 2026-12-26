// Prove di schede, finestra, cartella del terminale, evidenziazione e larghezza dei caratteri.
//   npm run prove:unita
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import ts from "typescript";

globalThis.window ??= globalThis;
const { Terminal } = (await import("@xterm/xterm")).default;
const unicode11 = (await import("@xterm/addon-unicode11")).default;

const load = (name, deps = {}) => {
  const out = {};
  const code = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", code)(out, (k) => deps[k] ?? {});
  return out;
};
const wait = (ms) => new Promise((ok) => setTimeout(ok, ms));
const write = (t, s) => new Promise((ok) => t.write(s, ok));

// ---- schede ----

const { leaves, readSaved, readShape, moved, cleanName } = load("layout");

test("le schede fissate restano a sinistra", () => {
  const [a, b, c, d] = ["a", "b", "c", "d"].map((n, i) => ({ n, pinned: i < 2 }));
  const names = (l) => l.map((x) => x.n).join("");
  assert.equal(names(moved([a, b, c, d], d, 0)), "abdc");
  assert.equal(names(moved([a, b, c, d], a, 3)), "bacd");
  assert.equal(names(moved([a, b, c, d], b, -1)), "bacd");
  assert.equal(names(moved([a, b, c, d], c, 99)), "abdc");
  const e = { n: "e", pinned: true };
  assert.equal(names(moved([a, b, c, d, e], e, 4)), "abecd");
});

test("schede salvate: formato vecchio, nuovo e rovinato", () => {
  assert.deepEqual(readSaved(["1", "2#File", "3#Server", "4#altro", ""]), [{ id: "1" }, { id: "2", kind: "File" }, { id: "3", kind: "Server" }, { id: "4" }]);
  const panes = { dir: "row", at: 0.3, a: null, b: { dir: "column", at: 0.5, a: null, b: null } };
  const list = [{ id: "1", name: "Web", pinned: true, panes }, { session: { host: "h" } }, { shell: { program: "", distro: "" } }];
  assert.deepEqual(readSaved(JSON.parse(JSON.stringify(list))), list);
  assert.deepEqual(readSaved([null, 3, {}, { id: 5 }, { session: {} }, { id: "x", name: 4, pinned: "sì", kind: "Boh", panes: "no" }]), [{ id: "x" }]);
  for (const v of [null, "x", {}, { 0: "a" }]) assert.deepEqual(readSaved(v), []);
  assert.equal(readShape({ dir: "row", at: 5 }).at, 0.9);
  assert.equal(readShape({ dir: "row", at: "x" }).at, 0.5);
  // Una forma senza fine non apre migliaia di pannelli.
  let deep = null;
  for (let i = 0; i < 500; i++) deep = { dir: "row", at: 0.5, a: null, b: deep };
  const count = (s) => (s ? count(s.a) + count(s.b) : 1);
  assert.equal(count(readShape(deep)), 16);
  // I lavori sul server, uno per pannello: un nome strano non arriva al server.
  assert.equal(leaves(panes), 3);
  assert.deepEqual(readSaved([{ id: "1", keep: ["sab-1", "", "s$(id)", 4] }]), [{ id: "1", keep: ["sab-1", "", "", ""] }]);
  assert.equal(cleanName("  due \n parole "), "due parole");
});

// ---- finestra ----

test("la finestra torna sul suo schermo, o su uno che c'è", () => {
  const { place } = load("place");
  const one = { x: 0, y: 0, w: 1440, h: 900 };
  const two = { x: -1920, y: -200, w: 1920, h: 1080 };
  const at = { x: -1800, y: -100, w: 1280, h: 800 };
  assert.deepEqual(place(at, [one, two]), at);
  assert.deepEqual(place(at, [one]), { x: 80, y: 50, w: 1280, h: 800 });
  assert.deepEqual(place({ x: 10, y: 10, w: 5000, h: 5000 }, [one]), { x: 10, y: 10, w: 1440, h: 900 });
  // Barra del titolo fuori, sopra o sotto: non si potrebbe più afferrare.
  for (const y of [-500, 880]) assert.equal(place({ ...at, x: 10, y }, [one]).y, 50);
  assert.equal(place({ ...at, x: 1400, y: 10 }, [one]).x, 80);
  for (const bad of [null, {}, { ...at, x: "1" }, { ...at, w: NaN }]) assert.equal(place(bad, [one]), null);
  assert.equal(place(at, []), null);
});

// ---- cartella del terminale ----

const folder = load("folder");

test("cartella annunciata dalla shell", () => {
  const { announced } = folder;
  assert.deepEqual(announced("file://Web/var/con%20spazio/perch%C3%A9"), { host: "web", path: "/var/con spazio/perché" });
  assert.deepEqual(announced("file:///tmp"), { host: "", path: "/tmp" });
  assert.deepEqual(announced("file://localhost/a;b"), { host: "", path: "/a;b" });
  assert.deepEqual(announced("file://h/100% vero"), { host: "h", path: "/100% vero" });
  assert.deepEqual(announced("kitty-shell-cwd://h/a%20b"), { host: "h", path: "/a%20b" });
  for (const d of ["", "/tmp", "http://h/x", "file://h", "file://h/a%0Arm", "file://h/a\x03b", `file://h/${"a".repeat(5000)}`]) assert.equal(announced(d), null, d.slice(0, 30));
});

const dir = realpathSync(mkdtempSync(join(tmpdir(), "shellhen-cartella-")));
process.on("exit", () => rmSync(dir, { recursive: true, force: true }));
const odd = ["con spazio", "l'apostrofo", 'due"virgolette', "perché è già", "$(touch cattivo)", "`touch cattivo`", "a\\", "x\\';touch cattivo;'", "-n", "漢字", "a;b&c|d", "50%", "!!"];
const has = (cmd) => process.platform !== "win32" && spawnSync(cmd, ["-c", "exit 0"]).status === 0;

test("tra virgolette anche per fish, con una funzione sola", () => {
  // In fish, tra apici, la barra rovesciata conta davanti a un apice o a un'altra barra.
  const read = (line) => {
    let [out, inside] = ["", false];
    for (let i = 0; i < line.length; i++) {
      if (line[i] === "'") inside = !inside;
      else if (line[i] === "\\" && (!inside || "'\\".includes(line[i + 1]))) out += line[++i];
      else {
        assert.ok(inside, `${line[i]} fuori dagli apici: ${line}`);
        out += line[i];
      }
    }
    assert.ok(!inside, line);
    return out;
  };
  for (const n of [...odd, "x'(touch cattivo)'", "\\'(id)\\'", "\\\\'"]) {
    const once = folder.quote(n);
    assert.equal(read(once), n);
    assert.equal(read(read(folder.quote(once))), n);
  }
  const src = new URL("../src/", import.meta.url);
  const copies = readdirSync(src).filter((f) => f.endsWith(".ts") && f !== "folder.ts" && readFileSync(new URL(f, src), "utf8").includes("'\\\\''"));
  assert.deepEqual(copies, [], "usare quote di folder.ts");
});

for (const [shell, args] of [["sh", []], ["bash", []], ["zsh", ["-f"]], ["fish", ["--no-config"]]]) {
  test(`${shell}: un nome qualunque apre solo quella cartella`, { skip: !has(shell) }, () => {
    for (const n of odd) {
      const path = join(dir, shell, n);
      mkdirSync(path, { recursive: true });
      const out = execFileSync(shell, [...args, "-c", `cd ${folder.quote(path)}\npwd`], { cwd: dir, encoding: "utf8" });
      assert.equal(out, `${path}\n`);
    }
    assert.throws(() => readFileSync(join(dir, "cattivo")), /ENOENT/);
  });
}

for (const [shell, args] of [["bash", ["--norc", "--noprofile", "-i"]], ["zsh", ["-f", "-i"]], ["fish", ["--no-config", "-i"]]]) {
  test(`${shell}: dopo la richiesta dice la cartella a ogni prompt`, { skip: !has(shell) }, () => {
    const path = join(dir, shell, "perché è già");
    mkdirSync(path, { recursive: true });
    const input = [folder.cwdScript(1), `cd ${folder.quote(path)}`, "false", "echo esito=$?$status", folder.cwdScript(1), "cd /", "exit 0", ""].join("\n");
    const r = spawnSync(shell, args, { cwd: dir, input, encoding: "utf8", env: { PATH: process.env.PATH, HOME: dir, HISTFILE: "/dev/null", TERM: "xterm-256color", LANG: "en_US.UTF-8" } });
    const said = [...r.stdout.matchAll(/\x1b\]7134;([^\x07]*)\x07/g), ...r.stderr.matchAll(/\x1b\]7134;([^\x07]*)\x07/g)].map((m) => m[1]);
    // Una volta sola per prompt, anche chiedendolo di nuovo.
    assert.deepEqual(said, [dir, path, path, path, path, "/"], r.stdout + r.stderr);
    assert.match(r.stdout, /esito=1/, "la funzione non deve nascondere l'esito dei comandi");
  });
}

// ---- evidenziazione ----

const { Marks, READY, readable, wordColors, cleanWords } = load("marks", { "./schemes": load("schemes") });
const { contrast } = load("schemes");
const found = (rule, text) => READY[rule].find(text).map(([a, b]) => text.slice(a, b));

test("regole pronte", () => {
  assert.deepEqual(found("error", "ERROR: login failed, 2 errors; terror mirror errored"), ["ERROR", "failed", "errors"]);
  assert.deepEqual(found("error", "errore: connection refused"), ["errore", "refused"]);
  assert.deepEqual(found("warning", "Warning: x, swarm warned WARN"), ["Warning", "WARN"]);
  assert.deepEqual(found("ip", "da 10.0.0.1 a 192.168.1.255:8080, 10.0.0.0/8 e 1.2.3.4."), ["10.0.0.1", "192.168.1.255:8080", "10.0.0.0/8", "1.2.3.4"]);
  assert.deepEqual(found("ip", "v1.2.3.4.5 256.1.1.1 1.2.3 12:34:56 aa:bb:cc:dd:ee:ff std::vector"), []);
  assert.deepEqual(found("ip", "fe80::1 ::1 2001:db8:0:0:0:0:0:1 [::1]"), ["fe80::1", "::1", "2001:db8:0:0:0:0:0:1", "::1"]);
  assert.deepEqual(found("date", "2027-01-02T03:04:05.678Z 2027-01-02 02/01/2027 Jan  2 03:04:05 [02/Jan/2027:03:04:05 03:04:05"),
    ["2027-01-02T03:04:05.678Z", "2027-01-02", "02/01/2027", "Jan  2 03:04:05", "02/Jan/2027:03:04:05", "03:04:05"]);
});

test("colori leggibili in ogni schema", () => {
  const { SCHEMES } = (() => {
    globalThis.matchMedia ??= () => ({ matches: false });
    return load("settings");
  })();
  for (const { name, theme } of Object.values(SCHEMES)) for (const c of ["yellow", "red", "green", "cyan", "blue", "magenta"]) {
    assert.ok(contrast(readable(theme[c], theme.background), theme.background) >= 4.5, `${name} ${c}`);
    const w = wordColors(theme, c);
    assert.ok(contrast(w.bg, w.fg) >= 4.5, `${name} ${c}`);
  }
  assert.ok(contrast(readable("#777777", "#777777"), "#777777") >= 4.5);
});

test("parole scritte a mano nel file delle impostazioni", () => {
  assert.deepEqual(cleanWords([null, 1, { text: "", color: "red" }, { text: "a", color: "boh" }, { text: "x".repeat(101), color: "red" }, { text: "ok", color: "red" }]), [{ text: "ok", color: "red" }]);
  assert.equal(cleanWords(Array(500).fill({ text: "a", color: "red" })).length, 100);
  assert.deepEqual(cleanWords("ciao"), []);
});

/** Terminale vero, con le decorazioni annotate al posto di quelle disegnate. */
function screen(rules, size = { cols: 40, rows: 10 }) {
  const term = new Terminal({ allowProposedApi: true, scrollback: 1000, ...size });
  const live = new Set();
  let made = 0;
  term.registerDecoration = (o) => {
    const d = { ...o, isDisposed: false };
    made++;
    o.marker.onDispose(() => { d.isDisposed = true; live.delete(d); });
    live.add(d);
    return d;
  };
  const marks = new Marks(term, () => ({ ready: [], words: [], theme: { background: "#000000", red: "#ff0000", yellow: "#ffff00" }, ...rules }));
  const text = () => [...live].map((d) => {
    const line = term.buffer.active.getLine(d.marker.line);
    return line.translateToString(false, d.x, d.x + d.width);
  }).sort();
  return { term, marks, text, made: () => made };
}

test("colora lo schermo senza cambiare il testo", async () => {
  const s = screen({ ready: ["error"], words: [{ text: "(web+1", color: "yellow" }, { text: "漢字", color: "yellow" }] });
  await write(s.term, "un error qui\r\n\x1b[32merror già verde\x1b[0m\r\nnodo (WEB+1) è 漢字.");
  await wait(200);
  // Quella già colorata dal programma resta com'è.
  assert.deepEqual(s.text(), ["(WEB+1", "error", "漢字"]);
  assert.equal(s.term.buffer.active.getLine(0).translateToString(true), "un error qui");
  // Una parola a cavallo di due righe diventa due pezzi.
  await write(s.term, "\r\n" + "-".repeat(38) + " error");
  await wait(200);
  assert.ok(s.text().includes("e") && s.text().includes("rror"), s.text().join());
  // Niente dentro un programma a tutto schermo, e tutto torna uscendo.
  await write(s.term, "\x1b[?1049herror");
  await wait(200);
  assert.deepEqual(s.text(), []);
  await write(s.term, "\x1b[?1049l");
  await wait(200);
  assert.ok(s.text().includes("漢字"));
  s.marks.dispose();
  assert.deepEqual(s.text(), []);
});

test("la parola scelta per una connessione vince su quella generale", async () => {
  const s = screen({ words: [{ text: "Disco", color: "red" }, { text: "disco", color: "yellow" }] });
  const seen = [];
  const add = s.term.registerDecoration;
  s.term.registerDecoration = (o) => { seen.push(o.backgroundColor); return add(o); };
  await write(s.term, "disco");
  await wait(200);
  assert.deepEqual(seen, ["#ff0000"]);
});

test("un output enorme si guarda solo dove si vede", async () => {
  const s = screen({ ready: ["error", "warning", "ip", "date"], words: [{ text: "disco", color: "red" }] }, { cols: 120, rows: 40 });
  const looks = [];
  const look = s.marks.look.bind(s.marks);
  s.marks.look = () => { const t = performance.now(); look(); looks.push(performance.now() - t); };
  const chunk = "2027-01-02 03:04:05 10.0.0.1 error sul disco, warning\r\n".repeat(20000);
  const start = performance.now();
  for (let i = 0; i < 20; i++) await write(s.term, chunk);
  const took = performance.now() - start;
  await wait(200);
  assert.ok(looks.length <= took / 120 + 2, `${looks.length} sguardi in ${took} ms`);
  assert.equal(s.text().length, 39 * 5);
  // Conta il valore tipico: su un computer occupato un singolo sguardo può aspettare.
  assert.ok(looks.sort((a, b) => a - b)[looks.length >> 1] < 60, `${looks}`);
});

test("nessuna riga fatta apposta blocca le regole", () => {
  const n = 100_000;
  const bad = ["a:", ":", "1.", "1", "0:", "error", "2027-01-02T", "/", "Jan ", " ", "::"].map((x) => x.repeat(n / x.length));
  for (const text of [...bad, ...bad.map((x) => `${x}!`)]) for (const k of Object.keys(READY)) {
    const t = performance.now();
    READY[k].find(text);
    assert.ok(performance.now() - t < 500, `${k}: ${text.slice(0, 10)}`);
  }
});

// ---- larghezza dei caratteri ----

test("pagina di prova: emoji, bandiere, accenti e ideogrammi allineati", async () => {
  const { useWidths } = load("unicode", { "@xterm/addon-unicode11": unicode11 });
  const term = new Terminal({ allowProposedApi: true, cols: 80, rows: 40 });
  useWidths(term);
  const rows = [["ciao", 4], ["perché", 6], ["perche\u0301", 6], ["漢字かな", 8], ["한국어", 6], ["ｆｕｌｌ", 8], ["😀", 2], ["🇮🇹", 2], ["🇮🇹🇫🇷", 4], ["❤️", 2], ["❤", 1], ["⚠️", 2], ["1️⃣", 2], ["👍🏽", 2],
    ["👨‍👩‍👧", 2], ["👩🏽‍💻", 2], ["🏳️‍🌈", 2], ["🏴󠁧󠁢󠁥󠁮󠁧󠁿", 2], ["🫠", 2], ["🫨", 2], ["✅", 2], ["→│└─", 4], ["\ue0b0", 1], ["กำ", 2], ["a\u200db", 2]];
  for (const [text, width] of rows) await write(term, `│${text}${" ".repeat(10 - width)}│\r\n`);
  rows.forEach(([text], y) => {
    const line = term.buffer.active.getLine(y);
    assert.equal(line.getCell(11).getChars(), "│", `${text}: ${line.translateToString(true)}`);
    assert.ok(line.translateToString(true).includes(text), text);
  });
  // Un'emoji che si allarga a fine riga passa intera alla successiva.
  await write(term, `\x1b[2J\x1b[H${"x".repeat(79)}❤️!`);
  assert.equal(term.buffer.active.getLine(1).translateToString(true), "❤️!");
});

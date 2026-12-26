// Prove della cronologia dei comandi dal lato della finestra: che cosa si conserva, e che cosa mai.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { createServer } from "vite";

// Quel poco di pagina che i moduli toccano quando vengono caricati.
const element = () => ({ style: {}, append() {}, appendChild: (x) => x, setAttribute() {}, remove() {}, matches: () => false, showPopover() {} });
const calls = [];
Object.assign(globalThis, {
  window: globalThis, self: globalThis, localStorage: { settings: JSON.stringify({ language: "it" }) },
  addEventListener() {}, removeEventListener() {}, dispatchEvent() {},
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  document: { documentElement: {}, body: element(), createElement: element, createElementNS: element, querySelectorAll: () => [], addEventListener() {} },
  __TAURI_INTERNALS__: {
    async invoke(cmd, args) {
      calls.push([cmd, args]);
      return null;
    },
  },
});
// Da Node 21 esiste già, con la lingua del computer: le prove leggono i testi in italiano.
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "node", platform: "", language: "it" }, configurable: true });
// Va caricato prima: così si accorge di non avere una finestra.
const { Terminal } = (await import("@xterm/xterm")).default;
const vite = await createServer({
  configFile: false, logLevel: "error", appType: "custom", cacheDir: join(tmpdir(), "shellhen-prove"),
  server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
const load = (f) => vite.ssrLoadModule(`/src/${f}.ts`);
const { Memory } = await load("story");
const { day, diaryOf, flushDiary, remembered } = await load("remember");
const { emptySession } = await load("api");
const { settings } = await load("settings");

const session = (over = {}) => ({ ...emptySession(), id: "s1", name: "web", folder: "Clienti/Acme", ...over });
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const saved = async () => { await flushDiary(); return calls.splice(0).filter(([c]) => c === "history_add").flatMap(([, a]) => a.list); };

/** Un terminale con una shell finta: `say` è ciò che risponde il server. */
function shell(s, able = false) {
  const term = new Terminal({ allowProposedApi: true, cols: 80, rows: 24 });
  const typed = [];
  const m = new Memory(term, () => "web", () => {}, (l) => typed.push(l));
  m.diary = () => diaryOf(s, able);
  const say = (t) => new Promise((r) => term.write(t, () => { m.heard(); r(); }));
  const run = async (cmd, out, prompt = "anna@web:~$ ") => {
    m.typed(cmd[0]);
    await say(cmd);
    m.typed("\r");
    await say(`\r\n${out}${prompt}`);
    await wait(220);
  };
  return { m, say, run, typed };
}

test("si conserva solo ciò che la persona ha scelto", () => {
  const s = session();
  assert.equal(settings.history, false);
  // Spenta di partenza, qualunque cosa dica la connessione.
  assert.equal(remembered(session({ history: "on" })), false);
  settings.history = true;
  assert.equal(remembered(s), true);
  assert.equal(remembered(session({ history: "off" })), false);
  settings.historyAll = false;
  assert.equal(remembered(s), false);
  assert.equal(remembered(session({ history: "on" })), true);
  settings.historyFolders = ["Clienti"];
  assert.equal(remembered(s), true);
  assert.equal(remembered(session({ folder: "Clienti2" })), false);
  settings.historyAll = true;
  // Terminali di questo computer e connessioni rapide restano fuori.
  assert.equal(remembered(null), false);
  assert.equal(remembered(session({ id: "" })), false);
});

test("un comando finito va in cronologia, con i segreti coperti", async () => {
  settings.history = true;
  const { say, run } = shell(session());
  await say("anna@web:~$ ");
  await run("mysql -u root -pghiro77volpe", "ERROR 1045\r\n");
  await run("ls -la", "a\r\nb\r\n");
  const list = await saved();
  assert.deepEqual(list.map((x) => x.cmd), ["mysql -u root -p‹segreto›", "ls -la"]);
  assert.deepEqual([list[1].server, list[1].name, list[1].code], ["s1", "web", undefined]);
  assert.ok(list[1].took >= 0 && list[1].at > 0);
  // Della risposta del server non si tiene nulla.
  assert.ok(!JSON.stringify(list).includes("ERROR"));
});

test("uno spazio davanti, o la cronologia spenta, vuol dire no", async () => {
  settings.history = true;
  const { say, run } = shell(session());
  await say("anna@web:~$ ");
  await run(" export CHIAVE=x", "");
  assert.deepEqual(await saved(), []);
  await run("id", "uid=1\r\n");
  settings.history = false;
  // Spenta mentre un comando aspettava di essere scritto: non si scrive più.
  assert.deepEqual(await saved(), []);
  await run("pwd", "/\r\n");
  assert.deepEqual(await saved(), []);
  settings.history = true;
});

test("funziona anche con la memoria dei comandi spenta, senza riempirla", async () => {
  settings.memory = false;
  const { m, say, run } = shell(session());
  await say("anna@web:~$ ");
  await run("uptime", "su da 3 giorni\r\n");
  assert.deepEqual((await saved()).map((x) => x.cmd), ["uptime"]);
  assert.equal(m.steps.length, 0);
  settings.memory = true;
});

test("una password chiesta senza mostrarla non viene letta", async () => {
  const { m, say, run } = shell(session());
  await say("anna@web:~$ ");
  m.typed("s");
  await say("sudo ls");
  m.typed("\r");
  await say("\r\n[sudo] password for anna: ");
  await wait(220);
  for (const c of "volpe99\r") m.typed(c);
  await say("\r\nfile\r\nanna@web:~$ ");
  await wait(220);
  await run("date", "oggi\r\n");
  assert.deepEqual((await saved()).map((x) => x.cmd), ["sudo ls", "date"]);
});

test("l'esito si chiede alla shell solo se la persona lo vuole", async () => {
  const off = shell(session(), true);
  await off.say("anna@web:~$ ");
  await wait(220);
  assert.equal(off.typed.length, 0);
  settings.historyResult = true;
  const unable = shell(session(), false);
  await unable.say("anna@web:~$ ");
  await wait(220);
  assert.equal(unable.typed.length, 0);
  const on = shell(session(), true);
  await on.say("anna@web:~$ ");
  await wait(220);
  assert.equal(on.typed.length, 1);
  await on.say("\x1b]7133;0;b;    1  \x07\r\nanna@web:~$ ");
  await on.run("false", "\x1b]7133;1;b;    2  false\x07");
  assert.deepEqual((await saved()).map((x) => [x.cmd, x.code]), [["false", 1]]);
  settings.historyResult = false;
});

/** Avvia Registra e fa l'eco della riga che chiede l'esito, `part` alla volta. */
async function recorded(prompt = "anna@web:~$ ") {
  const { m, say, typed } = shell(null);
  await say(prompt);
  m.record(true);
  const line = typed[0];
  const rows = Math.ceil((prompt.length + line.length) / 80);
  const wipe = `\r\n\x1b[${rows}A\r\x1b[J\x1b]7133;0;b;    7  comando di prima\x07`;
  return { m, say, line: line.slice(0, -1), wipe, prompt };
}

test("ciò che si scrive appena avviata la registrazione si legge dall'inizio", async () => {
  // Il primo tasto parte a eco ferma, a metà, a riga cancellata, e quando il prompt è già tornato.
  for (const at of [0, 1, 2, 3, 4]) {
    const { m, say, line, wipe, prompt } = await recorded();
    const pieces = [line.slice(0, 200), line.slice(200), wipe, prompt];
    for (const p of pieces.slice(0, at)) await say(p);
    m.typed("f");
    for (const p of pieces.slice(at)) await say(p);
    await say("false");
    for (const c of "alse\r") m.typed(c);
    await say("\r\nguasto\r\n\x1b]7133;1;b;    8  false\x07" + prompt);
    await wait(220);
    m.typed("i"); await say("id"); m.typed("\r");
    await say("\r\nuid=1\r\n\x1b]7133;0;b;    9  id\x07" + prompt);
    await wait(220);
    assert.deepEqual(m.stop().map((a) => [a.cmd, a.code, a.out]), [["false", 1, ["guasto"]], ["id", 0, ["uid=1"]]], `tasto al pezzo ${at}`);
  }
});

test("anche l'Invio può arrivare prima che la registrazione sia pronta", async () => {
  for (const at of [0, 1, 2, 3]) {
    const { m, say, line, wipe, prompt } = await recorded();
    const pieces = [line.slice(0, 200), line.slice(200), wipe, prompt];
    for (const p of pieces.slice(0, at)) await say(p);
    for (const c of "false\r") m.typed(c);
    for (const p of pieces.slice(at)) await say(p);
    await say("false\r\n\x1b]7133;1;b;    8  false\x07" + prompt);
    await wait(220);
    assert.deepEqual(m.stop().map((a) => [a.cmd, a.code]), [["false", 1]], `Invio al pezzo ${at}`);
  }
});

test("una shell che non dice l'esito non sposta i comandi dopo", async () => {
  const { m, say, line, prompt } = await recorded();
  await say(line);
  m.typed("i");
  await say(`\r\n\x1b[${Math.ceil((prompt.length + line.length + 1) / 80)}A\r\x1b[J${prompt}id`);
  m.typed("\r");
  await say("\r\nuid=1\r\nanna@web:/srv/dati$ ");
  await wait(220);
  m.typed("l"); await say("ls"); m.typed("\r");
  await say("\r\na\r\nanna@web:/srv/dati$ ");
  await wait(220);
  assert.deepEqual(m.stop().map((a) => [a.cmd, a.code, a.out]), [["id", undefined, ["uid=1"]], ["ls", undefined, ["a"]]]);
});

test("mentre si aspetta l'eco di un tasto il prompt non è libero", async () => {
  const { m, say } = shell(null);
  await say("anna@web:~$ ");
  assert.ok(m.idle());
  m.tape = [];
  m.typed("l");
  // Una riga aggiunta adesso finirebbe dopo la «l».
  assert.equal(m.idle(), false);
  await say("l");
  await say("\b \b");
  assert.ok(m.idle());
});

test("i giorni scelti comprendono tutto il giorno", () => {
  assert.equal(day(""), null);
  assert.equal(day("x"), null);
  assert.equal(day("2027-03-01", 1) - day("2027-03-01"), 86_400_000);
  assert.equal(new Date(day("2027-02-28", 1)).getDate(), 1);
});

test("i file di cronologia dei server non compaiono in nessun punto del programma", () => {
  const names = /\.(bash|zsh|sh|ash|python|mysql|psql)_history|\bHISTFILE\b|fish_history/;
  for (const dir of ["src", "src-tauri/src"]) {
    const root = new URL(`../${dir}/`, import.meta.url);
    for (const f of readdirSync(root, { recursive: true }).filter((x) => /\.(ts|rs|sh)$/.test(x))) assert.doesNotMatch(readFileSync(new URL(f, root), "utf8").split("#[cfg(test)]")[0], names, f);
  }
});

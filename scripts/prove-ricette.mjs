// Prove di ricette e registri automatici, senza finestra: `npm run prove:ricette`.
import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { createServer } from "vite";

// Quel poco di pagina che i moduli toccano quando vengono caricati.
const element = () => ({ style: {}, append() {}, appendChild: (x) => x, setAttribute() {}, remove() {}, matches: () => false, showPopover() {} });
const calls = [];
let broken = false;
Object.assign(globalThis, {
  window: globalThis, self: globalThis, localStorage: { settings: JSON.stringify({ language: "it" }) },
  addEventListener() {}, removeEventListener() {}, dispatchEvent() {},
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  document: { documentElement: {}, body: element(), createElement: element, createElementNS: element, querySelectorAll: () => [], addEventListener() {} },
  __TAURI_INTERNALS__: {
    async invoke(cmd, args) {
      if (cmd === "log_write" && broken) throw "disco pieno";
      calls.push([cmd, args]);
      return cmd === "log_start" ? "/tmp/registro.txt" : null;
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
const { exported, fill, imported, tidy, variables } = await load("recipe-format");
const { censor, mask, typedSecrets } = await load("tape");
const { Log, Reader, fileName, wanted } = await load("log");
const { emptySession } = await load("api");
const { settings } = await load("settings");


// ---- ricette ----

test("le ricette esistenti danno le stesse domande e lo stesso comando", () => {
  const command = "journalctl -u {{servizio}} -n {{ righe }} | grep {{servizio}} # {x} {{.Names}}";
  assert.deepEqual(variables(command).map((v) => [v.name, v.value, v.secret, v.empty]), [["servizio", "", false, false], ["righe", "", false, false], [".Names", "", false, false]]);
  assert.equal(fill(command, new Map([["servizio", "a$&b"], ["righe", "5"], [".Names", "n"]])), "journalctl -u a$&b -n 5 | grep a$&b # {x} n");
  assert.equal(tidy(command), command);
});

test("valori iniziali, scelte e password", () => {
  const [env, zone, flag, pw] = variables("x {{ambiente=staging}} {{zona=eu|us}} {{extra=|--force}} {{!password}} {{ambiente}}");
  assert.deepEqual([env.value, env.options, env.empty], ["staging", [], false]);
  assert.deepEqual([zone.value, zone.options], ["eu", ["eu", "us"]]);
  assert.deepEqual([flag.value, flag.options, flag.empty], ["", ["", "--force"], true]);
  assert.deepEqual([pw.name, pw.secret, pw.value], ["password", true, ""]);
  // Basta segnarla una volta perché sia una password ovunque.
  assert.deepEqual(variables("{{p=1}} {{!p}}").map((v) => [v.secret, v.value]), [[true, ""]]);
});

test("una password non si salva neanche come valore iniziale", () => {
  assert.equal(tidy("login {{!pw=hunter22}} {{a=b}}"), "login {{!pw}} {{a=b}}");
  assert.ok(!exported([{ id: "1", name: "n", command: "{{!pw=hunter22}}", run: true }]).includes("hunter22"));
});

test("esporta e importa: stesso contenuto, ma non parte da sola", () => {
  const one = { id: "1", name: "Log", group: "Web", note: "Ultime righe", command: "cd /srv\ntail -n {{n=20}} log", run: true };
  const text = exported([one]);
  assert.match(text, /"cd \/srv",\n/);
  const [back] = imported(text);
  assert.notEqual(back.id, one.id);
  assert.deepEqual({ ...back, id: "1" }, { ...one, run: false, fresh: true });
});

test("un file importato non può nascondere tasti o parti del comando", () => {
  const [r, ...rest] = imported(JSON.stringify({ shellhen: "recipes", version: 1, recipes: [
    { name: "a\nb", command: "ls\x1b[201~\x03\r\nrm \u202ex\u200b", run: true, fresh: false }, { name: "", command: "x" }, null, { name: "x", command: 3 }] }));
  assert.equal(rest.length, 0);
  assert.deepEqual([r.name, r.command, r.run, r.fresh], ["a b", "ls[201~\nrm x", false, true]);
  for (const bad of ["", "[]", "null", '{"shellhen":"recipes","version":1,"recipes":[]}', '{"shellhen":"recipes","version":2,"recipes":[{}]}']) assert.throws(() => imported(bad));
});

// ---- registri ----

const writer = (term) => (t) => new Promise((ok) => term.write(t, () => setTimeout(ok, 5)));

/** Terminale vero, senza finestra: raccoglie le righe consegnate. */
function screen() {
  const term = new Terminal({ cols: 40, rows: 6, scrollback: 1000, allowProposedApi: true });
  const lines = [];
  const reader = new Reader(term, (l) => lines.push(l));
  return { term, lines, reader, write: writer(term) };
}

test("righe pulite, corrette e intere", async () => {
  const s = screen();
  await s.write("$ lss\b \b\r\n\x1b[31mrosso\x1b[0m\r\n10%\r50%\r100%\r\n");
  assert.deepEqual(s.lines, ["$ ls", "rosso", "100%"]);
  await s.write(`${"x".repeat(100)}\r\n$ `);
  assert.deepEqual(s.lines.slice(3), ["x".repeat(100)]);
  s.reader.stop();
  assert.deepEqual(s.lines.slice(4), ["$"]);
});

test("nessuna riga persa con molto testo, anche oltre lo storico", async () => {
  const s = screen();
  await s.write(Array.from({ length: 20000 }, (_, i) => `riga ${i}\r\n`).join(""));
  assert.equal(s.lines.length, 20000);
  assert.ok(s.lines.every((l, i) => l === `riga ${i}`));
  const long = screen();
  const text = Array.from({ length: 30000 }, (_, i) => String(i)).join("-");
  await long.write(text);
  long.reader.stop();
  assert.equal(long.lines.join(""), text);
});

test("i programmi a tutto schermo non riempiono il registro", async () => {
  const s = screen();
  await s.write("$ vim a\r\n\x1b[?1049h\x1b[H\x1b[2J");
  for (let i = 0; i < 50; i++) await s.write(`\x1b[Htesto ${i}\r\naltro\r\nancora\r\n`);
  await s.write("\x1b[2J\x1b[?1049l$ ls\r\nfile\r\n");
  assert.deepEqual(s.lines, ["$ vim a", "[programma a tutto schermo: il contenuto non viene registrato]", "$ ls", "file"]);
});

test("un programma che ridisegna senza schermo alternativo si scrive una volta", async () => {
  const s = screen();
  await s.write("$ top\r\n\x1b[H\x1b[J");
  for (let i = 0; i < 50; i++) await s.write(`\x1b[Hcarico ${i}\x1b[K\r\nprocessi\x1b[K\r\nfine\x1b[K`);
  await s.write("\r\n$ ls\r\nfile\r\n");
  assert.deepEqual(s.lines, ["$ top", "carico 0", "processi", "fine", "$ ls", "file"]);
});

test("dopo clear, reset e Pulisci si continua senza buchi né doppioni", async () => {
  const s = screen();
  await s.write("uno\r\ndue\r\n$ clear\r\n\x1b[H\x1b[2J\x1b[3Jtre\r\n");
  await s.write("\x1b[H\x1b[Jquattro\r\n\x1bccinque\r\n");
  s.term.clear();
  await s.write("sei\r\n");
  // Il completamento di zsh scrive sotto il prompt e poi torna su.
  await s.write("$ cd /v\r\n\x1b[Jvar  vol\x1b[A\r$ cd /v");
  await s.write("ar\x1b[J\r\n");
  assert.deepEqual(s.lines, ["uno", "due", "$ clear", "tre", "quattro", "cinque", "sei", "$ cd /var"]);
});

test("cambiare misura alla finestra non ripete né perde righe", async () => {
  const s = screen();
  await s.write(`${"a".repeat(60)}\r\nb\r\n`);
  s.term.resize(20, 4);
  await s.write("c\r\n");
  s.term.resize(80, 10);
  await s.write("d\r\n");
  assert.deepEqual(s.lines, ["a".repeat(60), "b", "c", "d"]);
});

test("i segreti riconosciuti sono coperti, anche quando ricompaiono", () => {
  const hide = censor();
  const covers = (line, secret) => assert.ok(!hide(line).includes(secret), line);
  covers("$ export DB_PASSWORD=Hunter22x", "Hunter22x");
  covers("connesso con Hunter22x", "Hunter22x");
  covers("$ mysql -u root -pSegret0", "Segret0");
  covers("[sudo] password for joe: due parole", "due");
  covers("Password: abc", "abc");
  covers("curl -H 'Authorization: Bearer abcdefgh12345'", "abcdefgh12345");
  assert.equal(hide("token: richiesto"), "token: ‹segreto›");
  assert.equal(hide("campo richiesto"), "campo richiesto");
  assert.equal(hide("Failed password for root from ::1 port 22 ssh2"), "Failed password for root from ::1 port 22 ssh2");
  const key = ["-----BEGIN OPENSSH PRIVATE KEY-----", "b3BlbnNzaC1rZXk=", "AAAA+/x", "-----END OPENSSH PRIVATE KEY-----", "$ ls"].map(hide);
  assert.ok(!/b3Blb|AAAA/.test(key.join()));
  assert.equal(key[4], "$ ls");
  // Anche con qualcosa davanti a ogni riga: cat -n, grep -n, grep su più file, un diff.
  const body = ["-----BEGIN OPENSSH PRIVATE KEY-----", ...Array(9).fill("b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ"), "AAAA+/x=", "-----END OPENSSH PRIVATE KEY-----"];
  for (const mark of [(i) => `${String(i + 1).padStart(6)}\t`, (i) => `${i + 1}:`, (i) => `/root/.ssh/id_1${i ? "-" : ":"}${i + 1}${i ? "-" : ":"}`, () => "-", () => "+ ", () => "web.a (1) | "]) {
    const shown = [...body.map((l, i) => mark(i) + l), "root@web:~# uptime"].map(hide);
    assert.ok(!/b3Blb|AAAA/.test(shown.join()), mark(1));
    assert.equal(shown.at(-1), "root@web:~# uptime");
  }
  // Una chiave interrotta non deve nascondere il resto.
  hide("-----BEGIN PRIVATE KEY-----");
  assert.equal(hide("root@web:~# uptime"), "root@web:~# uptime");
});

test("la password data a una ricetta è coperta ovunque", () => {
  typedSecrets.add("a+b").add("e");
  assert.equal(censor()("login xa+bx e"), "login x‹segreto›x ‹segreto›");
  const { acts, hidden } = mask([{ cmd: "login a+b", out: ["ok a+b"], at: 0, keep: true }]);
  assert.ok(!JSON.stringify(acts).includes("a+b") && hidden === 1);
  typedSecrets.clear();
});

test("una riga fatta apposta non blocca l'app", () => {
  const hide = censor();
  const start = performance.now();
  for (const c of ["-", "a-", "password", "--password", "x ", "mysql "]) hide(c.repeat(8000 / c.length));
  assert.ok(performance.now() - start < 1500, `${performance.now() - start} ms`);
});

test("spenti di base; decide la connessione, poi la cartella", () => {
  const s = { ...emptySession(), folder: "Clienti/Acme" };
  assert.deepEqual([s.log, settings.logFolders, wanted(s)], ["", [], false]);
  // Le connessioni salvate dalle versioni precedenti non hanno la voce.
  assert.equal(wanted({ ...s, log: undefined }), false);
  settings.logFolders = ["Clienti"];
  assert.deepEqual([wanted(s), wanted({ ...s, log: "off" }), wanted({ ...s, folder: "Clienti2" })], [true, false, false]);
  settings.logFolders = [];
  assert.equal(wanted({ ...s, log: "on" }), true);
});

test("nome del file", () => {
  const s = { ...emptySession(), name: "web", host: "h", user: "u", folder: "F" };
  const at = new Date(2027, 0, 2, 3, 4, 5);
  assert.equal(fileName("", s, at), "web 2027-01-02 03.04.05");
  assert.equal(fileName("{date}_{user}@{host} {altro}", s, at), "2027-01-02_u@h {altro}");
});

test("dal terminale al file, con orario; un errore ferma il registro", async () => {
  const term = new Terminal({ cols: 60, rows: 6, allowProposedApi: true });
  const write = writer(term);
  const s = { ...emptySession(), name: "web", host: "h", user: "u", log: "on" };
  let stopped = 0;
  const log = await Log.start(term, s, () => stopped++);
  assert.match(calls[0][1].head, /^# web, ssh u@h, \d{4}-/);
  await write("$ TOKEN=abc123xyz ./x\r\n eval '__shn(){ :; }'\r\nok\r\nfine");
  await log.end();
  const text = calls.filter(([c]) => c === "log_write").map(([, a]) => a.text).join("");
  assert.match(text, /^\S+ \d\d:\d\d:\d\d  \$ TOKEN=‹segreto› \.\/x\n\S+ \S+  ok\n\S+ \S+  fine\n$/);
  assert.equal(calls.at(-1)[0], "log_stop");
  const bad = await Log.start(term, s, () => stopped++);
  broken = true;
  await write("x\r\n");
  assert.deepEqual([bad.broken, stopped], [true, 1]);
});

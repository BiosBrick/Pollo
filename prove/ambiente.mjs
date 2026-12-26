// Ambiente delle prove: un sshd temporaneo, l'interfaccia servita da Vite e l'app
// con il driver, tutti su 127.0.0.1 e con una cartella personale usa e getta.
import { execFileSync, spawn } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer, connect } from "node:net";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { setTimeout as wait } from "node:timers/promises";

const root = join(import.meta.dirname, "..");
export const FOTO = join(root, "prove/schermate");
const VITE = 1421;
const ELEMENT = "element-6066-11e4-a52e-4f735466cecf";
export const mac = process.platform === "darwin";
export const KEYS = { enter: "\uE007", tab: "\uE004", esc: "\uE00C", down: "\uE015", space: "\uE00D", shift: "\uE008", ctrl: "\uE009", meta: "\uE03D", f5: "\uE035" };

const freePort = () => new Promise((ok, no) => {
  const s = createServer().once("error", no).listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => ok(port)); });
});
const open = (port) => new Promise((ok) => {
  const s = connect(port, "127.0.0.1", () => { s.destroy(); ok(true); }).once("error", () => ok(false));
});

/** Un processo e tutti quelli nati da lui: una sessione di sshd è a capo di un gruppo suo. */
function family(pid) {
  let children = "";
  try { children = execFileSync("pgrep", ["-P", String(pid)], { encoding: "utf8" }); } catch { /* nessuno */ }
  return [pid, ...children.split("\n").filter(Boolean).flatMap((p) => family(+p))];
}
const kill = (pids) => { for (const p of pids) try { process.kill(p, "SIGKILL"); } catch { /* già finito */ } };

/** Ripete finché `test` non dà un valore vero; gli errori valgono "non ancora". */
export async function until(what, test, seconds = 20) {
  const end = Date.now() + seconds * 1000;
  let last;
  while (Date.now() < end) {
    try {
      const v = await test();
      if (v) return v;
    } catch (e) { last = e; }
    await wait(100);
  }
  throw new Error(`Tempo scaduto: ${what}${last ? ` (${last.message})` : ""}`);
}

/** Cartella personale usa e getta, e processi che finiscono insieme a lei. */
export function temporary(name) {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), name)));
  const children = [];
  // Ogni processo è a capo del proprio gruppo: alla fine si ferma con i suoi figli.
  const run = (name, cmd, args, env = process.env) => {
    const p = spawn(cmd, args, { cwd: root, env, detached: true, stdio: ["ignore", "pipe", "pipe"] });
    p.log = "";
    for (const s of [p.stdout, p.stderr]) s.on("data", (d) => { p.log = (p.log + d).slice(-20000); });
    p.on("error", (e) => { p.log += e; });
    p.label = name;
    children.push(p);
    return p;
  };
  const stop = () => {
    for (const p of children) if (p.pid && p.exitCode === null) kill([...family(p.pid), -p.pid]);
    rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
  };
  process.once("exit", stop);
  for (const s of ["SIGINT", "SIGTERM", "SIGHUP"]) process.once(s, () => process.exit(1));
  const home = join(dir, "casa");
  const remote = join(dir, "remoto");
  mkdirSync(join(home, ".ssh"), { recursive: true, mode: 0o700 });
  mkdirSync(remote);
  const env = {
    PATH: process.env.PATH, USER: userInfo().username, LANG: "it_IT.UTF-8", TMPDIR: dir, SHELL: "/bin/sh",
    HOME: home, CFFIXED_USER_HOME: home, XDG_RUNTIME_DIR: process.env.XDG_RUNTIME_DIR ?? dir,
    DISPLAY: process.env.DISPLAY ?? "", ...(process.env.XAUTHORITY && { XAUTHORITY: process.env.XAUTHORITY }),
    ...(process.env.DBUS_SESSION_BUS_ADDRESS && { DBUS_SESSION_BUS_ADDRESS: process.env.DBUS_SESSION_BUS_ADDRESS }),
  };
  return { dir, home, remote, env, run, stop, logs: () => children.map((p) => `--- ${p.label}\n${p.log}`).join("\n") };
}

export async function start() {
  const { dir, home, remote, env, run, stop, logs } = temporary("shellhen-prove-");
  try {
    const ssh = await startSshd(dir, home, remote, run);

    if (await open(VITE)) throw new Error(`La porta ${VITE} è già in uso`);
    run("vite", process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", String(VITE)]);
    await until("interfaccia servita da Vite", () => open(VITE));

    const port = await freePort();
    const app = run("app", join(root, "src-tauri/target/debug/shellhen"), [], { ...env, TAURI_WEBDRIVER_PORT: String(port) });
    const page = await openPage(port, app);
    return { dir, home, remote, ssh, page, stop, logs };
  } catch (e) {
    console.error(logs());
    stop();
    throw e;
  }
}

/** `program`: ciò che risponde a chi apre un terminale. */
export async function startSshd(dir, home, remote, run, program = "/bin/sh -i") {
  const key = (f) => execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", f]);
  key(join(dir, "host"));
  key(join(home, ".ssh/id_ed25519"));
  copyFileSync(join(home, ".ssh/id_ed25519.pub"), join(dir, "authorized"));
  const sftp = ["/usr/lib/openssh/sftp-server", "/usr/libexec/sftp-server", "/usr/libexec/openssh/sftp-server"].find((f) => existsSync(f));
  if (!sftp) throw new Error("sftp-server non trovato: installa openssh-server");
  // Una shell senza le impostazioni di chi lancia le prove, chiusa nella cartella temporanea.
  const shell = join(dir, "shell");
  writeFileSync(shell, `#!/bin/sh\ncd '${remote}'\nexport HOME='${remote}' PS1='prova$ ' HISTFILE=/dev/null\nunset ENV\ncase "$SSH_ORIGINAL_COMMAND" in\n"") exec ${program};;\ninternal-sftp|*sftp-server) exec ${sftp};;\n*) exec /bin/sh -c "$SSH_ORIGINAL_COMMAND";;\nesac\n`);
  chmodSync(shell, 0o755);
  writeFileSync(join(dir, "config"), [
    "ListenAddress 127.0.0.1", `HostKey ${dir}/host`, `AuthorizedKeysFile ${dir}/authorized`, "PidFile none", "StrictModes no",
    "UsePAM no", "PasswordAuthentication no", "KbdInteractiveAuthentication no", `Subsystem sftp ${sftp}`, `ForceCommand ${shell}`, "",
  ].join("\n"));
  // Tra quando la porta si lascia e quando sshd la prende può arrivare un altro programma: è sshd a dire che c'è.
  let p, port;
  for (let i = 0; i < 20; i++) {
    port = await freePort();
    p = run("sshd", "/usr/sbin/sshd", ["-D", "-e", "-f", join(dir, "config"), "-p", String(port)]);
    const ready = () => p.log.includes(`Server listening on 127.0.0.1 port ${port}.`);
    await until("sshd avviato", () => ready() || p.exitCode !== null);
    if (ready()) break;
    if (!p.log.includes("Address already in use")) throw new Error(`sshd non parte: ${p.log}`);
  }
  const finger = execFileSync("ssh-keygen", ["-lf", join(dir, "host.pub")], { encoding: "utf8" }).split(" ")[1];
  return {
    port, finger, user: userInfo().username,
    /** Chiude le connessioni aperte, ma il server resta in ascolto. */
    drop: () => kill(family(p.pid).slice(1)),
  };
}

/** Un cliente WebDriver (W3C) ridotto a ciò che serve qui. */
async function openPage(port, app) {
  const call = async (method, path, body, seconds = 30) => {
    const r = await fetch(`http://127.0.0.1:${port}${path}`, {
      method, signal: AbortSignal.timeout(seconds * 1000), ...(body && { body: JSON.stringify(body), headers: { "content-type": "application/json" } }),
    });
    const { value } = await r.json();
    if (!r.ok) throw new Error(`${path}: ${value?.message ?? r.status}`);
    return value;
  };
  await until("driver nell'app", () => {
    if (app.exitCode !== null) throw new Error(`l'app è uscita: ${app.log}`);
    return call("GET", "/status");
  }, 60);
  const { sessionId } = await call("POST", "/session", { capabilities: { alwaysMatch: {} } });
  const at = `/session/${sessionId}`;

  // La pagina si ridisegna spesso: un elemento appena trovato può essere già stato sostituito.
  const onElement = async (selector, name, act) => {
    for (let i = 0; ; i++) {
      try {
        return await act(`${at}/element/${(await page.find(selector, name))[ELEMENT]}`);
      } catch (e) {
        if (i === 5 || !/no longer attached|stale/i.test(e.message)) throw e;
      }
    }
  };
  const page = {
    /** Esegue `f` nella pagina. */
    run: (f, ...args) => call("POST", `${at}/execute/sync`, { script: `return (${f}).apply(null, arguments)`, args }, 5),
    /** Elemento visibile con quel testo o nome accessibile, cercato come farebbe una persona. */
    find: (selector, name = "", seconds) => until(`"${name}" (${selector})`, () => page.run((sel, text) => {
      const top = [...document.querySelectorAll("dialog[open]")].pop();
      const area = [document.querySelector(".menu"), top ?? document].filter(Boolean);
      const label = (e) => [e.getAttribute("aria-label"), e.title, e.placeholder, e.closest("label")?.innerText, e.innerText].map((t) => t?.trim()).filter(Boolean);
      const all = area.flatMap((a) => [...a.querySelectorAll(sel)]).filter((e) => e.getClientRects().length && !e.disabled);
      return (text ? all.find((e) => label(e).includes(text)) ?? all.find((e) => label(e).some((t) => t.includes(text))) : all[0]) ?? null;
    }, selector, name), seconds),
    click: (selector, name) => onElement(selector, name, (el) => call("POST", `${el}/click`, {})),
    type: (selector, name, text) => onElement(selector, name, async (el) => {
      await call("POST", `${el}/clear`, {});
      await call("POST", `${el}/value`, { text });
    }),
    /** Preme insieme i tasti dati, verso l'elemento attivo. */
    press: (...keys) => call("POST", `${at}/actions`, { actions: [{ type: "key", id: "tasti",
      actions: [...keys.map((value) => ({ type: "keyDown", value })), ...keys.toReversed().map((value) => ({ type: "keyUp", value }))] }] }),
    write: async (text) => {
      for (const c of text) {
        await page.press(c);
        // Il driver non genera "keypress", l'unico evento da cui xterm.js legge lo spazio.
        if (c === " ") await page.run(() => {
          const el = document.activeElement;
          if (el.closest(".xterm")) el.dispatchEvent(new KeyboardEvent("keypress", { key: " ", code: "Space", charCode: 32, keyCode: 32, which: 32, bubbles: true, cancelable: true }));
        });
      }
    },
    text: () => page.run(() => document.body.innerText),
    see: (text, seconds) => until(`il testo "${text}"`, async () => (await page.text()).includes(text), seconds),
    /** Testo del pannello attivo. Il terminale è disegnato: si legge dalla sua memoria, nel modulo servito da Vite. */
    terminal: () => call("POST", `${at}/execute/async`, { script: `const done = arguments[0];
      import("/src/terminal.ts").then(({ active }) => {
        const b = active.current.term.buffer.active;
        done(Array.from({ length: b.length }, (_, i) => b.getLine(i).translateToString(true)).join("\\n"));
      }, (e) => done(String(e)));`, args: [] }),
    screenshot: async (name) => {
      mkdirSync(FOTO, { recursive: true });
      const file = join(FOTO, `${name.replace(/[^\p{L}\d]+/gu, "-")}.png`);
      writeFileSync(file, Buffer.from(await call("GET", `${at}/screenshot`), "base64"));
      return file;
    },
    /** Ricarica e aspetta la pagina nuova: uno script lanciato a metà andrebbe perso. */
    reload: async () => {
      await page.run(() => { window.prima = true; });
      await call("POST", `${at}/refresh`, {});
      await until("pagina ricaricata", () => page.run(() => !window.prima && document.readyState === "complete"));
    },
  };
  return page;
}

export const read = (...p) => readFileSync(join(...p), "utf8");

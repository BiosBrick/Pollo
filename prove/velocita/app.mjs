// Misura l'app compilata, senza driver né codice apposta: la si apre da riga di comando verso un
// sshd temporaneo su 127.0.0.1, e al posto della shell c'è terminale.mjs. Solo macOS e Linux.
import { execFileSync } from "node:child_process";
import { appendFileSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import { mac, startSshd, temporary, until } from "../ambiente.mjs";
import { family, middle } from "./conto.mjs";

const ps = () => execFileSync("ps", ["-axo", "pid=,ppid=,rss=,comm="], { encoding: "utf8" }).trim().split("\n").map((l) => {
  const [, pid, parent, kb, name] = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(.*)$/.exec(l);
  return { pid: +pid, parent: +parent, mb: +kb / 1000, name };
});
/** Su Linux le parti condivise tra i processi si dividono, altrimenti si conterebbero più volte. */
const memory = (p) => {
  if (mac) return p.mb;
  try {
    return +/^Pss:\s+(\d+)/m.exec(readFileSync(`/proc/${p.pid}/smaps_rollup`, "utf8"))[1] / 1000;
  } catch {
    return p.mb;
  }
};
const web = () => ps().filter((p) => p.name.includes("com.apple.WebKit")).map((p) => p.pid);

export async function measureApp(program, log = () => {}) {
  if (process.platform === "win32") throw new Error("L'app si misura su macOS e Linux");
  // Con una copia già aperta i terminali finirebbero in quella.
  if (ps().some((p) => /(^|\/)shellhen$/i.test(p.name))) throw new Error("Shellhen è già aperto: chiudilo e riprova");
  const { dir, home, remote, env, run, stop } = temporary("shellhen-velocita-");
  try {
    const node = `'${process.execPath}' '${join(import.meta.dirname, "terminale.mjs")}' '${remote}'`;
    const ssh = await startSshd(dir, home, remote, run, node);
    appendFileSync(join(home, ".ssh/known_hosts"), `[127.0.0.1]:${ssh.port} ${readFileSync(join(dir, "host.pub"), "utf8")}`);
    const open = () => run("app", resolve(program), ["--detached", `${ssh.user}@127.0.0.1:${ssh.port}`], env);
    const ready = () => readdirSync(remote).filter((f) => /^pronto-\d+$/.test(f));
    const terminals = (n) => until(`${n} terminali pronti`, () => ready().length >= n, 120);
    const out = {};

    const starts = [];
    let app, before;
    for (let i = 0; i < 4; i++) {
      if (app) {
        process.kill(-app.pid, "SIGKILL");
        await until("app chiusa", () => app.signalCode || app.exitCode !== null);
        for (const f of ready()) rmSync(join(remote, f));
        await wait(1000);
      }
      before = new Set(web());
      const at = Date.now();
      app = open();
      await terminals(1).catch((e) => { throw new Error(`${e.message}\n${app.log}`); });
      starts.push(+readFileSync(join(remote, ready()[0]), "utf8") - at);
    }
    // La prima volta il sistema legge il programma dal disco: non si conta.
    out.appAvvio = middle(starts.slice(1));
    log("avvio dell'app");

    for (const n of [1, 10, 50]) {
      // Uno alla volta: ogni richiesta passa dalla copia già aperta.
      while (ready().length < n) {
        const now = ready().length;
        open();
        await terminals(now + 1);
      }
      await wait(3000);
      // Su macOS i processi della pagina non sono figli dell'app: valgono quelli nati con lei.
      out[`appMemoria${n}`] = family(ps(), app.pid, web().filter((p) => !before.has(p))).reduce((sum, p) => sum + memory(p), 0);
      if (n === 1) {
        // Con un solo terminale è quello in vista a stampare.
        writeFileSync(join(remote, "stampa"), "");
        out.appStampa = +(await until("100 MB stampati", () => readFileSync(join(remote, "stampato"), "utf8"), 300));
      }
    }
    log("app");
    return out;
  } finally {
    stop();
  }
}

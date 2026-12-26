// Misura l'interfaccia in un browser senza finestra, con un motore finto: non serve compilare l'app.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as wait } from "node:timers/promises";
import { createServer, preview } from "vite";
import { middle, worst } from "./conto.mjs";

const PROGRAMS = {
  darwin: ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge", "/Applications/Chromium.app/Contents/MacOS/Chromium"],
  win32: ["PROGRAMFILES", "PROGRAMFILES(X86)"].flatMap((k) => ["Google/Chrome/Application/chrome.exe", "Microsoft/Edge/Application/msedge.exe"].map((p) => join(process.env[k] ?? "C:/", p))),
  linux: ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/microsoft-edge"],
};

/** Un browser con cartella usa e getta, comandato dal suo protocollo di debug su due pipe: nessuna porta aperta. */
export async function browser() {
  const program = process.env.CHROME ?? PROGRAMS[process.platform]?.find((p) => existsSync(p));
  if (!program) throw new Error("Serve Chrome, Edge o Chromium. Se è in un altro posto: CHROME=percorso npm run velocita");
  const dir = mkdtempSync(join(tmpdir(), "shellhen-velocita-"));
  const p = spawn(program, [
    "--headless=new", "--remote-debugging-pipe", `--user-data-dir=${dir}`, "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-background-networking",
    // Un terminale nascosto deve lavorare come uno in vista. Niente finestra, quindi niente portachiavi.
    "--disable-renderer-backgrounding", "--use-mock-keychain", "--password-store=basic", "--js-flags=--expose-gc", "--window-size=1280,800",
    // Le macchine di GitHub non lasciano creare la gabbia del browser; qui carica solo la nostra pagina.
    ...(process.env.CI && process.platform === "linux" ? ["--no-sandbox"] : []), "about:blank",
  ], { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  const gone = new Promise((ok) => p.once("exit", ok).once("error", ok));
  const waiting = new Map();
  let ids = 0, rest = "";
  p.stdio[4].setEncoding("utf8").on("data", (d) => {
    const parts = (rest + d).split("\0");
    rest = parts.pop();
    for (const m of parts.map((x) => JSON.parse(x))) {
      const w = waiting.get(m.id);
      waiting.delete(m.id);
      if (w) m.error ? w.no(new Error(m.error.message)) : w.ok(m.result);
    }
  });
  p.stdio[3].on("error", () => {});
  void gone.then(() => { for (const w of waiting.values()) w.no(new Error("Il browser si è chiuso")); });
  const call = (method, params = {}, sessionId) => new Promise((ok, no) => {
    waiting.set(++ids, { ok, no });
    p.stdio[3].write(`${JSON.stringify({ id: ids, method, params, sessionId })}\0`);
  });
  const close = async () => {
    // Chiuso con garbo finisce anche i suoi processi, che altrimenti scrivono ancora nella cartella.
    await Promise.race([call("Browser.close").then(() => gone, () => {}), wait(3000, undefined, { ref: false })]);
    p.kill();
    await gone;
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  };
  return { call, close };
}

/** L'interfaccia nel browser con il motore finto. `dist`: quella già compilata, altrimenti la serve Vite dai sorgenti. */
export async function stage(dist, extra = "") {
  const base = { logLevel: "error", clearScreen: false };
  const server = dist ? await preview({ ...base, preview: { host: "127.0.0.1", port: 0 } }) : await (await createServer({ ...base, server: { host: "127.0.0.1", port: 0, strictPort: false, hmr: false, watch: null } })).listen();
  const url = `http://127.0.0.1:${server.httpServer.address().port}/`;
  const b = await browser().catch(async (e) => { await server.close(); throw e; });
  const finto = readFileSync(new URL("motore-finto.js", import.meta.url), "utf8") + extra;
  /** Una scheda nuova, pronta quando `ready` è vero nella pagina. */
  const open = async (hash, ready) => {
    const { targetId } = await b.call("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await b.call("Target.attachToTarget", { targetId, flatten: true });
    const call = (m, p) => b.call(m, p, sessionId);
    const run = async (f, ...args) => {
      const r = await call("Runtime.evaluate", { expression: `(${f})(...${JSON.stringify(args)})`, awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
      return r.result.value;
    };
    await call("Page.enable");
    await call("Page.addScriptToEvaluateOnNewDocument", { source: finto });
    await call("Page.navigate", { url: url + hash });
    const page = { call, run, close: () => b.call("Target.closeTarget", { targetId }) };
    if (ready) await until(page, ready);
    return page;
  };
  const until = async (page, ready, seconds = 60) => {
    for (const end = Date.now() + seconds * 1000; ; await wait(50)) {
      const ok = await page.run(ready).catch(() => false);
      if (ok) return;
      if (Date.now() > end) throw new Error(`Tempo scaduto: ${ready}\n${await page.run(() => document.body.innerText).catch(() => "")}`);
    }
  };
  return { open, until, close: async () => { await b.close(); await server.close(); } };
}

export async function measurePage(dist, log = () => {}) {
  const { open, until, close } = await stage(dist);
  try {
    const out = {};

    // La prima volta Vite prepara i moduli, e il browser li mette da parte: non si conta.
    const starts = [];
    for (let i = 0; i < 4; i++) {
      const page = await open("", () => !!window.finto && !!document.querySelector("#home h1"));
      await page.run(() => window.finto.open(1));
      await until(page, () => window.finto.terms === 1 && !!document.querySelector(".xterm"));
      await page.close();
      const timed = await open("");
      starts.push(await timed.run(async () => {
        while (!document.querySelector("#home h1")) await new Promise((ok) => setTimeout(ok, 5));
        window.finto.open(1);
        while (!window.finto.terms) await new Promise((ok) => setTimeout(ok, 5));
        await new Promise((ok) => requestAnimationFrame(() => setTimeout(ok)));
        return performance.now();
      }));
      await timed.close();
    }
    out.paginaAvvio = middle(starts.slice(1));
    log("avvio");

    // Memoria della sola pagina: quella dell'app intera si misura con --app.
    const page = await open("", () => !!window.finto && !!document.querySelector("#home h1"));
    const heap = async () => {
      await page.call("HeapProfiler.collectGarbage");
      return (await page.call("Runtime.getHeapUsage")).usedSize / 1e6;
    };
    for (const [n, name] of [[1, "paginaMemoria1"], [10, "paginaMemoria10"], [50, "paginaMemoria50"]]) {
      await page.run((k) => window.finto.open(k - window.finto.terms), n);
      await until(page, `() => window.finto.terms === ${n}`);
      await wait(500);
      out[name] = await heap();
    }
    log("memoria");
    await page.close();

    const print = await open("", () => !!window.finto && !!document.querySelector("#home h1"));
    await print.run(() => window.finto.open(1));
    await until(print, () => window.finto.terms === 1);
    out.paginaStampa = await print.run(async (bytes) => {
      const at = performance.now();
      await window.finto.pour(bytes);
      return (performance.now() - at) / 1000;
    }, 100 * 1024 * 1024);
    log("100 MB");

    // La cartella si apre dal pannello File, accanto al terminale.
    const folder = await print.run(async () => {
      const frame = () => new Promise((ok) => requestAnimationFrame((t) => ok(t)));
      const tab = [...document.querySelectorAll("#side-tabs button")].find((x) => x.textContent === "File");
      let at = performance.now();
      tab.click();
      while (!document.querySelector(".files .list .row")) await new Promise((ok) => setTimeout(ok));
      await frame(); await frame();
      const open = performance.now() - at;
      const list = document.querySelector(".files .list");
      const rows = list.children.length;
      const times = [];
      let blank = 0;
      at = await frame();
      // Uno scorrimento veloce: circa tre schermate a ogni passo.
      for (let i = 1; i <= 180; i++) {
        list.scrollTop = (list.scrollHeight * i) / 181;
        const now = await frame();
        times.push(now - at);
        at = now;
        const box = list.getBoundingClientRect();
        if (!document.elementFromPoint(box.x + 40, box.y + box.height / 2)?.closest(".row")) blank++;
      }
      list.focus();
      const key = (k, extra) => list.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...extra }));
      key("ArrowDown");
      at = performance.now();
      for (let i = 0; i < 50; i++) { key("ArrowDown"); void list.offsetHeight; }
      return { open, rows, times, blank, keys: (performance.now() - at) / 50 };
    });
    if (folder.blank) throw new Error(`Scorrendo, ${folder.blank} volte su ${folder.times.length} l'elenco era vuoto`);
    Object.assign(out, { cartellaApertura: folder.open, cartellaScorrimento: worst(folder.times), cartellaTasto: folder.keys });
    log("cartella");
    await print.close();

    const catalog = await open("#catalogo", () => document.querySelectorAll("#home .conn").length >= 2000);
    const found = await catalog.run(async () => {
      const search = document.querySelector("#home input[type=search]");
      const draw = async (text) => {
        const at = performance.now();
        search.value = text;
        search.dispatchEvent(new Event("input", { bubbles: true }));
        void document.body.offsetHeight;
        return performance.now() - at;
      };
      const key = [];
      for (const t of ["s", "se", "ser", "serv", "server-1", "server-12", ""]) key.push(await draw(t));
      const home = document.querySelector("#home");
      const frame = () => new Promise((ok) => requestAnimationFrame((t) => ok(t)));
      const times = [];
      let at = await frame();
      for (let i = 1; i <= 120; i++) {
        home.scrollTop = (home.scrollHeight * i) / 121;
        const now = await frame();
        times.push(now - at);
        at = now;
      }
      return { key: Math.max(...key), times };
    });
    Object.assign(out, { catalogoRicerca: found.key, catalogoScorrimento: worst(found.times) });
    log("catalogo");
    return out;
  } finally {
    await close();
  }
}

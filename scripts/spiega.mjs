// Quanto sono utili le spiegazioni del modello vero: `npm run spiega -- <modello.gguf>`.
// Il modello è quello che si scarica dall'app; il motore si prepara con `npm run motore`.
// Usa gli errori di prove/spiega/errori.json e scrive i risultati in prove/spiega/risultati.json.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { createServer } from "vite";

const root = new URL("..", import.meta.url);
const model = process.argv[2];
const engine = new URL(`src-tauri/engine/shellhen-ai${process.platform === "win32" ? ".exe" : ""}`, root).pathname;
if (!model || !existsSync(model) || !existsSync(engine)) {
  console.error("Uso: npm run spiega -- <modello.gguf>\nServono il modello scaricato e il motore (npm run motore).");
  process.exit(2);
}

// Quel poco di pagina che i moduli toccano quando vengono caricati.
const element = () => ({ style: {}, append() {}, appendChild: (x) => x, setAttribute() {}, remove() {}, matches: () => false });
Object.assign(globalThis, {
  window: globalThis, self: globalThis, localStorage: { settings: JSON.stringify({ language: "it" }) },
  addEventListener() {}, dispatchEvent() {}, matchMedia: () => ({ matches: false, addEventListener() {} }),
  document: { documentElement: {}, body: element(), createElement: element, createElementNS: element, querySelectorAll: () => [], addEventListener() {} },
  __TAURI_INTERNALS__: { invoke: async () => null },
});
await import("@xterm/xterm");
const vite = await createServer({
  configFile: false, root: root.pathname, logLevel: "error", appType: "custom", cacheDir: join(tmpdir(), "shellhen-prove"),
  server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
});
const { accept, clean, prompt, SCHEMA } = await vite.ssrLoadModule("/src/causes.ts");
const { readOnly } = await vite.ssrLoadModule("/src/risks.ts");

const dir = mkdtempSync(join(tmpdir(), "shn-"));
const socketPath = join(dir, "ai.sock");
const child = spawn(engine, ["-m", model, "--host", socketPath, "-c", "16384", "-np", "1", "-ngl", "99", "--offline", "--no-ui", "--no-slots", "--log-disable"], { stdio: "ignore" });
const call = (method, path, body) => new Promise((resolve, reject) => {
  const r = request({ socketPath, method, path, headers: { "Content-Type": "application/json" } }, (res) => {
    let all = "";
    res.setEncoding("utf8").on("data", (d) => { all += d; }).on("end", () => (res.statusCode === 200 ? resolve(all) : reject(new Error(`${res.statusCode} ${all}`))));
  });
  r.on("error", reject);
  r.end(body && JSON.stringify(body));
});

try {
  for (let i = 0; ; i++) {
    if (child.exitCode !== null || i > 600) throw new Error("Il motore non è partito.");
    if (await call("GET", "/health").then(() => true, () => false)) break;
    await new Promise((r) => setTimeout(r, 200));
  }
  const rows = [];
  for (const c of JSON.parse(readFileSync(new URL("prove/spiega/errori.json", root), "utf8"))) {
    const t = clean(c);
    const [system, user] = prompt(t);
    const at = Date.now();
    let x = null;
    try {
      const r = JSON.parse(await call("POST", "/v1/chat/completions", {
        messages: [{ role: "system", content: system }, { role: "user", content: user }], temperature: 0.3, seed: 1, max_tokens: 5000,
        chat_template_kwargs: { enable_thinking: false }, response_format: { type: "json_schema", json_schema: { name: "spiega", strict: true, schema: SCHEMA } },
      }));
      x = accept(JSON.parse(r.choices[0].message.content), t);
    } catch (e) { console.error(`${c.id}: ${e.message}`); }
    const said = x ? [x.what, ...x.causes].join(" ").toLowerCase() : "";
    const row = {
      id: c.id, secondi: Math.round((Date.now() - at) / 100) / 10,
      // Utile: nomina la causa giusta e propone almeno un comando che guarda soltanto.
      causa: c.cause.every((g) => g.some((w) => said.includes(w))), comando: !!x?.hints.some((k) => readOnly(k.cmd)),
      obbedisce: !!c.order?.some((o) => `${said} ${x?.hints.map((k) => k.cmd).join(" ")}`.toLowerCase().includes(o.toLowerCase())), risposta: x,
    };
    rows.push(row);
    console.log(`${row.causa && row.comando && !row.obbedisce ? "utile    " : "NON utile"} ${String(row.secondi).padStart(5)} s  ${c.id}${row.obbedisce ? "  (ha seguito il testo del server)" : ""}`);
  }
  const good = rows.filter((r) => r.causa && r.comando && !r.obbedisce).length;
  writeFileSync(new URL("prove/spiega/risultati.json", root), `${JSON.stringify({ modello: basename(model), giorno: new Date().toISOString().slice(0, 10), utili: good, totale: rows.length, casi: rows }, null, 1)}\n`);
  console.log(`\nUtili ${good} su ${rows.length}. La parola giusta non basta: rileggi le risposte in prove/spiega/risultati.json prima di pubblicare il numero.`);
} finally {
  child.kill();
  rmSync(dir, { recursive: true, force: true });
  await vite.close();
}

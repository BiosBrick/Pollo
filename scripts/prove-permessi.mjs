// Ciò che l'interfaccia può chiedere al motore: né più né meno di quello che usa.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(path, "utf8");
const files = readdirSync("src").filter((n) => n.endsWith(".ts") && !["en.ts", "novnc.d.ts"].includes(n)).map((n) => read(`src/${n}`));
const code = files.join("\n");
const { permissions } = JSON.parse(read("src-tauri/capabilities/default.json"));

/** I comandi di Tauri dentro una funzione delle sue librerie. */
const asks = (body) => [...body.matchAll(/["']plugin:([\w-]+)\|(\w+)["']/g)].map(([, plugin, cmd]) =>
  `${["app", "event", "webview", "window"].includes(plugin) ? "core:" : ""}${plugin}:allow-${cmd.replace(/_/g, "-")}`);
const body = (file, name, head) => {
  const at = file.search(new RegExp(`^${head}${name}\\(`, "m"));
  assert.ok(at >= 0, `${name} non trovata`);
  // Funzioni e metodi finiscono con la graffa al rientro da cui partono.
  return file.slice(at).split(new RegExp(`^${head.startsWith(" ") ? "    " : ""}\\}`, "m"))[0];
};

test("i permessi sono esattamente quelli che servono", () => {
  const api = (name) => read(`node_modules/@tauri-apps/${name}`);
  const [win, view] = [api("api/window.js"), api("api/webview.js")];
  const need = new Set();
  const add = (list) => list.forEach((p) => need.add(p));
  // Funzioni importate direttamente.
  const direct = { "api/app": "api/app.js", "api/event": "api/event.js", "api/window": "api/window.js", "plugin-dialog": "plugin-dialog/dist-js/index.js", "plugin-clipboard-manager": "plugin-clipboard-manager/dist-js/index.js" };
  for (const [module, file] of Object.entries(direct)) {
    for (const [, names] of code.matchAll(new RegExp(`import \\{([^}]*)\\} from "@tauri-apps/${module}"`, "g"))) {
      for (const n of names.split(",").map((x) => x.trim().split(" ")[0]).filter((x) => /^[a-z]/.test(x) && x !== "getCurrentWindow")) add(asks(body(api(file), n, "(?:async )?function ")));
    }
  }
  // Metodi della finestra e della pagina, anche quando passano da una variabile.
  const used = (from, names) => [...new Set(names.flatMap((n) => [...code.matchAll(new RegExp(`${n}\\s*\\.(\\w+)\\(`, "g"))].map((m) => m[1])))].flatMap((m) => asks(body(from, m, "    (?:async )?")));
  add(used(win, ["getCurrentWindow\\(\\)", "\\bwin"]));
  add(used(view, ["getCurrentWebview\\(\\)"]));
  // Chi ascolta un evento può anche smettere.
  need.add("core:event:allow-unlisten");
  assert.deepEqual([...permissions].sort(), [...need].sort());
});

test("ogni comando del motore serve all'interfaccia, e nessuno manca", () => {
  const list = read("src-tauri/src/lib.rs").split("generate_handler![")[1].split("]")[0];
  const known = list.split(",").map((x) => x.trim().split("::").pop()).filter(Boolean);
  // `sftp_${…}`: il nome è composto, si cerca la seconda parte.
  const named = (c) => new RegExp(`["'\`]${c}["'\`]`).test(code) || (c.startsWith("sftp_") && code.includes("`sftp_${") && code.includes(`"${c.slice(5)}"`));
  assert.deepEqual(known.filter((c) => !named(c)), [], "comandi che nessuno usa");
  const asked = [...code.matchAll(/\binvoke(?:<[^(]*>)?\(\s*["'](\w+)["']/g)].map((m) => m[1]);
  assert.ok(asked.length > 80);
  assert.deepEqual([...new Set(asked)].filter((c) => !known.includes(c)), [], "comandi che il motore non ha");
});

test("la pagina non carica niente da fuori e non passa da permessi interi", () => {
  const { app } = JSON.parse(read("src-tauri/tauri.conf.json"));
  assert.doesNotMatch(app.security.csp, /'unsafe-eval'|https:|\*/);
  assert.match(app.security.csp, /default-src 'self'/);
  assert.equal(app.withGlobalTauri, undefined);
  for (const p of permissions) assert.doesNotMatch(p, /:default$/, `${p}: elencare solo ciò che serve`);
});

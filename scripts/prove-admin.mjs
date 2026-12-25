// Prove della modalità amministratore: quando vale, quando chiede conferma, che cosa manda al terminale.
//   npm run prove:unita
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import ts from "typescript";

const tr = (s, ...v) => (typeof s === "string" ? s : s.reduce((a, p, i) => a + v[i - 1] + p));

const module = (name, deps) => {
  const out = {};
  const js = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", js)(out, (k) => deps[k]);
  return out;
};

function load(answers = [], folders = {}) {
  const [asked, calls] = [[], []];
  const deps = {
    "@tauri-apps/api/core": { invoke: async (cmd, args) => { calls.push([cmd, args]); } },
    "./api": { label: (s) => s.name },
    // Quelle vere: decidono loro che cosa è in produzione.
    "./defaults": module("defaults", { "./api": { lookup: {} }, "./settings": { settings: { folders } } }),
    "./ui": { confirm: async (...a) => { asked.push(a); return answers.shift(); }, fail: (e) => { throw e; }, h: () => ({}), icon: () => ({}) },
    "./i18n": { tr },
  };
  return { ...module("admin", deps), asked, calls };
}
const web = { name: "web", env: "test" };
const prod = { name: "db", env: "prod" };

test("la modalità vale per una connessione e uscendo la password si dimentica", async () => {
  const a = load();
  assert.equal(a.isAdmin("1"), false);
  assert.equal(await a.enter(web, "1"), true);
  assert.deepEqual([a.isAdmin("1"), a.isAdmin("2"), a.asked.length], [true, false, 0]);
  a.leave("1");
  a.leave("1");
  assert.deepEqual([a.isAdmin("1"), a.calls], [false, [["admin_forget", { connId: "1" }]]]);
});

test("in produzione serve una conferma in più", async () => {
  const a = load([false, true, false]);
  assert.equal(await a.enter(prod, "1"), false);
  assert.equal(a.isAdmin("1"), false);
  assert.equal(await a.enter(prod, "1"), true);
  assert.equal(await a.sure(prod, "Salvare x?"), false);
  assert.deepEqual(a.asked[2].slice(0, 2), ["db è in produzione", "Salvare x?"]);
  assert.equal(await a.sure(web, "Salvare x?"), true);
  assert.equal(await a.sure(null, "Salvare x?"), true);
  assert.equal(a.asked.length, 3);
});

test("una connessione è in produzione anche se lo dice solo la sua cartella", async () => {
  const a = load([false], { Clienti: { env: "prod" } });
  const s = { name: "db", env: "", folder: "Clienti/Acme" };
  assert.equal(await a.enter(s, "1"), false);
  assert.deepEqual([a.isAdmin("1"), a.asked[0][0]], [false, "db è in produzione"]);
  assert.equal(await a.enter({ ...s, env: "none" }, "1"), true);
  assert.equal(await a.enter({ ...s, folder: "" }, "2"), true);
  assert.equal(a.asked.length, 1);
});

test("solo un rifiuto per i permessi propone l'amministratore", () => {
  const { denied } = load();
  for (const e of ["Permission denied: Permission denied", "/etc/x: Permission denied: Permission denied", new Error("permission denied")]) assert.ok(denied(e));
  for (const e of ["No such file: No such file", "Connessione chiusa", "Failure: Failure", null]) assert.ok(!denied(e));
});

// Nessun sudo vero: nel PATH c'è soltanto quello finto.
test("il comando per il terminale arriva intero in ogni shell", { skip: process.platform === "win32" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "shellhen-"));
  try {
    for (const tool of ["sudo", "doas"]) {
      const at = join(dir, tool);
      writeFileSync(at, `#!/bin/sh\necho ${tool}\nfor a do printf '<%s>' "$a"; done\n`);
      chmodSync(at, 0o755);
      const command = load().raised("docker exec -it 'l'\\''ora $HOME;x' sh");
      for (const shell of ["/bin/sh", "/bin/bash", "/bin/zsh", "/usr/bin/fish", "/opt/homebrew/bin/fish"].filter(existsSync)) {
        // `sh` si trova con il percorso completo: nel PATH non c'è.
        const out = execFileSync(shell, ["-c", command.replace(/^sh /, "/bin/sh ")], { env: { PATH: dir }, encoding: "utf8" });
        assert.equal(out, `${tool}\n<docker><exec><-it><l'ora $HOME;x><sh>`, shell);
      }
      rmSync(at);
    }
  } finally {
    rmSync(dir, { recursive: true });
  }
});

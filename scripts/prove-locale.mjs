// Prove delle parti dell'interfaccia che non hanno bisogno di una finestra.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import ts from "typescript";

/** Carica un modulo di src/; `deps` prende il posto di ciò che importa. */
const load = (name, deps = {}) => {
  const out = {};
  const code = ts.transpile(readFileSync(`src/${name}.ts`, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", code)(out, (k) => deps[k] ?? {});
  return out;
};
const bytes = (s) => new TextEncoder().encode(s);
const text = (x) => (typeof x === "string" ? x : new TextDecoder().decode(x)).replace(/\x1b\[\d+m/g, "");

// ---- vista della seriale ----
const { Lens } = load("lens");
const at = new Date(2027, 0, 2, 3, 4, 5, 67);
const lens = new Lens();
assert.equal(lens.on, false);
assert.equal(text(lens.feed(bytes("ciao\r\n"), at, 80)), "ciao\r\n");

lens.time = true;
// Il carattere accentato arriva spezzato e la riga in due volte: una sola ora per riga.
const e = bytes("è");
assert.equal(text(lens.feed(bytes("uno\r\ndu"), at, 80)), "03:04:05.067 uno\r\n03:04:05.067 du");
assert.deepEqual([...lens.feed(e.slice(0, 1), at, 80), ...lens.feed(e.slice(1), at, 80)], [...e]);
assert.equal(text(lens.feed(bytes("\r\n"), at, 80)), "\r\n");

lens.time = false;
lens.hex = true;
lens.reset();
assert.equal(text(lens.feed(bytes("AB\r"), at, 80)), `\r${"41 42 0d".padEnd(48)} AB·`);
// Lo stesso posto si ridisegna; piena la riga, si passa alla successiva.
const more = text(lens.feed(bytes("0123456789abcd"), at, 80)).split("\r\n");
assert.equal(more[0], "\r41 42 0d 30 31 32 33 34 35 36 37 38 39 61 62 63  AB·0123456789abc");
assert.equal(more[1], `\r${"64".padEnd(48)} d`);
lens.time = true;
for (const cols of [120, 78, 60, 40]) {
  lens.reset();
  for (const row of text(lens.feed(bytes("x".repeat(40)), at, cols)).split("\r\n")) if (cols >= 60) assert.ok(row.trim().length <= cols, `${cols}: ${row}`);
}

// ---- shell locali ----
const settings = { shell: null, shellArgs: "", shellDir: "" };
const { splitArgs, localShell, hasText } = load("shells", { "./settings": { settings }, "./i18n": { engine: (x) => x } });
assert.deepEqual(splitArgs(`-l -c "echo 'due parole'" --x='a b' ""`), ["-l", "-c", "echo 'due parole'", "--x=a b", ""]);
const zsh = { name: "zsh", program: "/bin/zsh", args: ["-l"], distro: "", dir: "" };
const bash = { ...zsh, name: "bash", program: "/bin/bash" };
assert.deepEqual(localShell(), { name: "", program: "", args: [], distro: "", dir: "" });
Object.assign(settings, { shell: zsh, shellArgs: "-f -i", shellDir: "~/lavoro" });
assert.deepEqual(localShell(), { ...zsh, args: ["-f", "-i"], dir: "~/lavoro" });
// Gli argomenti scritti valgono solo per la shell predefinita, la cartella per tutte.
assert.deepEqual(localShell(bash), { ...bash, dir: "~/lavoro" });

// Ciò che Windows manda subito all'apertura non è ancora la risposta di WSL.
assert.equal(hasText(bytes("\x1b[?25l\x1b[2J\x1b[m\x1b[H\r\n\x1b]0;C:\\WINDOWS\\wsl.exe\x07\x1b[?25h")), false);
assert.equal(hasText(bytes("\x1b[32manna@pc\x1b[0m:~$ ")), true);

console.log("Prove dell'interfaccia superate.");

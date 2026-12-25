// Fa da shell sul server di prova: chiede al terminale dov'è il cursore. La risposta parte solo
// dopo che tutto ciò che c'era prima è stato letto, quindi dice quando il terminale è pronto.
//   node terminale.mjs <cartella>
import { existsSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as wait } from "node:timers/promises";

const dir = process.argv[2];
const note = (name, value) => {
  writeFileSync(join(dir, `${name}.tmp`), String(value));
  renameSync(join(dir, `${name}.tmp`), join(dir, name));
};
process.stdin.setRawMode?.(true);
let heard = "";
let answered = () => {};
process.stdin.on("data", (d) => {
  heard = (heard + d).slice(-100);
  if (/\x1b\[\d+;\d+R/.test(heard)) { heard = ""; answered(); }
});
process.stdin.on("end", () => process.exit());
const ask = () => new Promise((ok) => { answered = ok; process.stdout.write("\x1b[6n"); });

process.stdout.write("prova$ ");
await ask();
note(`pronto-${process.pid}`, Date.now());
// Stampa solo il primo terminale che trova la richiesta.
for (;; await wait(50)) {
  if (!existsSync(join(dir, "stampa"))) continue;
  try { renameSync(join(dir, "stampa"), join(dir, "in-corso")); } catch { continue; }
  let block = "";
  for (let i = 0; block.length < 65536; i++) block += `\x1b[90m10:${10 + (i % 50)}:07\x1b[0m \x1b[${31 + (i % 6)}mservizio[${i}]\x1b[0m richiesta ${(i * 7919) % 100000} in ${i % 900} ms${" .".repeat(i % 30)}\r\n`;
  const at = performance.now();
  for (let sent = 0; sent < 100 * 1024 * 1024; sent += block.length) if (!process.stdout.write(block)) await new Promise((ok) => process.stdout.once("drain", ok));
  await ask();
  note("stampato", (performance.now() - at) / 1000);
}

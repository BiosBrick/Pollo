// Controlla che il programma da distribuire non contenga il driver delle prove:
// chi lo raggiunge può comandare l'app.
//   node scripts/senza-driver.mjs [programma]
import { readFileSync } from "node:fs";

const file = process.argv[2] ?? `src-tauri/target/release/shellhen${process.platform === "win32" ? ".exe" : ""}`;
const data = readFileSync(file);
const found = ["TAURI_WEBDRIVER_PORT", "wdio-webdriver"].filter((s) => data.includes(s));
if (found.length) {
  console.error(`${file} contiene il driver delle prove (${found.join(", ")}).`);
  process.exit(1);
}
// Senza questa conferma un file sbagliato passerebbe il controllo.
if (!data.includes("app.shellhen.client")) {
  console.error(`${file} non sembra Shellhen.`);
  process.exit(1);
}
console.log(`${file}: nessun driver delle prove.`);

// Misura la velocità e la confronta con i limiti di prove/velocita/limiti.json.
//   npm run velocita                        l'interfaccia dai sorgenti, in Chrome, Edge o Chromium
//   npm run velocita -- --dist              l'interfaccia già compilata, nella cartella dist
//   npm run velocita -- --app <programma>   anche l'app compilata (macOS e Linux, con sshd)
//   npm run velocita -- --out <file.md>     scrive anche la tabella in un file
// Oltre un limite avvisa ma non fallisce: su macchine condivise i tempi oscillano.
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { cpus } from "node:os";
import { parseArgs } from "node:util";
import { report } from "../prove/velocita/conto.mjs";

const { values: o } = parseArgs({ options: { dist: { type: "boolean" }, app: { type: "string" }, out: { type: "string" } } });
const limits = JSON.parse(readFileSync(new URL("../prove/velocita/limiti.json", import.meta.url), "utf8"));
const log = (part) => console.error(`Misurato: ${part}`);

const app = o.app ? await (await import("../prove/velocita/app.mjs")).measureApp(o.app, log) : {};
const page = await (await import("../prove/velocita/pagina.mjs")).measurePage(!!o.dist, log);
const { text, over } = report({ ...app, ...page }, limits, `${process.platform} ${process.arch}, ${cpus()[0]?.model.trim() || "unknown processor"}, ${cpus().length} cores`);
console.log(text);
if (o.out) writeFileSync(o.out, text);
if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, text);
for (const x of over) console.log(process.env.GITHUB_ACTIONS ? `::warning title=Speed limit exceeded::${x}` : `Oltre il limite: ${x}`);
process.exit(0);

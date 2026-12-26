// Controlla le licenze di tutte le dipendenze distribuite e ne raccoglie i testi.
//   npm run licenze                aggiorna LICENZE-TERZE-PARTI.txt
//   npm run licenze -- --verifica  controlla soltanto, senza scrivere
//   npm run licenze -- --sbom FILE scrive l'elenco dei componenti (SBOM, formato CycloneDX)
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

// MPL-2.0 vale per i singoli file: si può usare in un programma chiuso, purché
// i sorgenti di quei file restino disponibili (vedi LEGALE.md).
const OK = new Set([
  "MIT", "MIT-0", "Apache-2.0", "BSD-1-Clause", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib",
  "0BSD", "BSL-1.0", "CC0-1.0", "Unlicense", "Unicode-3.0", "MPL-2.0",
]);

/** Valuta un'espressione SPDX: con OR basta un'alternativa ammessa, con AND servono tutte. */
function allowed(expr) {
  const tokens = expr.replace(/\//g, " OR ").match(/\(|\)|[^\s()]+/g) ?? [];
  let i = 0;
  const atom = () => {
    if (tokens[i] === "(") {
      i++;
      const v = or();
      i++;
      return v;
    }
    let ok = OK.has(tokens[i++]);
    if (tokens[i] === "WITH") {
      ok &&= tokens[i + 1] === "LLVM-exception";
      i += 2;
    }
    return ok;
  };
  const and = () => {
    let v = atom();
    while (tokens[i] === "AND") { i++; v = atom() && v; }
    return v;
  };
  const or = () => {
    let v = and();
    while (tokens[i] === "OR") { i++; v = and() || v; }
    return v;
  };
  return tokens.length > 0 && or() && i === tokens.length;
}

function texts(dir) {
  const found = [];
  const scan = (d, deep) => {
    for (const n of readdirSync(d).sort()) {
      const p = join(d, n);
      const isDir = statSync(p).isDirectory();
      if (!isDir && /^(licen[sc]e|copying|notice|copyright|unlicense|authors)/i.test(n)) found.push(readFileSync(p, "utf8").trim());
      else if (isDir && deep && /^(licenses?|docs|vendor|pako)$/i.test(n)) scan(p, true);
    }
  };
  scan(dir, true);
  return found;
}

const items = [];
const verify = process.argv.includes("--verifica");
const meta = JSON.parse(
  execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--manifest-path", "src-tauri/Cargo.toml",
    // Il driver delle prove non si distribuisce, ma la sua licenza va controllata lo stesso.
    ...(verify ? ["--all-features"] : [])], { maxBuffer: 1 << 28 }),
);
for (const p of meta.packages) {
  if (!p.source) continue; // il nostro pacchetto
  items.push({ name: p.name, version: p.version, license: p.license ?? "", url: p.repository ?? `https://crates.io/crates/${p.name}`, source: `https://crates.io/crates/${p.name}/${p.version}`, dir: dirname(p.manifest_path) });
}
const lock = JSON.parse(readFileSync("package-lock.json", "utf8"));
for (const [path, p] of Object.entries(lock.packages)) {
  if (!path || p.dev || !existsSync(path)) continue;
  const own = JSON.parse(readFileSync(join(path, "package.json"), "utf8"));
  const url = typeof own.repository === "string" ? own.repository : own.repository?.url;
  items.push({ name: own.name, version: p.version, license: p.license ?? own.license ?? "", url: url ?? "", source: p.resolved ?? "", dir: path });
}

const bad = items.filter((x) => !allowed(x.license));
if (bad.length) {
  console.error("Licenze non ammesse o mancanti:");
  for (const b of bad) console.error(`  ${b.name} ${b.version}: ${b.license || "(nessuna)"}`);
  process.exit(1);
}
console.log(`${items.length} dipendenze, tutte con licenza ammessa.`);
if (verify) process.exit(0);

const sbom = process.argv.indexOf("--sbom");
if (sbom > 0) {
  const { name, version } = JSON.parse(readFileSync("package.json", "utf8"));
  const component = (x) => {
    const npm = !x.source.startsWith("https://crates.io/");
    return {
      type: "library", "bom-ref": `${npm ? "npm" : "cargo"}:${x.name}@${x.version}`, name: x.name, version: x.version,
      purl: `pkg:${npm ? "npm" : "cargo"}/${x.name.replace("@", "%40")}@${x.version}`,
      licenses: [{ expression: x.license.replace(/\s*\/\s*/g, " OR ") }],
    };
  };
  // Il motore AI non passa da cargo né da npm: è compilato dai sorgenti.
  const commit = /COMMIT = "(\w+)"/.exec(readFileSync("scripts/motore.mjs", "utf8"))[1];
  const engine = { type: "library", "bom-ref": "llama.cpp", name: "llama.cpp", version: commit, purl: `pkg:github/ggml-org/llama.cpp@${commit}`, licenses: [{ expression: "MIT" }] };
  const own = { type: "application", name, version, licenses: [{ expression: "Apache-2.0" }] };
  writeFileSync(process.argv[sbom + 1], `${JSON.stringify({
    bomFormat: "CycloneDX", specVersion: "1.5", version: 1, metadata: { component: own }, components: [engine, ...items.map(component)],
  }, null, 1)}\n`);
  process.exit(0);
}

items.sort((a, b) => a.name.localeCompare(b.name, "en") || a.version.localeCompare(b.version, "en"));
const byText = new Map();
const missing = [];
for (const x of items) {
  const t = texts(x.dir);
  if (!t.length) missing.push(x);
  for (const text of t) byText.set(text, [...(byText.get(text) ?? []), `${x.name} ${x.version}`]);
}
const line = "=".repeat(78);
const mpl = items.filter((x) => /MPL-2\.0/.test(x.license));
const out = [
  "SOFTWARE DI TERZE PARTI",
  "",
  "Shellhen include o usa durante la compilazione i componenti elencati qui sotto,",
  "ciascuno di proprietà dei rispettivi autori e distribuito con la propria licenza.",
  "",
  line, "COMPONENTI", line,
  ...items.map((x) => `${x.name} ${x.version} | ${x.license} | ${x.url}`),
  "",
  line, "COMPONENTI MPL-2.0: CODICE SORGENTE", line,
  "Usati senza modifiche. I sorgenti esatti si scaricano da:",
  ...mpl.map((x) => `${x.name} ${x.version}: ${x.source}`),
  "",
  ...(missing.length
    ? [line, "PACCHETTI SENZA UN FILE DI LICENZA PROPRIO", line,
       "Vale la licenza dichiarata, il cui testo standard compare più sotto o all'indirizzo indicato.",
       ...missing.map((x) => `${x.name} ${x.version} | ${x.license} | ${x.url}`), ""]
    : []),
  ...[...byText].flatMap(([text, names]) => [line, names.join(", "), line, text, ""]),
];
writeFileSync("LICENZE-TERZE-PARTI.txt", out.join("\n"));
console.log(`Scritto LICENZE-TERZE-PARTI.txt (${byText.size} testi, ${missing.length} pacchetti senza file proprio).`);

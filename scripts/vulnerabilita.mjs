// Cerca le dipendenze Rust e npm negli archivi pubblici delle vulnerabilità, riuniti da
// OSV.dev (RustSec e GitHub Advisory). Invia solo nomi e versioni dei pacchetti pubblici.
// Le eccezioni sono in vulnerabilita-eccezioni.json, con motivo e scadenza.
import { readFileSync } from "node:fs";

const API = process.env.OSV_API ?? "https://api.osv.dev";
const EXCEPTIONS = process.env.OSV_ECCEZIONI ?? new URL("vulnerabilita-eccezioni.json", import.meta.url);

const packages = new Map();
const add = (ecosystem, name, version) => packages.set(`${ecosystem} ${name} ${version}`, { package: { ecosystem, name }, version });
for (const m of readFileSync("src-tauri/Cargo.lock", "utf8").replace(/\r/g, "").matchAll(/^name = "(.+)"\nversion = "(.+)"\nsource = "registry/gm)) add("crates.io", m[1], m[2]);
// Anche gli strumenti di sviluppo: girano sui computer che creano i pacchetti.
for (const [path, p] of Object.entries(JSON.parse(readFileSync("package-lock.json", "utf8")).packages)) {
  if (path && p.version) add("npm", p.name ?? path.replace(/^.*node_modules\//, ""), p.version);
}

/** Se l'archivio non risponde il controllo fallisce: non sapere non vuol dire essere al sicuro. */
async function ask(path, body) {
  for (let i = 1; ; i++) {
    try {
      const r = await fetch(API + path, { signal: AbortSignal.timeout(30000), ...(body && { method: "POST", body: JSON.stringify(body) }) });
      if (!r.ok) throw new Error(`${path}: risposta ${r.status}`);
      return await r.json();
    } catch (e) {
      if (i === 4) throw e;
      await new Promise((ok) => setTimeout(ok, i * 1000));
    }
  }
}

const found = [];
let queries = [...packages.values()];
while (queries.length) {
  const next = [];
  for (let i = 0; i < queries.length; i += 500) {
    const part = queries.slice(i, i + 500);
    const { results } = await ask("/v1/querybatch", { queries: part });
    if (results?.length !== part.length) throw new Error("Risposta incompleta dall'archivio");
    results.forEach((r, j) => {
      for (const v of r.vulns ?? []) found.push({ id: v.id, name: part[j].package.name, version: part[j].version });
      if (r.next_page_token) next.push({ ...part[j], page_token: r.next_page_token });
    });
  }
  queries = next;
}

const exceptions = JSON.parse(readFileSync(EXCEPTIONS, "utf8"));
for (const e of exceptions) {
  if (!e.id || !e.motivo?.trim() || !/^\d{4}-\d\d-\d\d$/.test(e.scade ?? "")) throw new Error(`Eccezione incompleta, servono id, motivo e scade: ${JSON.stringify(e)}`);
}
const today = new Date().toISOString().slice(0, 10);
const used = new Set();
const bad = [];
const details = new Map();
for (const f of found) {
  if (!details.has(f.id)) details.set(f.id, await ask(`/v1/vulns/${encodeURIComponent(f.id)}`));
  const v = details.get(f.id);
  if (v.withdrawn) continue;
  const line = `${f.name} ${f.version}: ${f.id}, ${v.summary ?? v.details?.split("\n")[0] ?? ""} (https://osv.dev/${f.id})`;
  const e = exceptions.find((x) => x.id === f.id || v.aliases?.includes(x.id));
  if (e) used.add(e);
  // "Non più mantenuto" non è una falla: si segnala senza bloccare.
  if (v.affected?.length && v.affected.every((a) => ["unmaintained", "notice"].includes(a.database_specific?.informational))) console.log(`Avviso: ${line}`);
  else if (!e) bad.push(line);
  else if (e.scade < today) bad.push(`${line}: eccezione scaduta il ${e.scade}`);
  else console.log(`Eccezione fino al ${e.scade}: ${line}. ${e.motivo}`);
}
for (const e of exceptions) if (!used.has(e)) console.log(`Eccezione non più necessaria: ${e.id}`);
if (bad.length) {
  console.error(["Dipendenze vulnerabili:", ...bad].join("\n  "));
  process.exit(1);
}
console.log(`${packages.size} dipendenze controllate, nessuna vulnerabilità aperta.`);

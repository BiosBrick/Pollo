// Il controllo delle vulnerabilità contro un finto archivio su questo computer.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";

const dir = mkdtempSync(join(tmpdir(), "osv-"));
const vulns = {
  "RUSTSEC-1": { id: "RUSTSEC-1", aliases: ["CVE-1"], summary: "falla", affected: [{ database_specific: { informational: null } }] },
  "RUSTSEC-2": { id: "RUSTSEC-2", summary: "abbandonato", affected: [{ database_specific: { informational: "unmaintained" } }] },
  "RUSTSEC-3": { id: "RUSTSEC-3", withdrawn: "2026-01-01T00:00:00Z" },
};
let hit = [];
let server;
before(async () => {
  server = createServer(async (q, r) => {
    let body = "";
    for await (const d of q) body += d;
    const id = q.url.split("/").pop();
    if (id !== "querybatch") return r.end(JSON.stringify(vulns[id]));
    // Il risultato arriva in due pagine, come fa OSV con gli elenchi lunghi.
    r.end(JSON.stringify({ results: JSON.parse(body).queries.map((x) => x.package.name !== "tauri" ? {} : x.page_token ? { vulns: hit.map((i) => ({ id: i })) } : { next_page_token: "2" }) }));
  }).listen(0, "127.0.0.1");
  await new Promise((ok) => server.once("listening", ok));
});
after(() => { server.close(); rmSync(dir, { recursive: true }); });

async function check(ids, exceptions = []) {
  hit = ids;
  const file = join(dir, "eccezioni.json");
  writeFileSync(file, JSON.stringify(exceptions));
  const p = spawn(process.execPath, ["scripts/vulnerabilita.mjs"], { env: { ...process.env, OSV_API: `http://127.0.0.1:${server.address().port}`, OSV_ECCEZIONI: file } });
  let out = "";
  for (const s of [p.stdout, p.stderr]) s.on("data", (d) => { out += d; });
  return { code: await new Promise((ok) => p.on("close", ok)), out };
}
const note = (scade) => [{ id: "CVE-1", motivo: "non usiamo quella funzione", scade }];

test("senza vulnerabilità passa", async () => assert.equal((await check([])).code, 0));
test("una dipendenza vulnerabile blocca", async () => {
  const r = await check(["RUSTSEC-1"]);
  assert.equal(r.code, 1);
  assert.match(r.out, /tauri [\d.]+: RUSTSEC-1, falla/);
});
test("un'eccezione scritta vale fino alla scadenza", async () => {
  assert.equal((await check(["RUSTSEC-1"], note("2999-01-01"))).code, 0);
  assert.equal((await check(["RUSTSEC-1"], note("2020-01-01"))).code, 1);
});
test("un'eccezione senza motivo non è valida", async () => assert.notEqual((await check([], [{ id: "CVE-1", scade: "2999-01-01" }])).code, 0));
test("abbandonati e avvisi ritirati non bloccano", async () => {
  const r = await check(["RUSTSEC-2", "RUSTSEC-3"]);
  assert.equal(r.code, 0);
  assert.match(r.out, /Avviso: .*RUSTSEC-2/);
});
test("le eccezioni del progetto sono complete", async () => assert.equal((await check([], JSON.parse(readFileSync("scripts/vulnerabilita-eccezioni.json", "utf8")))).code, 0));

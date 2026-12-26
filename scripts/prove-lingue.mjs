// Traduzioni, forme per quantità e messaggi senza dati per il registro dell'app.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import ts from "typescript";

const load = (path) => {
  const out = {};
  new Function("exports", ts.transpile(readFileSync(path, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 }))(out);
  return out;
};
const { choose, engineText, reader, shape, translate } = load("src/translate.ts");
const en = load("src/en.ts");
const it = load("src/lingue/it.ts");
const read = reader(Object.keys(en.ENGINE));

/** Una lingua inventata per la prova: poche parole, il resto si vede in inglese. */
const PL = `export const NAME = "Polski";
export const UI = { "Salva": "Zapisz", "{0} elementi": "{0} elementu" };
export const ENGINE = { "Accesso negato per {0}": "Odmowa dostępu: {0}" };
export const PLURALS = { "{0} elementi": { one: "{0} element", few: "{0} elementy", many: "{0} elementów" } };
`;

test("scelta della lingua", () => {
  assert.equal(choose("system", ["it-IT", "en"], ["it", "en"]), "it");
  assert.equal(choose("system", ["de-DE", "fr-CA"], ["it", "en", "fr"]), "fr");
  assert.equal(choose("system", ["pt-BR"], ["en", "pt", "pt-BR"]), "pt-BR");
  assert.equal(choose("system", ["ja"], ["it", "en"]), "en");
  assert.equal(choose("xx", ["it"], ["it", "en"]), "en");
});

test("una lingua è un solo file, e testi la controlla", () => {
  const dir = mkdtempSync(join(tmpdir(), "shellhen-lingue-"));
  try {
    const file = join(dir, "pl.ts");
    const check = (text) => { writeFileSync(file, text); return spawnSync(process.execPath, ["scripts/testi.mjs", file], { encoding: "utf8" }); };
    const ok = check(PL);
    assert.equal(ok.status, 0, ok.stderr);
    assert.match(ok.stdout, /pl\.ts: UI, \d+ testi da tradurre/);
    const pl = load(file);
    const say = (key, ...v) => translate(key, v, [pl, en], "pl");
    assert.equal(say("Salva"), "Zapisz");
    assert.equal(say("Chiudi"), "Close");
    assert.deepEqual([1, 3, 5, 22, 0].map((n) => say("{0} elementi", n)), ["1 element", "3 elementy", "5 elementów", "22 elementy", "0 elementów"]);
    // Un testo che manca segue le regole dell'inglese, non quelle della lingua scelta.
    assert.equal(say("{0} differenze", 1), "1 difference");
    assert.equal(engineText("web:22: Accesso negato per anna", read, [pl, en]), "web:22: Odmowa dostępu: anna");
    assert.equal(engineText("Accesso annullato", read, [pl, en]), "Sign-in canceled");
    for (const [bad, why] of [
      [PL.replace('"Salva"', '"Salvva"'), /non esiste più: Salvva/],
      [PL.replace("Odmowa dostępu: {0}", "Odmowa"), /parti variabili diverse: Accesso negato/],
      [PL.replace("few:", "two:"), /non ha la forma "two"/],
      [PL.replace('NAME = "Polski"', 'NAME = ""'), /manca NAME/],
    ]) {
      const r = check(bad);
      assert.equal(r.status, 1);
      assert.match(r.stderr, why);
    }
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("una cosa sola non è al plurale", () => {
  assert.equal(translate("{0} elementi", [1], [it], "it"), "1 elemento");
  assert.equal(translate("{0} elementi", [2], [it], "it"), "2 elementi");
  assert.equal(translate("{0} elementi", [1], [en], "en"), "1 item");
  assert.equal(translate("Salva", [], [it], "it"), "Salva");
});

test("messaggi del motore in inglese", () => {
  const eng = (t) => engineText(t, read, [en]);
  assert.equal(eng("a:22: La chiave di a:22 è cambiata"), "a:22: The key of a:22 has changed");
  assert.equal(eng("testo mai visto"), "testo mai visto");
  assert.equal(eng("Password non salvata. Portachiavi: chiuso"), "Password not saved. Keychain: chiuso");
});

test("nel registro non arrivano segreti", () => {
  const secrets = ["hunter2", "parola segreta 123", "anna@db.example.it:2222", "10.1.2.3", "/Users/anna/.ssh/id_rsa", "cat /etc/shadow", "root:$6$abc:19000"];
  const clean = (t, from) => { for (const s of secrets) assert.ok(!t.includes(s), `${s} in "${t}", da "${from}"`); return t; };
  // Ogni messaggio del motore, con un segreto in ogni parte variabile e davanti.
  for (const key of Object.keys(en.ENGINE)) {
    for (const s of secrets) {
      const text = key.replace(/\{\d\}/g, () => s);
      for (const t of [text, `${s}: ${text}`, `${text}; ${s}`]) clean(shape(t, read) ?? "", t);
    }
  }
  for (const s of secrets) assert.equal(shape(s, read), null);
  assert.equal(shape("db.example.it:22: Accesso negato per anna", read), "…: Accesso negato per …");
  assert.equal(shape("web:22: hunter2 Connection refused (os error 61)", read), "…(connection refused, os error 61)");
  assert.equal(shape("Non riuscito: cat: /segreti/hunter2: Permission denied", read), "Non riuscito: …(permission denied)");
  // Nel rapporto si traduce ciò che è rimasto.
  assert.equal(engineText("…: Accesso negato per …", read, [en]), "…: Access denied for …");
});

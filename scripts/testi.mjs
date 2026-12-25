// Controlla le traduzioni: ogni testo mostrato passa da tr() ed è in src/en.ts, ogni
// messaggio del motore ha una versione inglese, e i file di src/lingue sono validi.
//   npm run testi            tutte le lingue
//   npm run testi -- fr.ts   anche un file che sta altrove
import { readdirSync, readFileSync } from "node:fs";
import { basename } from "node:path";
import ts from "typescript";

// Su Windows git può scrivere i file con CRLF.
const read = (path) => readFileSync(path, "utf8").replace(/\r\n/g, "\n");
const load = (path) => {
  const out = {};
  new Function("exports", ts.transpile(read(path), { module: ts.ModuleKind.CommonJS }))(out);
  return out;
};

const { UI, ENGINE, PLURALS } = load("src/en.ts");
const errors = [];
const notes = [];
const used = new Set();
const holes = (s) => [...s.matchAll(/\{\d\}/g)].map((m) => m[0]).sort().join();

/** Forme per quantità: servono tutte quelle della lingua, e una frase può tacere il numero. */
function plurals(name, code, forms, texts) {
  const rules = new Intl.PluralRules(code);
  const needed = rules.resolvedOptions().pluralCategories;
  // Alcune lingue hanno una forma solo per i milioni: qui non serve.
  const common = new Set(Array.from({ length: 201 }, (_, n) => rules.select(n)));
  for (const [k, by] of Object.entries(forms ?? {})) {
    if (!(k in UI) || !holes(k)) { errors.push(`${name}: PLURALS di un testo che non c'è o senza numero: ${k}`); continue; }
    if (texts && !(k in texts)) errors.push(`${name}: in PLURALS ma non in UI: ${k}`);
    for (const c of Object.keys(by)) if (!needed.includes(c)) errors.push(`${name}: questa lingua non ha la forma "${c}": ${k}`);
    for (const c of common) if (c !== "other" && !(c in by)) notes.push(`${name}: manca la forma "${c}": ${k}`);
    for (const v of Object.values(by)) for (const h of holes(v).split(",")) if (h && !holes(k).split(",").includes(h)) errors.push(`${name}: parte variabile ${h} di troppo: ${v}`);
  }
}
for (const [k, v] of [...Object.entries(UI), ...Object.entries(ENGINE)]) if (holes(k) !== holes(v)) errors.push(`Parti variabili diverse: ${k}`);
plurals("en.ts", "en", PLURALS, UI);

for (const path of [...readdirSync("src/lingue").filter((n) => n.endsWith(".ts")).map((n) => `src/lingue/${n}`), ...process.argv.slice(2)]) {
  const name = basename(path);
  const code = name.replace(/\.ts$/, "");
  try {
    if (Intl.getCanonicalLocales(code)[0] !== code) throw 0;
  } catch {
    errors.push(`${name}: il nome del file dev'essere il codice della lingua, come fr.ts o pt-BR.ts`);
    continue;
  }
  const l = load(path);
  if (!l.NAME?.trim()) errors.push(`${name}: manca NAME, il nome della lingua`);
  for (const [part, base] of [["UI", UI], ["ENGINE", ENGINE]]) {
    if (!l[part]) { errors.push(`${name}: manca ${part}`); continue; }
    for (const [k, v] of Object.entries(l[part])) {
      if (!(k in base)) errors.push(`${name}: ${part} ha un testo che non esiste più: ${k}`);
      else if (!v.trim()) errors.push(`${name}: traduzione vuota: ${k}`);
      else if (holes(k) !== holes(v)) errors.push(`${name}: parti variabili diverse: ${k}`);
    }
    const missing = Object.keys(base).filter((k) => !(k in l[part]));
    // L'italiano è già nel codice; altrove un testo che manca si vede in inglese.
    if (code !== "it" && missing.length) notes.push(`${name}: ${part}, ${missing.length} testi da tradurre su ${Object.keys(base).length}, per esempio: ${missing[0]}`);
  }
  plurals(name, code, l.PLURALS, code === "it" ? null : l.UI);
}

for (const f of readdirSync("src").filter((n) => n.endsWith(".ts") && !["en.ts", "i18n.ts", "translate.ts"].includes(n))) {
  const file = ts.createSourceFile(f, read(`src/${f}`), ts.ScriptTarget.Latest, true);
  const walk = (x) => {
    let key = null;
    if (ts.isStringLiteralLike(x)) key = x.text;
    else if (ts.isTemplateExpression(x)) key = x.head.text + x.templateSpans.map((s, i) => `{${i}}${s.literal.text}`).join("");
    if (key !== null) {
      const p = x.parent;
      const wrapped = (ts.isTaggedTemplateExpression(p) && p.tag.getText() === "tr") || (ts.isCallExpression(p) && p.expression.getText() === "tr");
      const at = `${f}:${file.getLineAndCharacterOfPosition(x.getStart()).line + 1}`;
      if (key in UI) used.add(key);
      if (wrapped && !(key in UI)) errors.push(`${at} senza traduzione: ${key}`);
      // Lettere accentate o parole tipiche: è un testo italiano rimasto fuori.
      if (!wrapped && !(key in UI) && / /.test(key) && /[àèéìòù]|\b(di|il|la|le|un|una|per|non|con|del|della|nel|sul)\b/i.test(key)) errors.push(`${at} fuori da tr(): ${key}`);
    }
    ts.forEachChild(x, walk);
  };
  walk(file);
}
for (const k of Object.keys(UI)) if (!used.has(k)) errors.push(`Traduzione mai usata: ${k}`);

const known = Object.keys(ENGINE).map((k) => k.replace(/\{\d\}/g, "{}"));
for (const f of readdirSync("src-tauri/src").filter((n) => n.endsWith(".rs") && n !== "fuzz.rs")) {
  const code = read(`src-tauri/src/${f}`).split("#[cfg(test)]\nmod tests")[0]
    .replace(/^\s*\/\/.*$/gm, "")
    // Il menu di macOS ha già le due lingue; i testi di expect vanno solo nei log,
    // quelli di compile_error solo a chi compila. fuzz.rs contiene soltanto prove.
    .replace(/\bt\("[^"]*", "[^"]*"\)|\.expect\("[^"]*"\)|compile_error!\("[^"]*"\)/g, "");
  // Tutte le frasi del motore: tolti i comandi per il server, sono messaggi.
  for (const m of code.matchAll(/(?<!r#?)"((?:[^"\\]|\\[\s\S])*)"/g)) {
    const text = m[1].replace(/\\\n\s*/g, "").replace(/\\n/g, "\n").replace(/\\"/g, '"').replace(/\{[^{}]*\}/g, "{}");
    if (!/[àèéìòù]|\b(di|il|la|le|un|una|per|non|con|del|della|dal|nel|sul|troppo|troppi)\b|^[A-ZÈ][a-zà-ù]+ [a-zà-ù]/i.test(text)) continue;
    if (/^[\s{}:,.]*$|^~\/\.ssh/.test(text)) continue;
    if (/:[is]:/.test(text)) continue;
    // Comandi per la shell del server.
    if (/^exec sh -c |"\$f"/.test(text)) continue;
    // Comandi di FTP, e ciò che si cerca nelle risposte.
    if (/^(AUTH TLS|SITE .*|OPTS UTF8 ON|PROT P|TYPE I|too many|not allowed|not permitted)$/.test(text)) continue;
    // Nomi riservati di Windows.
    if (/^[A-Z]{3}$/.test(text)) continue;
    const core = text.replace(/^[\s{}]+/, "");
    const seen = known.some((k) => k.includes(core) || k === text || k.replace(/^\{\}: \{\}/, "{}") === text || new RegExp(`^${k.replace(/[.*+?^$()|[\]\\]/g, "\\$&").replace(/\{\}/g, "[\\s\\S]*")}$`).test(text));
    if (!seen) errors.push(`${f} messaggio senza traduzione: ${text}`);
  }
}
if (notes.length) console.log(notes.join("\n"));
if (errors.length) {
  console.error(errors.join("\n"));
  process.exit(1);
}
console.log(`${readdirSync("src/lingue").filter((n) => n.endsWith(".ts")).length + 1} lingue, ${Object.keys(UI).length} testi e ${Object.keys(ENGINE).length} messaggi del motore.`);

// Controlla le traduzioni: ogni testo mostrato passa da tr() ed è nel dizionario,
// e ogni messaggio del motore ha una versione inglese.
import { readdirSync, readFileSync } from "node:fs";
import ts from "typescript";

// Su Windows git può scrivere i file con CRLF.
const read = (path) => readFileSync(path, "utf8").replace(/\r\n/g, "\n");

const out = {};
new Function("exports", ts.transpile(read("src/en.ts"), { module: ts.ModuleKind.CommonJS }))(out);
const { UI, ENGINE } = out;
const errors = [];
const used = new Set();
const holes = (s) => [...s.matchAll(/\{\d\}/g)].map((m) => m[0]).sort().join();
for (const [k, v] of [...Object.entries(UI), ...Object.entries(ENGINE)]) if (holes(k) !== holes(v)) errors.push(`Parti variabili diverse: ${k}`);

for (const f of readdirSync("src").filter((n) => n.endsWith(".ts") && !["en.ts", "i18n.ts"].includes(n))) {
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
for (const f of readdirSync("src-tauri/src").filter((n) => n.endsWith(".rs"))) {
  const code = read(`src-tauri/src/${f}`).split("#[cfg(test)]\nmod tests")[0]
    .replace(/^\s*\/\/.*$/gm, "")
    // Il menu di macOS ha già le due lingue; i testi di expect vanno solo nei log.
    .replace(/\bt\("[^"]*", "[^"]*"\)|\.expect\("[^"]*"\)/g, "");
  // Tutte le frasi del motore: tolti i comandi per il server, sono messaggi.
  for (const m of code.matchAll(/(?<!r#?)"((?:[^"\\]|\\[\s\S])*)"/g)) {
    const text = m[1].replace(/\\\n\s*/g, "").replace(/\\n/g, "\n").replace(/\\"/g, '"').replace(/\{[^{}]*\}/g, "{}");
    if (!/[àèéìòù]|\b(di|il|la|le|un|una|per|non|con|del|della|dal|nel|sul|troppo|troppi)\b|^[A-ZÈ][a-zà-ù]+ [a-zà-ù]/i.test(text)) continue;
    if (/^[\s{}:,.]*$|^~\/\.ssh/.test(text)) continue;
    if (/:[is]:/.test(text)) continue;
    const core = text.replace(/^[\s{}]+/, "");
    const seen = known.some((k) => k.includes(core) || k === text || k.replace(/^\{\}: \{\}/, "{}") === text || new RegExp(`^${k.replace(/[.*+?^$()|[\]\\]/g, "\\$&").replace(/\{\}/g, "[\\s\\S]*")}$`).test(text));
    if (!seen) errors.push(`${f} messaggio senza traduzione: ${text}`);
  }
}
if (errors.length) {
  console.error(errors.join("\n"));
  process.exit(1);
}
console.log(`${Object.keys(UI).length} testi e ${Object.keys(ENGINE).length} messaggi del motore tradotti.`);

// Lingue: nel codice i testi sono in italiano e fanno da chiave per le traduzioni.
import { ENGINE, UI } from "./en";
import { settings } from "./settings";

/** Fissata all'avvio: cambia ricaricando la finestra. */
export const lang: "it" | "en" =
  settings.language === "system" ? (navigator.language.toLowerCase().startsWith("it") ? "it" : "en") : settings.language;

/** Per date e orari: in inglese vale la variante del sistema, se è inglese. */
export const locale = lang === "it" ? "it" : navigator.language.startsWith("en") ? navigator.language : "en-GB";
document.documentElement.lang = lang;

const fill = (text: string, values: unknown[]) => text.replace(/\{(\d)\}/g, (_, i) => String(values[+i]));

/** Traduce un testo: tr("Salva") oppure tr`Eliminare ${nome}?`. */
export function tr(text: string): string;
export function tr(parts: TemplateStringsArray, ...values: unknown[]): string;
export function tr(text: string | TemplateStringsArray, ...values: unknown[]): string {
  const key = typeof text === "string" ? text : text.reduce((a, p, i) => `${a}{${i - 1}}${p}`);
  const out = lang === "en" ? UI[key] ?? key : key;
  return typeof text === "string" ? out : fill(out, values);
}

let patterns: [RegExp, string][] | null = null;

/** Traduce un messaggio del motore, che arriva già composto. */
export function engine(message: unknown): string {
  const text = String(message);
  if (lang === "it") return text;
  if (ENGINE[text]) return ENGINE[text];
  patterns ??= Object.entries(ENGINE)
    .filter(([k]) => /\{\d\}/.test(k))
    // Prima i modelli con più testo fisso: sono i più precisi.
    .sort(([a], [b]) => b.length - a.length)
    .map(([k, v]) => [new RegExp(`^${k.replace(/[.*+?^$()|[\]\\]/g, "\\$&").replace(/\{\d\}/g, "([\\s\\S]*?)")}$`), v]);
  const find = (open: boolean) => {
    for (const [r, v] of patterns!) {
      const m = r.source.startsWith("^(") === open ? r.exec(text) : null;
      // Un messaggio può contenerne altri; le parole singole sono nomi.
      if (m) return fill(v, m.slice(1).map((x) => (x.includes(" ") ? x.split("; ").map(engine).join("; ") : x)));
    }
  };
  const sure = find(false);
  if (sure) return sure;
  // "host:porta: messaggio" oppure "percorso: messaggio".
  const [, before, rest] = /^(.*?: )([\s\S]+)$/.exec(text) ?? [];
  if (rest && engine(rest) !== rest) return before + engine(rest);
  return find(true) ?? text;
}

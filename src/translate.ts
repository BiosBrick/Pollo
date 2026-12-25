// Regole delle traduzioni, uguali per tutte le lingue e provate senza una finestra.
// La chiave è sempre il testo italiano; {0}, {1}… sono le parti variabili.

type Category = Intl.LDMLPluralRule;
/** Un file di lingua: src/en.ts, oppure src/lingue/<codice>.ts. */
export interface Language {
  /** Nome della lingua, scritto in quella lingua. */
  NAME: string;
  /** Testi dell'interfaccia. */
  UI: Record<string, string>;
  /** Messaggi del motore. */
  ENGINE: Record<string, string>;
  /** Forme per quantità dei testi che contengono un numero; quella "other" sta in UI. */
  PLURALS?: Record<string, Partial<Record<Category, string>>>;
}

export const fill = (text: string, values: unknown[]) => text.replace(/\{(\d)\}/g, (_, i) => String(values[+i]));

/** Lingua da usare: quella scelta, altrimenti la prima del sistema che c'è, altrimenti l'inglese. */
export function choose(wanted: string, system: readonly string[], known: string[]): string {
  for (const w of wanted === "system" ? system : [wanted]) {
    const tag = w.toLowerCase();
    const found = known.find((k) => k.toLowerCase() === tag) ?? known.find((k) => k.toLowerCase() === tag.split("-")[0]);
    if (found) return found;
  }
  return "en";
}

/** Traduce una chiave. `languages`: prima quella scelta, poi l'inglese. */
export function translate(key: string, values: unknown[], languages: Language[], code: string): string {
  for (const l of languages) {
    const forms = l.PLURALS?.[key];
    const n = forms && values.find((v) => typeof v === "number");
    // Le regole sono della lingua di quel file, che può essere l'inglese al posto di una mancante.
    const form = typeof n === "number" ? forms![new Intl.PluralRules(l === languages[0] ? code : "en").select(n)] : undefined;
    const text = form ?? l.UI[key];
    if (text !== undefined) return values.length ? fill(text, values) : text;
  }
  return values.length ? fill(key, values) : key;
}

/** Un messaggio del motore, scomposto nel suo testo fisso e nei valori. */
export interface Message {
  /** Ciò che viene prima, es. "host:porta: ". */
  before: string;
  key: string;
  values: string[];
}

/** Riconosce i messaggi del motore, che arrivano già composti. */
export function reader(keys: string[]) {
  const known = new Set(keys);
  const patterns = keys
    .filter((k) => /\{\d\}/.test(k))
    // Prima i modelli con più testo fisso: sono i più precisi.
    .sort((a, b) => b.length - a.length)
    .map((k): [RegExp, string, number[]] => [
      new RegExp(`^${k.replace(/[.*+?^$()|[\]\\]/g, "\\$&").replace(/\{\d\}/g, "([\\s\\S]*?)")}$`), k, [...k.matchAll(/\{(\d)\}/g)].map((m) => +m[1])]);
  const find = (text: string, open: boolean): Message | null => {
    for (const [r, key, holes] of patterns) {
      const m = r.source.startsWith("^(") === open ? r.exec(text) : null;
      if (!m) continue;
      const values: string[] = [];
      holes.forEach((n, i) => { values[n] = m[i + 1]; });
      return { before: "", key, values };
    }
    return null;
  };
  return function read(text: string): Message | null {
    if (known.has(text)) return { before: "", key: text, values: [] };
    const sure = find(text, false);
    if (sure) return sure;
    // "host:porta: messaggio" oppure "percorso: messaggio".
    const [, before, rest] = /^(.*?: )([\s\S]+)$/.exec(text) ?? [];
    const inner = rest ? read(rest) : null;
    return inner ? { ...inner, before: before + inner.before } : find(text, true);
  };
}

export function engineText(text: string, read: (t: string) => Message | null, languages: Language[]): string {
  const m = read(text);
  if (!m) return text;
  const out = languages.find((l) => l.ENGINE[m.key] !== undefined)?.ENGINE[m.key] ?? m.key;
  return m.before + fill(out, m.values.map((v) =>
    // Un valore può essere un altro messaggio; le parole singole sono nomi.
    v.includes(" ") ? v.split("; ").map((t) => engineText(t, read, languages)).join("; ") : v));
}

/** Cause tecniche che si possono scrivere in un registro: testi fissi, senza dati. */
const CAUSES = [
  "connection refused", "timed out", "connection reset", "broken pipe", "no route to host", "network is unreachable", "failed to lookup address",
  "permission denied", "no such file", "no common", "unexpected eof", "early eof", "no space left", "disconnected", "handshake", "invalid key",
];

/**
 * Lo stesso messaggio senza dati della persona: resta il testo scritto nel
 * programma, ogni valore diventa "…". `null` se non si riconosce niente.
 */
export function shape(text: string, read: (t: string) => Message | null): string | null {
  const m = read(text);
  if (m) return (m.before && "…: ") + fill(m.key, m.values.map((v) => (v.includes(" ") ? v.split("; ").map((t) => shape(t, read) ?? "…").join("; ") : "…")));
  const low = text.toLowerCase();
  const code = /\(os error (\d{1,5})\)/.exec(text)?.[1];
  const found = [...CAUSES.filter((c) => low.includes(c)), ...(code ? [`os error ${code}`] : [])];
  return found.length ? `…(${found.join(", ")})` : null;
}

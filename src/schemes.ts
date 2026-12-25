// Schemi di colori portati da altri programmi: Windows Terminal, iTerm2 e base16.
// Un file con errori si rifiuta intero, dicendo quale colore non va.
import { tr } from "./i18n";

/** Tutti i colori di uno schema, nell'ordine in cui si mostrano. */
export const COLORS = [
  "background", "foreground", "cursor", "selectionBackground",
  "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
  "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite",
] as const;
export type Color = (typeof COLORS)[number];
export type Colors = Record<Color, string>;
export interface Scheme { name: string; theme: Colors }

const ANSI = COLORS.slice(4);

function hex(v: unknown): string | null {
  const m = typeof v === "string" ? /^#?([\da-f]{3}|[\da-f]{6})$/i.exec(v.trim()) : null;
  if (!m) return null;
  return `#${m[1].length === 3 ? m[1].replace(/./g, "$&$&") : m[1]}`.toLowerCase();
}

const rgb = (c: string) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16));

/** Contrasto tra due colori secondo le WCAG: da 1 (uguali) a 21 (bianco e nero). */
export function contrast(a: string, b: string): number {
  const light = (c: string) => {
    const [r, g, z] = rgb(c).map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * z;
  };
  const [x, y] = [light(a), light(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** Sotto 4,5 le WCAG considerano faticoso leggere un testo di dimensione normale. */
export const hardToRead = (t: { background?: string; foreground?: string }) => contrast(t.background!, t.foreground!) < 4.5;

/** Legge i colori con `get`; cursore e selezione possono mancare. */
function build(name: string, keys: Record<Color, string>, get: (key: string) => string | null | undefined): Scheme {
  const theme = {} as Colors;
  for (const c of COLORS) {
    const v = get(keys[c]);
    if (v) theme[c] = v;
    else if (v === undefined && c === "cursor") theme.cursor = theme.foreground;
    else if (v === undefined && c === "selectionBackground") {
      const [bg, fg] = [rgb(theme.background), rgb(theme.foreground)];
      theme[c] = `#${bg.map((b, i) => Math.round(b * 0.75 + fg[i] * 0.25).toString(16).padStart(2, "0")).join("")}`;
    } else throw tr`${name}: manca un colore o non è valido (${keys[c]}).`;
  }
  return { name, theme };
}

/** Windows Terminal: uno schema, un elenco, o l'intero file delle impostazioni. */
function windowsTerminal(text: string, fallback: string): Scheme[] {
  let data: any;
  try {
    // Quel programma ammette commenti e virgole finali; le stringhe non si toccano.
    data = JSON.parse(text
      .replace(/("(?:\\.|[^"\\])*")|\/\/.*|\/\*[\s\S]*?\*\//g, (_, s) => s ?? "")
      .replace(/("(?:\\.|[^"\\])*")|,(?=\s*[}\]])/g, (_, s) => s ?? ""));
  } catch {
    throw tr("Il file JSON è danneggiato o incompleto.");
  }
  const list: any[] = Array.isArray(data) ? data : Array.isArray(data?.schemes) ? data.schemes : [data];
  if (!list.length) throw tr("Nel file non ci sono schemi di colori.");
  const special: Record<string, string> = { cursor: "cursorColor", magenta: "purple", brightMagenta: "brightPurple" };
  const keys = Object.fromEntries(COLORS.map((c) => [c, special[c] ?? c])) as Record<Color, string>;
  return list.map((s) => {
    if (!s || typeof s !== "object") throw tr("Nel file non ci sono schemi di colori.");
    return build(typeof s.name === "string" && s.name.trim() ? s.name.trim() : fallback, keys, (k) => (s[k] === undefined ? undefined : hex(s[k])));
  });
}

/** iTerm2: componenti da 0 a 1, anche nello spazio colore Display P3. */
function iterm(text: string, name: string): Scheme[] {
  const found = new Map([...text.matchAll(/<key>([^<]+)<\/key>\s*<dict>([\s\S]*?)<\/dict>/g)].map((m) => [m[1].trim(), m[2]]));
  const keys = Object.fromEntries([
    ["background", "Background Color"], ["foreground", "Foreground Color"], ["cursor", "Cursor Color"], ["selectionBackground", "Selection Color"],
    ...ANSI.map((c, i) => [c, `Ansi ${i} Color`]),
  ]) as Record<Color, string>;
  return [build(name, keys, (k) => {
    const d = found.get(k) ?? found.get(`${k} (Dark)`);
    if (d === undefined) return undefined;
    const part = (n: string) => parseFloat(new RegExp(`<key>${n} Component</key>\\s*<(?:real|integer)>([^<]+)<`).exec(d)?.[1] ?? "");
    let v = ["Red", "Green", "Blue"].map(part);
    // Un valore appena fuori scala è normale, uno assurdo è un errore.
    if (!v.every((x) => x >= -1 && x <= 2)) return null;
    if (/<string>P3<\/string>/.test(d)) v = p3(v);
    return `#${v.map((x) => Math.round(Math.min(1, Math.max(0, x)) * 255).toString(16).padStart(2, "0")).join("")}`;
  })];
}

/** Da Display P3 a sRGB, lo spazio in cui disegna il terminale. */
function p3(v: number[]): number[] {
  const [r, g, b] = v.map((x) => (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4));
  return [1.22494 * r - 0.22494 * g, -0.04206 * r + 1.04206 * g, -0.01964 * r - 0.07864 * g + 1.09827 * b]
    .map((x) => (x <= 0.0031308 ? x * 12.92 : 1.055 * x ** (1 / 2.4) - 0.055));
}

/** base16: 16 colori con un ruolo fisso, da cui si ricavano quelli del terminale. */
function base16(text: string, fallback: string): Scheme[] {
  const line = (k: string) => new RegExp(`^\\s*${k}\\s*:\\s*(.*?)\\s*$`, "im").exec(text)?.[1];
  const plain = (v: string) => (/^(["'])(.*?)\1/.exec(v)?.[2] ?? v.replace(/\s+#.*$/, "")).trim();
  const roles = ["00", "05", "05", "02", "00", "08", "0B", "0A", "0D", "0E", "0C", "05", "03", "08", "0B", "0A", "0D", "0E", "0C", "07"];
  const keys = Object.fromEntries(COLORS.map((c, i) => [c, `base${roles[i]}`])) as Record<Color, string>;
  return [build(plain(line("scheme") ?? line("name") ?? "") || fallback, keys, (k) => {
    const v = line(k);
    return v === undefined ? null : hex(plain(v));
  })];
}

/** Riconosce il formato dal contenuto. L'errore è un messaggio da mostrare. */
export function parseSchemes(text: string, file: string): Scheme[] {
  const name = file.replace(/\.[^.]+$/, "") || file;
  const body = text.replace(/^\uFEFF/, "").trim();
  if (body.startsWith("bplist")) throw tr("Questo file è in formato binario: esporta di nuovo lo schema da iTerm2.");
  if (/<plist[\s>]/.test(body)) return iterm(body, name);
  if (/^\s*["']?base0[\da-f]["']?\s*:/im.test(body) && !body.startsWith("{")) return base16(body, name);
  if (/^([[{]|\/[/*])/.test(body)) return windowsTerminal(body, name);
  throw tr("Formato non riconosciuto. Puoi importare schemi di Windows Terminal, iTerm2 e base16.");
}

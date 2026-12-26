// Evidenziazione: colora errori, indirizzi e parole scelte senza toccare il testo,
// che copiato o registrato resta com'è. Si guardano solo le righe sullo schermo e
// non più di otto volte al secondo: un output enorme non costa di più di uno breve.
// Le parole della persona sono testo, mai espressioni regolari: nessuna può bloccare l'app.
import type { IDecoration, Terminal } from "@xterm/xterm";
import { contrast } from "./schemes";

export const HUES = ["yellow", "red", "green", "cyan", "blue", "magenta"] as const;
export type Hue = (typeof HUES)[number];
export interface Word { text: string; color: Hue }
export type Palette = { background?: string } & Partial<Record<Hue, string>>;
export interface Rules { ready: string[]; words: Word[]; theme: Palette }

export const MAX_WORDS = 100;
export const MAX_LENGTH = 100;
const MAX_MARKS = 400;
const EVERY = 120;

type Span = [from: number, to: number];
/** Tutte le ripetizioni hanno un limite: il tempo cresce solo con la lunghezza del testo. */
const find = (re: RegExp, ok: (s: string) => boolean = () => true) => (text: string): Span[] => {
  const out: Span[] = [];
  for (const m of text.matchAll(re)) {
    // Il primo gruppo è ciò che precede, il secondo la parte da colorare.
    const from = m.index + m[1].length;
    if (ok(m[2])) out.push([from, from + m[2].length]);
  }
  return out;
};
const v6 = (s: string) => (s.includes("::") ? /[\da-f]/i.test(s) && s.indexOf("::") === s.lastIndexOf("::") : /^([\da-f]{1,4}:){7}[\da-f]{1,4}$/i.test(s));
/** Regole pronte, dalla più importante: dove due si toccano vince la prima. */
export const READY: Record<string, { color: Hue; find: (text: string) => Span[] }> = {
  error: { color: "red", find: find(/(^|[^\w])((?:errors?|errore|errori|err|fail(?:ed|ure|ures|s)?|fatal|critical|panic|exceptions?|denied|refused|segfault|emerg)(?!\w))/gi) },
  warning: { color: "yellow", find: find(/(^|[^\w])((?:warn(?:ings?)?|avvis[oi]|attenzione|deprecated)(?!\w))/gi) },
  ip: { color: "cyan", find: (t) => [
    ...find(/(^|[^\w.])((?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?::\d{1,5}|\/\d{1,2})?(?!\w|\.\d))/g)(t),
    ...find(/(^|[^\w:.])([\da-f]{0,4}(?::[\da-f]{0,4}){2,7}(?![\w:]))/gi, v6)(t)] },
  date: { color: "blue", find: find(/(^|[^\w:.-])((?:\d{4}-\d\d-\d\d(?:[T ]\d\d:\d\d(?::\d\d(?:[.,]\d{1,9})?)?(?:Z|[+-]\d\d:?\d\d)?)?|\d{1,2}\/(?:\d{1,2}|[A-Z][a-z]{2})\/\d{4}(?::\d\d:\d\d:\d\d)?|[A-Z][a-z]{2} [ \d]\d \d\d:\d\d:\d\d|\d\d:\d\d:\d\d(?:[.,]\d{1,9})?)(?![\w:]))/g) },
};

const mix = (a: string, b: string, k: number) =>
  `#${[1, 3, 5].map((i) => Math.round(parseInt(a.slice(i, i + 2), 16) * (1 - k) + parseInt(b.slice(i, i + 2), 16) * k).toString(16).padStart(2, "0")).join("")}`;
/** Il più leggibile tra bianco e nero: sopra qualunque colore il contrasto supera 4,5. */
const ink = (bg: string) => (contrast(bg, "#ffffff") > contrast(bg, "#000000") ? "#ffffff" : "#000000");
/** Il colore dello schema, spostato verso il bianco o il nero finché si legge bene sul suo sfondo. */
export function readable(color: string, bg: string): string {
  let c = color;
  for (let k = 0.15; contrast(c, bg) < 4.5 && k < 1.1; k += 0.15) c = mix(color, ink(bg), Math.min(1, k));
  return c;
}

/** Colori di una parola: sfondo pieno, per vederla anche dove il programma usa colori suoi. */
export const wordColors = (theme: Palette, color: Hue) => {
  const bg = theme[color] ?? "#ffd23f";
  return { bg, fg: ink(bg) };
};

/** Ciò che arriva dal file delle impostazioni può essere stato scritto a mano. */
export const cleanWords = (list: unknown): Word[] =>
  (Array.isArray(list) ? list : [])
    .filter((w): w is Word => typeof w?.text === "string" && !!w.text.trim() && w.text.length <= MAX_LENGTH && HUES.includes(w.color))
    .slice(0, MAX_WORDS);

interface Mark { from: number; to: number; fg: string; bg?: string; ready: boolean }

export class Marks {
  private shown = new Map<string, IDecoration>();
  private timer = 0;
  /** Lo schermo è cambiato dall'ultimo sguardo. */
  private dirty = false;
  private top = -1;
  private ready: { fg: string; find: (text: string) => Span[] }[] = [];
  private words: RegExp | null = null;
  private colors = new Map<string, { bg: string; fg: string }>();

  constructor(private term: Terminal, private rules: () => Rules, private visible: () => boolean = () => true) {
    const touch = () => { this.dirty = true; this.soon(); };
    term.onWriteParsed(touch);
    term.onResize(touch);
    // Scorrendo indietro, o tornando su una scheda nascosta, si ridisegna senza che arrivi testo.
    term.onRender(() => { if (this.dirty || term.buffer.active.viewportY !== this.top) this.soon(); });
    this.refresh();
  }

  /** Regole o colori sono cambiati. */
  refresh() {
    const { ready, words, theme } = this.rules();
    this.clear();
    this.ready = Object.entries(READY).filter(([k]) => ready.includes(k))
      .map(([, r]) => ({ fg: readable(theme[r.color] ?? "#888888", theme.background ?? "#000000"), find: r.find }));
    // La prima vince: le parole della connessione vengono prima di quelle generali.
    this.colors = new Map([...words].reverse().map((w) => [w.text.toLowerCase(), wordColors(theme, w.color)]));
    // Le più lunghe per prime: "errore disco" vince su "errore".
    const all = [...this.colors.keys()].sort((a, b) => b.length - a.length).map((t) => t.replace(/[.*+?^${}()|[\]\\/-]/g, "\\$&"));
    this.words = all.length ? new RegExp(all.join("|"), "gi") : null;
    this.dirty = true;
    this.soon();
  }

  dispose() {
    clearTimeout(this.timer);
    this.timer = -1;
    this.clear();
  }

  private clear() {
    for (const d of this.shown.values()) d.marker.dispose();
    this.shown.clear();
  }

  private soon() {
    if (!this.timer && (this.words || this.ready.length)) this.timer = window.setTimeout(() => { this.timer = 0; this.look(); }, EVERY);
  }

  /** Righe sullo schermo, unendo quelle andate a capo; per ogni carattere, la cella in cui sta. */
  private *lines(): Generator<{ text: string; cells: number[] }> {
    const b = this.term.buffer.active;
    const { cols, rows } = this.term;
    let y = b.viewportY;
    const end = Math.min(b.length, y + rows);
    // Una parola può cominciare appena sopra lo schermo.
    for (let i = 0; i < 3 && y > 0 && b.getLine(y)?.isWrapped; i++) y--;
    let text = "";
    let cells: number[] = [];
    const cell = b.getNullCell();
    for (; y < end; y++) {
      const line = b.getLine(y);
      if (!line) break;
      if (!line.isWrapped && text) { yield { text, cells }; text = ""; cells = []; }
      const plain = line.translateToString(false, 0, cols);
      if (plain.length === cols && /^[ -~]*$/.test(plain)) {
        text += plain;
        for (let x = 0; x < cols; x++) cells.push(y * cols + x);
        continue;
      }
      for (let x = 0; x < cols; x++) {
        const c = line.getCell(x, cell);
        if (!c || !c.getWidth()) continue;
        const s = c.getChars() || " ";
        text += s;
        for (let i = 0; i < s.length; i++) cells.push(y * cols + x);
      }
    }
    if (text) yield { text, cells };
  }

  private marks(text: string): Mark[] {
    const out: Mark[] = [];
    const taken = new Uint8Array(text.length);
    const add = (from: number, to: number, fg: string, bg?: string) => {
      for (let i = from; i < to; i++) if (taken[i]) return;
      taken.fill(1, from, to);
      out.push({ from, to, fg, bg, ready: !bg });
    };
    if (this.words) for (const m of text.matchAll(this.words)) {
      const c = this.colors.get(m[0].toLowerCase());
      if (c) add(m.index, m.index + m[0].length, c.fg, c.bg);
    }
    for (const r of this.ready) for (const [from, to] of r.find(text)) add(from, to, r.fg);
    return out;
  }

  /** Il programma ha già scelto un colore per questa cella? */
  private plain(at: number) {
    const { cols } = this.term;
    const c = this.term.buffer.active.getLine(Math.floor(at / cols))?.getCell(at % cols);
    return !!c && c.isFgDefault() && c.isBgDefault() && !c.isInverse();
  }

  private look() {
    if (!this.visible()) return;
    const b = this.term.buffer.active;
    this.dirty = false;
    this.top = b.viewportY;
    // I programmi a tutto schermo restano come li hanno disegnati i loro autori.
    if (b.type !== "normal") return this.clear();
    const { cols } = this.term;
    const now = b.baseY + b.cursorY;
    // Lo storico pieno fa scorrere le righe: la posizione giusta la sa il segnaposto.
    const old = new Map<string, IDecoration>();
    for (const [k, d] of this.shown) if (!d.isDisposed && d.marker.line >= 0) old.set(`${d.marker.line}:${k.slice(k.indexOf(":") + 1)}`, d);
    const next = new Map<string, IDecoration>();
    for (const { text, cells } of this.lines()) {
      if (next.size >= MAX_MARKS) break;
      for (const m of this.marks(text)) {
        if (m.ready && !this.plain(cells[m.from])) continue;
        // Una parola a cavallo di due righe diventa due pezzi.
        for (let i = m.from; i < m.to && next.size < MAX_MARKS;) {
          const y = Math.floor(cells[i] / cols);
          let j = i;
          while (j + 1 < m.to && Math.floor(cells[j + 1] / cols) === y) j++;
          const x = cells[i] % cols;
          // Se dopo c'è un'altra cella della stessa riga, comprende anche la metà vuota dei caratteri larghi.
          const last = cells[j + 1] !== undefined && Math.floor(cells[j + 1] / cols) === y ? cells[j + 1] % cols : (cells[j] % cols) + 1;
          const width = Math.max(1, last - x);
          const key = `${y}:${x}:${width}:${m.fg}:${m.bg ?? ""}`;
          const had = old.get(key);
          if (had) { next.set(key, had); old.delete(key); }
          else {
            const marker = this.term.registerMarker(y - now);
            const d = marker && this.term.registerDecoration({ marker, x, width, foregroundColor: m.fg, backgroundColor: m.bg });
            if (d) next.set(key, d);
          }
          i = j + 1;
        }
      }
    }
    const kept = new Set(next.values());
    for (const d of this.shown.values()) if (!kept.has(d)) d.marker.dispose();
    this.shown = next;
  }
}

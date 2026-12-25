// Log di più server in un solo elenco ordinato per ora, con un limite alla memoria.

/** Riga dal motore. */
export interface Raw {
  /** Millisecondi secondo l'orologio del server. */
  at: number | null;
  level: number | null;
  text: string;
  aside: boolean;
}
export interface Row {
  /** Ora corretta secondo l'orologio di questo computer. */
  at: number;
  source: number;
  /** Gravità come in syslog: 3 errore, 4 avviso, 6 normale. */
  level: number;
  text: string;
  /** Un messaggio dell'app o del programma che legge, non del log. */
  aside: boolean;
  /** Risultato dell'ultimo filtro, per non ricontrollare le righe già viste. */
  hit?: [turn: number, yes: boolean];
}

const MONTHS = "JanFebMarAprMayJunJulAugSepOctNovDec";
const month = (m: string) => { const i = MONTHS.indexOf(m); return i < 0 || i % 3 ? NaN : i / 3; };
const offset = (z: string) => { const m = /([+-])(\d\d):?(\d\d)/.exec(z); return m ? (m[1] === "-" ? -1 : 1) * (+m[2] * 60 + +m[3]) : 0; };

/** Ora scritta all'inizio della riga, nei formati più comuni. `zone`: fuso del server in
 *  minuti, per quelli che non lo dicono; `now`: per l'anno, che syslog non scrive. */
export function timeOf(text: string, zone: number, now: number): number | null {
  let m = /^\W{0,2}(\d{4})[-/](\d\d)[-/](\d\d)[T ](\d\d):(\d\d):(\d\d)(?:[.,](\d{1,9}))?\s?(Z\b|[+-]\d\d:?\d\d\b)?/.exec(text);
  if (m) return Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]) + (m[7] ? +`0.${m[7]}` * 1000 : 0) - (m[8] ? offset(m[8]) : zone) * 60000;
  m = /^(?:<\d+>)?([A-Z][a-z]{2}) {1,2}(\d{1,2}) (\d\d):(\d\d):(\d\d)\b/.exec(text);
  if (m) {
    const at = (year: number) => Date.UTC(year, month(m![1]), +m![2], +m![3], +m![4], +m![5]) - zone * 60000;
    const year = new Date(now).getUTCFullYear();
    // A gennaio le righe di dicembre sono dell'anno prima, e viceversa sul confine.
    const t = [year + 1, year, year - 1].map(at).find((x) => x < now + 86400_000);
    return t === undefined || Number.isNaN(t) ? null : t;
  }
  m = /^.{0,200}?\[(\d\d)\/([A-Z][a-z]{2})\/(\d{4}):(\d\d):(\d\d):(\d\d) ([+-]\d{4})\]/.exec(text);
  if (!m) return null;
  const t = Date.UTC(+m[3], month(m[2]), +m[1], +m[4], +m[5], +m[6]) - offset(m[7]) * 60000;
  return Number.isNaN(t) ? null : t;
}

/** Gravità dalle parole della riga, quando il registro non la dice. */
export function levelOf(text: string): number {
  const m = /\b(emerg|alert|crit|critical|fatal|panic|error|err|severe|warn|warning)\b/i.exec(text.slice(0, 300))?.[1].toLowerCase();
  return !m ? 6 : m.startsWith("warn") ? 4 : m.startsWith("err") || m === "severe" ? 3 : 2;
}

/** Scarto di un orologio, e di quanto la misura può sbagliare, in millisecondi. */
export interface Skew {
  offset: number;
  slack: number;
}
const clear = (d: number, slack: number) => Math.abs(d) > 2000 + slack;

/** Orologi che non vanno d'accordo. Fa fede la maggioranza, contando questo computer:
 *  se quello diverso è il suo, `mine` dice di quanto. */
export function clocks(all: Map<string, Skew>): { mine: number; off: Map<string, number> } {
  const sorted = [{ offset: 0, slack: 0 }, ...all.values()].sort((a, b) => a.offset - b.offset);
  const mid = (sorted.length - 1) / 2;
  const [a, b] = [sorted[Math.floor(mid)], sorted[Math.ceil(mid)]];
  // Con un pari merito vale quello più vicino a questo computer.
  const ref = Math.abs(a.offset) <= Math.abs(b.offset) ? a : b;
  const off = new Map([...all].filter(([, s]) => clear(s.offset - ref.offset, s.slack + ref.slack)).map(([id, s]) => [id, s.offset - ref.offset]));
  return { mine: clear(ref.offset, ref.slack) ? -ref.offset : 0, off };
}

export interface Filter {
  text: string;
  /** Si vedono le righe con questa gravità o peggiore. */
  level: number;
  hidden: Set<number>;
}

export class Stream {
  rows: Row[] = [];
  /** Righe vecchie tolte per fare posto. */
  dropped = 0;
  private size = 0;
  private turn = 0;
  private filter: Filter = { text: "", level: 7, hidden: new Set() };
  private find: RegExp | null = null;

  constructor(private max = 20_000, private chars = 16_000_000) {}

  /** Aggiunge righe mettendo ognuna al suo posto. A parità di ora resta l'ordine di arrivo. */
  add(news: Row[]) {
    if (!news.length) return;
    const fresh = [...news].sort((a, b) => a.at - b.at);
    let from = this.rows.length;
    if (from && this.rows[from - 1].at > fresh[0].at) {
      let lo = 0;
      while (lo < from) { const mid = (lo + from) >> 1; if (this.rows[mid].at <= fresh[0].at) lo = mid + 1; else from = mid; }
      const late = this.rows.splice(from);
      let i = 0;
      for (const r of fresh) {
        while (i < late.length && late[i].at <= r.at) this.rows.push(late[i++]);
        this.rows.push(r);
      }
      while (i < late.length) this.rows.push(late[i++]);
    } else for (const r of fresh) this.rows.push(r);
    for (const r of fresh) this.size += r.text.length;
    if (this.rows.length <= this.max && this.size <= this.chars) return;
    // Se ne toglie un po' di più, per non farlo a ogni riga.
    let n = Math.max(0, this.rows.length - Math.floor(this.max * 0.95));
    let size = this.size;
    for (let i = 0; i < n; i++) size -= this.rows[i].text.length;
    while (size > this.chars * 0.95 && n < this.rows.length) size -= this.rows[n++].text.length;
    this.rows.splice(0, n);
    this.size = size;
    this.dropped += n;
  }

  /** Toglie le righe di una fonte che non si segue più. */
  forget(source: number) {
    this.rows = this.rows.filter((r) => r.source !== source);
    this.size = this.rows.reduce((n, r) => n + r.text.length, 0);
  }

  set(f: Filter) {
    this.filter = { ...f, hidden: new Set(f.hidden) };
    this.find = f.text ? new RegExp(f.text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i") : null;
    this.turn++;
  }

  /** Le righe da mostrare. Gli avvisi dell'app si vedono con ogni filtro. */
  shown(all = false): Row[] {
    const { level, hidden } = this.filter;
    if (all) return this.rows.filter((r) => !hidden.has(r.source));
    if (!this.find && level >= 7 && !hidden.size) return this.rows.slice();
    return this.rows.filter((r) => {
      if (r.hit?.[0] !== this.turn) r.hit = [this.turn, !hidden.has(r.source) && (r.aside || (r.level <= level && (!this.find || this.find.test(r.text))))];
      return r.hit[1];
    });
  }
}

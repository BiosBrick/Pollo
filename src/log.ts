// Registri automatici: ciò che appare nel terminale, in un file di testo.
// Le righe si leggono dallo schermo già disegnato: niente codici di controllo,
// e di una riga corretta mentre la si scrive resta solo la versione finale.
import { invoke } from "@tauri-apps/api/core";
import type { IDisposable, IMarker, Terminal } from "@xterm/xterm";
import { address, label, lookup, protocol, uid, type Session } from "./api";
import { settings } from "./settings";
import { censor } from "./tape";
import { fail } from "./ui";
import { engine, tr } from "./i18n";

/** Righe in attesa oltre le quali si salva subito, prima che lo storico le perda. */
const MANY = 500;
/** Una riga senza fine si salva a pezzi. */
const LONG = 8000;

const two = (n: number) => String(n).padStart(2, "0");
const day = (d: Date) => `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
const time = (d: Date, sep = ":") => [d.getHours(), d.getMinutes(), d.getSeconds()].map(two).join(sep);

/** Segue lo schermo e consegna ogni riga una volta sola, quando il cursore l'ha superata. */
export class Reader {
  /** Prima riga non ancora consegnata. */
  private next: IMarker | undefined;
  private parts: IDisposable[];

  constructor(private term: Terminal, private onLine: (text: string) => void) {
    this.place(this.at());
    const grow = () => {
      if (!this.normal) return;
      const { baseY, cursorY } = this.buffer;
      if (!this.next || this.next.isDisposed) this.place(baseY);
      if (baseY + cursorY - this.next!.line > MANY) this.read();
    };
    this.parts = [
      term.onLineFeed(grow),
      term.onScroll(grow),
      term.onWriteParsed(() => this.read()),
      // Lo schermo, o la parte sotto il cursore, sta per essere pulito: si riparte da lì.
      term.parser.registerCsiHandler({ final: "J" }, ([what]) => {
        if (!this.normal || what === 1 || what === 3) return false;
        const row = this.at();
        if (what === 2) {
          this.read();
          this.next?.dispose();
        } else if (this.next && this.next.line > row) this.place(row);
        return false;
      }),
      // Prima di pulire si torna in cima: le righe già scritte vanno lette ora.
      ...["H", "f"].map((final) => term.parser.registerCsiHandler({ final }, () => (this.read(), false))),
      term.parser.registerEscHandler({ final: "c" }, () => {
        if (this.normal) this.read();
        this.next?.dispose();
        return false;
      }),
      // I programmi a tutto schermo ridisegnano di continuo: resta solo un segno.
      term.parser.registerCsiHandler({ prefix: "?", final: "h" }, (p) => {
        if (this.normal && p.some((n) => n === 47 || n === 1047 || n === 1049)) {
          this.read();
          this.onLine(tr("[programma a tutto schermo: il contenuto non viene registrato]"));
        }
        return false;
      }),
    ];
  }

  private get buffer() { return this.term.buffer.active; }
  private get normal() { return this.buffer.type === "normal"; }
  private at() { return this.buffer.baseY + this.buffer.cursorY; }

  private place(row: number) {
    this.next?.dispose();
    this.next = this.term.registerMarker(row - this.at());
  }

  /** `all`: anche la riga in cui si trova il cursore. */
  private read(all = false) {
    if (!this.normal) return;
    const b = this.buffer;
    const row = this.at();
    const from = !this.next || this.next.isDisposed ? b.baseY : this.next.line;
    let end = row;
    if (all) end++;
    else while (end > from && b.getLine(end)?.isWrapped) end--;
    // Una riga lunghissima non può aspettare la sua fine.
    if (row - end > MANY) end = row;
    if (end <= from) return;
    let text = "";
    for (let y = from; y < end; y++) {
      const wraps = y + 1 < end && !!b.getLine(y + 1)?.isWrapped;
      text += b.getLine(y)?.translateToString(!wraps) ?? "";
      if (wraps && text.length < LONG) continue;
      this.onLine(text.trimEnd());
      text = "";
    }
    this.place(end);
  }

  stop() {
    this.read(true);
    this.parts.forEach((p) => p.dispose());
    this.next?.dispose();
  }
}

/** Il registro va tenuto per questa connessione? Decide lei, altrimenti la sua cartella. */
export const wanted = (s: Session) =>
  s.log === "on" || (s.log !== "off" && settings.logFolders.some((f) => s.folder === f || s.folder.startsWith(`${f}/`)));

/** Nome del file: le parti tra graffe valgono in italiano e in inglese. */
export function fileName(pattern: string, s: Session, now: Date): string {
  const values: Record<string, string> = {
    nome: label(s), cartella: s.folder, host: s.host, utente: lookup.user(s), data: day(now), ora: time(now, "."),
  };
  const english: Record<string, string> = { name: "nome", folder: "cartella", user: "utente", date: "data", time: "ora" };
  return (pattern.trim() || tr("{nome} {data} {ora}")).replace(/\{(\w+)\}/g, (all, k: string) => values[english[k] ?? k] ?? all);
}

const logs = new Set<Log>();

export class Log {
  private waiting = "";
  private sending: Promise<void> | null = null;
  private reader: Reader;
  /** Il file non si può più scrivere. */
  broken = false;

  private constructor(private id: string, readonly path: string, term: Terminal, private onBroken: () => void) {
    const hide = censor();
    this.reader = new Reader(term, (raw) => {
      // La funzione che "Registra" aggiunge alla shell non è un comando della persona.
      if (this.broken || raw.includes("__shn")) return;
      const text = hide(raw);
      if (text === null) return;
      const now = new Date();
      this.waiting += `${day(now)} ${time(now)}  ${text}\n`;
      void this.flush();
    });
    logs.add(this);
  }

  static async start(term: Terminal, s: Session, onBroken: () => void): Promise<Log> {
    const id = uid();
    const now = new Date();
    const kind = protocol(s);
    const head = [
      `# ${label(s)}, ${kind === "ssh" ? "ssh " : ""}${address(s)}, ${day(now)} ${time(now)}`,
      `# ${tr("I segreti riconosciuti sono coperti, ma non è possibile riconoscerli tutti: rileggi prima di condividere.")}`,
    ].map((l) => l.replace(/\s+/g, " ")).join("\n");
    const path = await invoke<string>("log_start", { id, dir: settings.logDir, name: fileName(settings.logName, s, now), head: `${head}\n`, days: settings.logDays });
    return new Log(id, path, term, onBroken);
  }

  /** Un invio alla volta; le righe arrivate nel frattempo partono insieme. */
  private flush(): Promise<void> {
    const run = async () => {
      // Le righe della stessa lettura viaggiano insieme.
      await Promise.resolve();
      while (this.waiting && !this.broken) {
        const text = this.waiting;
        this.waiting = "";
        await invoke("log_write", { id: this.id, text });
      }
    };
    return (this.sending ??= run()
      .catch((e) => {
        this.broken = true;
        fail(tr`Registro automatico interrotto: ${engine(e)}`);
        this.onBroken();
      })
      .finally(() => { this.sending = null; }));
  }

  async end() {
    if (!logs.delete(this)) return;
    this.reader.stop();
    await this.flush();
    await invoke("log_stop", { id: this.id });
  }
}

/** Prima di chiudere l'app: aspetta che le ultime righe siano sul disco, ma non per sempre. */
export const endLogs = () =>
  Promise.race([Promise.allSettled([...logs].map((l) => l.end())), new Promise((ok) => setTimeout(ok, 3000))]);

// Memoria dei comandi: riconosce ogni comando leggendo lo schermo, senza
// installare nulla sul server, e dice cosa cambia da una volta all'altra.
// Resta in RAM. Ciò che non compare a schermo (le password) non viene mai letto.
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import type { IDecoration, IMarker, Terminal } from "@xterm/xterm";
import { locale, tr } from "./i18n";
import { settings } from "./settings";
import { HOOK, hookLine, outcome, recordings, told, type Act, type Told } from "./tape";
import { fail, h, iconButton, menu, toast, type MenuItem } from "./ui";

export interface Step {
  marker: IMarker;
  end?: IMarker;
  prompt: string;
  col: number;
  cmd: string;
  at: number;
  took: number;
  /** Righe diverse dalla volta prima; assente se è la prima volta. */
  change?: number;
  /** Codice di uscita, se la shell lo dice. */
  code?: number;
  /** Testo esatto secondo la shell: comprende i comandi su più righe. */
  exact?: string;
  /** Ha aperto un programma a tutto schermo. */
  full?: boolean;
  /** Righe aggiunte al prompt secondario, come in un testo tra EOF. */
  more?: number;
  /** Quando la shell ha detto l'esito, e la risposta fino a quel punto. */
  told?: number;
  rows?: string[] | null;
  /** Dato mentre si aggiungeva la funzione: la sua riga è ancora da trovare. */
  loose?: { prompt: string; col: number; line: string };
  /** Scritto con uno spazio davanti. */
  hush?: boolean;
  /** Della risposta resta solo la fine. */
  tail?: boolean;
  stamp?: IDecoration;
}

const all = new Set<Memory>();
const STAMP = 30;
const KEEP = 300;

export function duration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60000) return `${(ms / 1000).toLocaleString(locale, { maximumFractionDigits: 1 })} s`;
  const s = Math.round(ms / 1000);
  return s < 3600 ? `${Math.floor(s / 60)} min ${s % 60} s` : `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}
const clock = (t: number) => new Date(t).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
const changed = (n: number) => (n === 0 ? tr("uguale a prima") : n === 1 ? tr("1 riga cambiata") : tr`${n} righe cambiate`);

/** Dove finiscono i comandi da ritrovare anche in futuro. */
export interface Diary {
  /** Si può aggiungere alla shell la funzione che dice l'esito? */
  hook: boolean;
  add(a: { cmd: string; code?: number; took?: number; at: number }): void;
}

export type Line = [kind: " " | "+" | "-", text: string];

/** Differenze tra due testi, riga per riga; `null` se sono troppo lunghi. */
export function diff(a: string[], b: string[], limit = 1500): Line[] | null {
  let s = 0;
  while (s < a.length && s < b.length && a[s] === b[s]) s++;
  let e = 0;
  while (e < a.length - s && e < b.length - s && a[a.length - 1 - e] === b[b.length - 1 - e]) e++;
  const x = a.slice(s, a.length - e);
  const y = b.slice(s, b.length - e);
  if (x.length > limit || y.length > limit) return null;
  // Sottosequenza comune più lunga, calcolata dal fondo.
  const w = y.length + 1;
  const best = new Uint16Array((x.length + 1) * w);
  for (let i = x.length - 1; i >= 0; i--)
    for (let j = y.length - 1; j >= 0; j--)
      best[i * w + j] = x[i] === y[j] ? best[(i + 1) * w + j + 1] + 1 : Math.max(best[(i + 1) * w + j], best[i * w + j + 1]);
  const out: Line[] = a.slice(0, s).map((t) => [" ", t]);
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) { out.push([" ", x[i++]]); j++; }
    else if (j >= y.length || (i < x.length && best[(i + 1) * w + j] >= best[i * w + j + 1])) out.push(["-", x[i++]]);
    else out.push(["+", y[j++]]);
  }
  return [...out, ...a.slice(a.length - e).map((t): Line => [" ", t])];
}

/** Le differenze come righe da mostrare: delle parti uguali bastano due righe intorno. */
export function diffRows(d: Line[]): HTMLElement[] {
  const near = (i: number) => d.slice(Math.max(0, i - 2), i + 3).some((l) => l[0] !== " ");
  const rows: HTMLElement[] = [];
  let same = 0;
  const flush = () => {
    if (same) rows.push(h("div", { className: "skip" }, same === 1 ? tr("1 riga uguale") : tr`${same} righe uguali`));
    same = 0;
  };
  d.forEach(([k, t], i) => {
    if (!near(i)) return void same++;
    flush();
    rows.push(h("div", { className: k === "+" ? "add" : k === "-" ? "del" : "" }, h("i", {}, k), t || " "));
  });
  flush();
  return rows;
}

/** Una riga modificata conta una volta sola, non come tolta e aggiunta. */
const count = (d: Line[]) => Math.max(d.filter((l) => l[0] === "+").length, d.filter((l) => l[0] === "-").length);

export class Memory {
  private list: Step[] = [];
  private running: Step | null = null;
  /** Colonna in cui finisce il prompt, presa al primo tasto della riga. */
  private col = -1;
  private lastOut = 0;
  private ended = 0;
  private timer = 0;
  /** Comandi registrati da "Registra" in poi; assente se non si registra. */
  tape: (Act & { done: number })[] | null = null;
  /** Si può chiedere l'esito a questa shell? */
  private wants = false;
  /** La cronologia di questa connessione, se la persona la vuole. */
  diary: () => Diary | null = () => null;
  private hooked = false;
  /** Si sta aggiungendo una funzione: finché la sua riga non si cancella il cursore sta altrove, e vale il prompt di prima. */
  private asking: { prompt: string; col: number; line: string } | null = null;
  /** Quello di quando si è cominciato a scrivere: dove sia finito il testo si cerca dopo. */
  private guess: typeof this.asking = null;
  /** Il primo esito parla della riga che ha aggiunto la funzione, non di un comando della persona. */
  private ours = false;
  /** Un tasto è partito e il server non ha ancora risposto: a schermo non si vede. */
  private sent = false;
  /** Ultimo numero di cronologia sentito: se non cambia, il testo è vecchio. */
  private last = -1;
  private heardHook = false;

  constructor(readonly term: Terminal, readonly name: () => string, private onChange: () => void, private type: (line: string) => void) {
    all.add(this);
    term.parser.registerOscHandler(HOOK, (d) => {
      const t = told(d);
      if (t) this.told(t);
      return true;
    });
    // Alcune shell lo dicono già da sole.
    term.parser.registerOscHandler(133, (d) => {
      const m = /^D;(\d+)/.exec(d);
      if (m && !this.heardHook && this.running) this.running.code = +m[1];
      return false;
    });
  }

  get steps(): Step[] {
    return (this.list = this.list.filter((s) => !s.marker.isDisposed));
  }

  private get normal() {
    return this.term.buffer.active.type === "normal";
  }

  /** Inizio della riga logica del cursore e colonna rispetto a quell'inizio. */
  private here() {
    const b = this.term.buffer.active;
    const y = b.baseY + b.cursorY;
    let head = y;
    while (head > 0 && b.getLine(head)?.isWrapped) head--;
    return { y, head, col: (y - head) * this.term.cols + b.cursorX };
  }

  /** Testo della riga logica che parte da `head`, tra due colonne. */
  private text(head: number, from = 0, to = Infinity) {
    const b = this.term.buffer.active;
    const { cols } = this.term;
    let out = "";
    for (let i = 0; i === 0 || b.getLine(head + i)?.isWrapped; i++) {
      const a = Math.max(0, from - i * cols);
      const z = Math.min(cols, to - i * cols);
      if (z <= 0) break;
      if (a < cols) out += b.getLine(head + i)?.translateToString(false, a, z) ?? "";
    }
    return out.trimEnd();
  }

  private isPrompt(p: string) {
    const last = this.running ?? this.list[this.list.length - 1];
    if (!p) return false;
    return /[$#❯➜»λ]$/.test(p) || /(^|\D)%$/.test(p) || /^[❯➜]/.test(p) || p === last?.prompt || (!this.running && />$/.test(p));
  }

  /** Tasti in partenza verso il server. */
  typed(d: string) {
    if ((!settings.memory && !this.tape && !this.diary()) || !this.normal) return;
    // Risposte che il terminale manda da solo: non sono tasti.
    if (/^\x1b(\[([?><IOM]|\d+;\d+R)|[\]P])/.test(d)) return;
    this.sent = true;
    if (/^[\x03\x04]/.test(d)) { this.col = -1; this.guess = null; return; }
    const { y, head, col } = this.here();
    if (this.col < 0) {
      this.guess = this.asking;
      this.col = this.guess?.col ?? col;
      this.ended = this.lastOut;
    }
    if (d.startsWith("\x1b[200~") || !/[\r\n]/.test(d)) return;
    const loose = this.guess ?? undefined;
    const from = this.col;
    this.col = -1;
    this.guess = this.asking = null;
    const prompt = loose?.prompt ?? this.text(head, 0, from);
    if (!this.isPrompt(prompt)) {
      if (this.running && prompt === ">") this.running.more = (this.running.more ?? 0) + 1;
      this.ended = 0;
      return;
    }
    if (this.running) this.finish(head, this.ended);
    const marker = this.term.registerMarker(head - y);
    if (marker) this.running = { marker, prompt, col: from, cmd: "", at: Date.now(), took: 0, loose };
  }

  /** Cerca la riga di un comando dato troppo presto: ciò che si scriveva può aver spostato il prompt. */
  private settle(s: Step) {
    if (!s.loose || s.marker.isDisposed) return;
    const { prompt, col, line } = s.loose;
    const { y, head } = this.here();
    for (let at = s.marker.line; at <= head; at++) {
      if (this.term.buffer.active.getLine(at)?.isWrapped) continue;
      const i = this.text(at).indexOf(prompt);
      const said = i < 0 ? "" : this.text(at, i + col);
      if (!said || said.startsWith(line) || line.startsWith(said)) continue;
      const marker = this.term.registerMarker(at - y);
      if (!marker) return;
      s.marker.dispose();
      Object.assign(s, { marker, col: i + col, loose: undefined });
      return;
    }
  }

  /** Da chiamare quando l'output ricevuto è già sullo schermo. */
  heard() {
    this.lastOut = Date.now();
    this.sent = false;
    const r = this.running;
    if (r) this.settle(r);
    if (this.asking && !this.ours) {
      // La shell ha risposto: appena il prompt è tornato vale di nuovo il cursore.
      const { head, col } = this.here();
      if ((this.hooked || col <= this.asking.col) && this.isPrompt(this.text(head, 0, col))) this.asking = null;
    }
    if (r && !this.normal) r.full = true;
    // Una risposta più lunga dello storico cancella la riga del comando: si legge prima.
    else if (r && !r.cmd && !r.loose && !r.marker.isDisposed && this.here().head > r.marker.line) r.cmd = this.read(r);
    if (!r && !this.asks()) return;
    clearTimeout(this.timer);
    this.timer = window.setTimeout(() => this.check(), 180);
  }

  private check() {
    const r = this.running;
    if (!r) return void this.ask();
    if (!this.normal) return;
    if (r.marker.isDisposed) {
      const { head, col } = this.here();
      if ((this.tape || this.diary()) && !this.isPrompt(this.text(head, 0, col))) return;
      this.running = null;
      this.keep(r, null, this.lastOut);
      return;
    }
    const { head, col } = this.here();
    if (head <= r.marker.line || !this.blank(head, col)) return;
    if (this.isPrompt(this.text(head, 0, col))) this.finish(head, this.lastOut);
  }

  private finish(head: number, when: number) {
    const s = this.running!;
    this.running = null;
    this.settle(s);
    if (s.marker.isDisposed) return this.keep(s, null, when);
    // Si rilegge ora: all'Invio l'eco degli ultimi tasti poteva non essere arrivata.
    // Se nemmeno il prompt c'era ancora, il testo può essere finito altrove: lo sa la shell.
    s.cmd = (s.loose ? "" : this.read(s)) || (s.exact ?? "").split("\n")[0];
    if (!s.cmd) return s.marker.dispose();
    const { y } = this.here();
    s.end = this.term.registerMarker(head - y) ?? undefined;
    s.took = Math.max(0, when - s.at);
    this.keep(s, this.output(s), when);
    if (!settings.memory && !this.tape) {
      // La memoria è spenta: serviva solo alla cronologia.
      s.end?.dispose();
      return s.marker.dispose();
    }
    const before = this.steps.filter((x) => x.cmd === s.cmd).pop();
    if (before) {
      const [a, b] = [this.output(before), this.output(s)];
      const d = a && b && a.length <= 400 && b.length <= 400 && diff(a, b);
      if (d) s.change = count(d);
    }
    this.list.push(s);
    if (this.list.length > KEEP) this.list.shift()!.marker.dispose();
    if (settings.memory) this.decorate(s);
    this.onChange();
  }

  private read(s: Step) {
    const text = this.text(s.marker.line, s.col);
    s.hush = /^\s/.test(text);
    return text.replace(/ {4,}\S.*$/, "").trim();
  }

  /** Dopo il cursore non c'è nulla, salvo un prompt a destra come l'ora di zsh. */
  private blank(head: number, col: number) {
    return /^($| {4,}\S)/.test(this.text(head, col));
  }

  // ---- registrazione ----

  /** Il cursore è a un prompt, senza nulla di scritto. */
  idle() {
    if (!this.normal || this.running || (this.sent && this.col >= 0)) return false;
    const { head, col } = this.here();
    return (this.col < 0 || this.col === col) && this.blank(head, col) && this.isPrompt(this.text(head, 0, col));
  }

  record(hook: boolean) {
    this.tape = [];
    this.wants = hook;
    // Se la funzione c'è già da prima, non serve aggiungerla di nuovo.
    this.ask();
  }

  /** Dà alla shell una riga che poi si cancella da sola; `false` se il prompt non è libero. */
  hook(make?: (rows: number) => string): boolean {
    if (!this.idle()) return false;
    const { head, col } = this.here();
    const line = hookLine(col, this.term.cols, this.term.rows, make);
    this.col = -1;
    this.asking = { prompt: this.text(head, 0, col), col, line: line.slice(0, 12) };
    this.type(line);
    return true;
  }

  private asks() {
    return !this.hooked && (this.tape ? this.wants : !!this.diary()?.hook);
  }

  /** Aggiunge alla shell la funzione che dice l'esito, quando è a un prompt. */
  private ask() {
    if (!this.asks() || !this.hook()) return;
    this.hooked = this.ours = true;
    setTimeout(() => {
      if (!this.heardHook) this.ours = false;
      if (this.tape && !this.heardHook) toast(tr("Questa shell non dice se un comando è fallito: segnerò l'esito come sconosciuto."));
    }, 4000);
  }

  /** La shell è un'altra: quella nuova non ha ancora la funzione. */
  reopened() {
    this.hooked = this.heardHook = this.ours = false;
    this.asking = this.guess = null;
    this.last = -1;
    this.leave();
  }

  /** Ferma e restituisce i comandi, compreso quello ancora in corso. */
  stop(): Act[] {
    this.leave();
    const acts = (this.tape ?? []).sort((a, b) => a.done - b.done).map(({ done: _, ...a }) => a);
    this.tape = null;
    return acts;
  }

  /** Chiude un comando di cui non si vedrà la fine. */
  private leave() {
    const r = this.running;
    if (!r) return;
    this.running = null;
    if (!this.tape && !this.diary()) return;
    if (!r.marker.isDisposed) {
      r.cmd ||= this.read(r);
      r.end = this.term.registerMarker(1) ?? undefined;
      this.keep(r, this.normal ? this.output(r) : null, Date.now(), true);
      r.end?.dispose();
    } else this.keep(r, null, Date.now(), true);
  }

  private keep(s: Step, out: string[] | null, done: number, open = false) {
    let cmd = s.exact ?? s.cmd;
    if (!cmd || /^(clear|reset)$/.test(cmd)) return;
    // Uno spazio davanti vuol dire "non ricordarlo", come in molte shell.
    if (!s.hush) this.diary()?.add({ cmd, code: s.code, took: open ? undefined : Math.max(0, (s.told ?? done) - s.at), at: s.at });
    if (!this.tape) return;
    let rows = s.rows ?? out ?? [];
    // Le righe successive di un comando lungo non sono una risposta.
    const extra = Math.max(cmd.split("\n").length - 1, s.more ?? 0);
    // Alcune shell, del testo tra EOF, ricordano solo la prima riga.
    if (s.more && cmd === s.cmd && rows.slice(0, extra).every((l) => l.startsWith(">"))) {
      cmd = [cmd, ...rows.slice(0, extra).map((l) => l.replace(/^> ?/, ""))].join("\n");
    }
    rows = (s.tail ? rows : rows.slice(extra)).map((l) => l.slice(0, 2000));
    done = s.told ?? done;
    const cut = rows.length > 200 ? rows.length - 200 : undefined;
    if (cut) rows = [...rows.slice(0, 120), ...rows.slice(-80)];
    this.tape.push({ cmd, code: s.code, took: open ? undefined : Math.max(0, done - s.at), at: s.at, out: rows, cut, tail: s.tail, full: s.full, keep: !s.code, done });
    this.onChange();
  }

  /** Il comando è finito adesso: la risposta arriva fin qui, prompt escluso. */
  private close(r: Step) {
    r.told = Date.now();
    if (!this.tape || !this.normal) return;
    const b = this.term.buffer.normal;
    const y = b.baseY + b.cursorY + (b.cursorX ? 1 : 0);
    if (!r.marker.isDisposed) r.rows = this.lines(r.marker.line, y);
    else if (b.baseY >= (this.term.options.scrollback ?? 0)) {
      // Più lunga dello storico: ne resta la fine.
      r.rows = this.lines(y - 81, y);
      r.tail = true;
    }
  }

  /** La shell ha detto com'è andato l'ultimo comando. */
  private told(t: Told) {
    const first = !this.heardHook;
    const ours = this.ours;
    this.ours = false;
    this.heardHook = true;
    const stale = t.n !== undefined && t.n === this.last;
    if (t.n !== undefined) this.last = t.n;
    const r = this.running;
    // La prima volta parla della riga che ha aggiunto la funzione.
    if (ours || (first && !r)) return;
    const cmd = stale ? "" : t.cmd;
    const flat = (x: string) => x.replace(/\s+/g, "");
    if (r && r.code === undefined) {
      this.settle(r);
      const seen = r.loose ? "" : r.marker.isDisposed ? r.cmd : this.read(r) || r.cmd;
      const line = flat(cmd.split("\n")[0]);
      if (!cmd || !seen || seen.includes("!") || flat(seen).startsWith(line) || line.startsWith(flat(seen))) {
        r.code = t.code;
        if (cmd) r.exact = cmd;
        this.close(r);
        return;
      }
    }
    if (!cmd || !this.tape) return;
    // Uscendo da una shell interna arriva l'esito del comando che l'aveva aperta.
    const past = [...this.tape].reverse().find((a) => a.code === undefined && flat(a.cmd) === flat(cmd));
    if (past) {
      past.code = t.code;
      past.keep = !t.code;
    } else {
      // Scritto mentre un altro era in corso: non si è visto partire, ma c'è stato.
      const now = Date.now();
      this.tape.push({ cmd, code: t.code, at: now, out: [], keep: !t.code, done: now });
    }
    this.onChange();
  }

  /** Etichetta in fondo alla riga del comando. */
  private decorate(s: Step) {
    s.stamp = this.term.registerDecoration({ marker: s.marker, anchor: "right", width: STAMP, layer: "top" });
    s.stamp?.onRender((el) => {
      // Non deve mai coprire ciò che è scritto.
      el.classList.toggle("covered", s.marker.isDisposed || this.text(s.marker.line).length > this.term.cols - STAMP);
      if (el.firstChild) return;
      el.classList.add("stamp");
      const b = h("button", { type: "button", title: `${s.cmd}\n${clock(s.at)}`, tabIndex: -1 },
        !!s.code && h("b", { className: "failed" }, outcome(s.code)), s.change !== undefined && h("b", { className: s.change ? "diff" : "" }, changed(s.change)), duration(s.took));
      b.onmousedown = (e) => e.stopPropagation();
      b.onclick = (e) => { e.stopPropagation(); if (s.change) compare(this, s); else this.menu(e, s); };
      b.oncontextmenu = (e) => { e.stopPropagation(); this.menu(e, s); };
      el.append(b);
    });
  }

  output(s: Step): string[] | null {
    const end = s.end?.isDisposed ? -1 : s.end?.line ?? -1;
    if (s.marker.isDisposed || end < 0) return null;
    return this.lines(s.marker.line, end);
  }

  /** Righe logiche dopo quella che parte da `from`, fino a `end` esclusa. */
  private lines(from: number, end: number) {
    // Con un programma a tutto schermo aperto i comandi restano nell'altro buffer.
    const b = this.term.buffer.normal;
    const out: string[] = [];
    let y = from + 1;
    while (b.getLine(y)?.isWrapped) y++;
    for (; y < end; y++) {
      const l = b.getLine(y);
      if (!l) break;
      const t = l.translateToString(!b.getLine(y + 1)?.isWrapped);
      if (l.isWrapped && out.length) out[out.length - 1] += t;
      else out.push(t);
    }
    return out.map((t) => t.trimEnd());
  }

  go(s: Step) {
    if (s.marker.isDisposed) return;
    this.term.scrollToLine(Math.max(0, s.marker.line - 1));
    const flash = this.term.registerDecoration({ marker: s.marker, width: this.term.cols, layer: "top" });
    flash?.onRender((el) => el.classList.add("flash"));
    setTimeout(() => flash?.dispose(), 900);
  }

  /** Comando precedente (-1) o successivo (1) rispetto a ciò che si vede. */
  jump(dir: 1 | -1) {
    if (!this.normal) return;
    const top = this.term.buffer.active.viewportY + 1;
    const to = dir < 0 ? this.steps.filter((s) => s.marker.line < top).pop() : this.steps.find((s) => s.marker.line > top);
    if (to) this.go(to);
    else if (dir > 0) this.term.scrollToBottom();
  }

  repeat(s: Step) {
    this.term.scrollToBottom();
    this.term.paste(s.cmd);
    this.term.focus();
  }

  menu(e: MouseEvent, s: Step) {
    const copy = async (t: string) => { await writeText(t); toast(tr("Copiato")); };
    menu(e, [
      ...(others(this, s).length ? [[tr("Cosa è cambiato…"), () => compare(this, s)] as MenuItem, null] : []),
      [tr("Copia solo l'output"), () => {
        const o = this.output(s);
        return o ? copy(o.join("\n")) : fail(tr("L'output non è più in memoria"));
      }],
      [tr("Copia il comando"), () => copy(s.cmd)],
      [tr("Spiega…"), () => dispatchEvent(new CustomEvent("explain", { detail: { memory: this, step: s } }))],
      [tr("Riscrivi nel terminale"), () => this.repeat(s)],
      [tr("Vai al comando"), () => this.go(s)],
    ]);
  }

  clear() {
    for (const s of this.list) s.marker.dispose();
    this.list = [];
    this.running = null;
    this.onChange();
  }

  dispose() {
    clearTimeout(this.timer);
    all.delete(this);
  }
}

/** Le altre esecuzioni dello stesso comando, in tutti i terminali aperti; prima le più recenti dello stesso. */
function others(m: Memory, s: Step) {
  return [...all]
    .flatMap((x) => x.steps.filter((t) => t !== s && t.cmd === s.cmd).map((step) => ({ m: x, step })))
    .sort((a, b) => +(b.m === m) - +(a.m === m) || b.step.at - a.step.at);
}

function compare(m: Memory, s: Step) {
  const list = others(m, s);
  // Di base la volta subito prima, sullo stesso terminale.
  const first = Math.max(0, list.findIndex((o) => o.m === m && o.step.at < s.at));
  if (!list.length) return fail(tr("L'output non è più in memoria"));
  const pick = h("select", { "aria-label": tr("Confronta con") }, ...list.map((o, i) => h("option", { value: String(i) }, `${o.m.name()}, ${clock(o.step.at)}`)));
  pick.value = String(first);
  const body = h("div", { className: "lines", tabIndex: 0 });
  const note = h("p", { className: "summary", role: "status" });
  const paint = () => {
    const o = list[+pick.value];
    const [a, b] = [o.m.output(o.step), m.output(s)];
    const d = a && b && diff(a, b);
    if (!d) {
      note.textContent = a && b ? tr("Output troppo lungo per il confronto") : tr("L'output non è più in memoria");
      return body.replaceChildren();
    }
    const n = count(d);
    note.textContent = n ? (n === 1 ? tr("1 riga diversa") : tr`${n} righe diverse`) : tr("Nessuna differenza");
    body.replaceChildren(...diffRows(d));
  };
  pick.onchange = paint;
  const d = h("dialog", { className: "compare" },
    h("header", {}, h("h2", {}, tr("Cosa è cambiato")), iconButton("close", tr("Chiudi"), () => d.close())),
    h("code", {}, s.cmd),
    h("div", { className: "versus" }, h("label", {}, h("span", { className: "del" }, tr("Prima")), pick), h("label", {}, h("span", { className: "add" }, tr("Dopo")), h("span", {}, `${m.name()}, ${clock(s.at)}`))),
    note, body);
  d.onclose = () => { d.remove(); m.term.focus(); };
  document.body.append(d);
  paint();
  d.showModal();
  body.focus();
}

/** Pannello laterale con i comandi del terminale attivo. */
export class Story {
  private rows = h("div", { className: "list" });
  private filter = h("input", { type: "search", placeholder: tr("Filtra i comandi"), "aria-label": tr("Filtra i comandi"), oninput: () => this.paint() });
  private saved = h("details", { className: "tapes" });
  el: HTMLElement;

  constructor(private memory: () => Memory | undefined, close: () => void) {
    this.el = h("aside", { className: "story" },
      h("header", {}, h("strong", {}, tr("Memoria dei comandi")), iconButton("close", tr("Chiudi"), close)), this.filter, this.rows, this.saved);
  }

  paint() {
    const m = this.memory();
    const q = this.filter.value.toLowerCase();
    const steps = m?.steps ?? [];
    const found = steps.filter((s) => s.cmd.toLowerCase().includes(q));
    const longest = Math.max(1, ...found.map((s) => s.took));
    this.rows.replaceChildren(...found.map((s) => {
      const bar = h("i", { className: "took" });
      bar.style.width = `${Math.max(2, (s.took / longest) * 100)}%`;
      const b = h("button", { type: "button", className: "step", title: s.cmd },
        h("code", {}, s.cmd),
        h("small", {}, h("span", {}, clock(s.at)), h("span", {}, duration(s.took)), !!s.code && h("b", { className: "failed" }, outcome(s.code)), s.change !== undefined && h("b", { className: s.change ? "diff" : "" }, changed(s.change))),
        bar);
      b.onclick = () => m!.go(s);
      b.oncontextmenu = (e) => m!.menu(e, s);
      return h("div", { className: "step-row" }, b, iconButton("more", tr`Azioni per ${s.cmd}`, (e) => m!.menu(e, s)));
    }));
    if (!found.length) {
      this.rows.append(h("p", { className: "empty" }, !settings.memory ? tr("La memoria dei comandi è spenta. Puoi riaccenderla nelle Impostazioni.")
        : steps.length ? tr("Nessun risultato.")
        : tr("I comandi che esegui compaiono qui, con la durata. Rilanciane uno: vedrai cosa è cambiato dalla volta prima.")));
    }
    this.rows.scrollTop = this.rows.scrollHeight;
    this.saved.hidden = !recordings.length;
    this.saved.replaceChildren(h("summary", {}, tr`Registrazioni salvate (${recordings.length})`),
      ...recordings.map((r) => h("button", { type: "button", className: "step", onclick: () => dispatchEvent(new CustomEvent("guide", { detail: r.id })) }, h("strong", { className: "name" }, r.name), h("small", {}, h("span", {}, r.where), h("span", {}, new Date(r.at).toLocaleDateString(locale))))));
  }
}

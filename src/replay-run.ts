// Ripetere una guida: prima un server, un passo alla volta; poi gli altri, a ondate.
// Qui si decide soltanto che cosa fare e quando chiedere: esecuzione e schermo stanno fuori.
import { fenced, host, plain } from "./answers";
import { address, label, type Session } from "./api";
import { engine, tr } from "./i18n";
import { blocked, fill, shown, type Step } from "./replay-text";

export interface Result { code: number | null; out: string; /** Messaggio dell'app: il comando non è arrivato in fondo. */ error?: string }
/** Perché si chiede prima di eseguire. */
export type Why = "guided" | "prod" | "risk" | "blocked" | "failed";
export interface Question { why: Why; note: string[]; /** Comando esatto, con le password coperte. */ cmd: string; template: string; result?: Result }
export type Reply = { do: "run"; /** Il testo corretto, con le parti variabili. */ cmd?: string } | { do: "skip" } | { do: "stop" };

export interface Line { cmd: string; state: "running" | "ok" | "differs" | "skipped"; result?: Result; /** Un controllo risponde in modo diverso dal primo server. */ other?: boolean }
export interface Track {
  session: Session;
  state: "waiting" | "running" | "asking" | "done" | "stopped" | "skipped";
  /** Un elemento per passo, nell'ordine. */
  lines: Line[];
  question?: Question;
}

export interface Deps {
  exec(s: Session, cmd: string, live: (text: string, asking: boolean) => void): Promise<Result>;
  ask(t: Track, q: Question): Promise<Reply>;
  /** Prima di passare dal primo server agli altri, e dopo un'ondata con qualcuno fermo. */
  onward(rest: Track[], stopped: number): Promise<boolean>;
  changed(): void;
  isProd(s: Session): boolean;
  risks(cmd: string): string[];
}

/** Server su cui si lavora nello stesso momento. */
const TOGETHER = 4;
const tidy = (t: string) => t.trimEnd().replace(/[ \t]+$/gm, "");

export class Replay {
  tracks: Track[];
  halted = false;

  constructor(private steps: Step[], private waves: Session[][], private values: (s: Session) => Map<string, string>, private deps: Deps) {
    this.tracks = waves.flat().map((session) => ({ session, state: "waiting", lines: [] }));
  }

  /** I comandi esatti che riceverà un server. */
  plan = (s: Session) => this.steps.map((x) => shown(x.cmd, this.values(s)));

  private async serve(t: Track, guided: boolean) {
    const values = this.values(t.session);
    const { deps } = this;
    for (const [i, step] of this.steps.entries()) {
      let cmd = step.cmd;
      let last: Result | undefined;
      let again = false;
      for (;;) {
        const exact = fill(cmd, values);
        const note = deps.risks(exact);
        const hand = blocked({ ...step, cmd }, values);
        // Un passo saltato sul primo server non l'ha provato nessuno: si chiede.
        const why: Why | null = last ? "failed" : hand ? "blocked" : guided || again || this.tracks[0].lines[i]?.state === "skipped" ? "guided" : deps.isProd(t.session) ? "prod" : note.length ? "risk" : null;
        if (this.halted) return this.end(t, "stopped");
        if (why) {
          t.question = { why, note: [...(hand ? [hand] : []), ...note], cmd: shown(cmd, values), template: cmd, result: last };
          t.state = "asking";
          deps.changed();
          const reply = await deps.ask(t, t.question);
          t.question = undefined;
          if (reply.do === "stop" || this.halted) return this.end(t, "stopped");
          if (reply.do === "skip") { t.lines[i] = { cmd: shown(cmd, values), state: "skipped", result: last }; break; }
          const next = reply.cmd?.trim() ? reply.cmd : cmd;
          if (next !== cmd) {
            cmd = next;
            // Il primo server è la prova: ciò che si corregge lì vale per tutti.
            if (guided) step.cmd = next;
            // Un comando cambiato si vede intero, con i suoi valori, prima di partire.
            if (shown(cmd, values) !== cmd) { [last, again] = [undefined, true]; continue; }
          }
        }
        const line: Line = { cmd: shown(cmd, values), state: "running" };
        t.lines[i] = line;
        t.state = "running";
        deps.changed();
        last = await deps.exec(t.session, fill(cmd, values), (out, asking) => {
          line.result = { code: null, out, error: asking ? "asking" : undefined };
          deps.changed();
        }).catch((e): Result => ({ code: null, out: line.result?.out ?? "", error: String(e) }));
        line.result = last;
        if (!last.error && last.code === step.code) {
          line.state = "ok";
          const first = this.tracks[0].lines[i]?.result;
          line.other = !guided && step.check && !!first && tidy(first.out) !== tidy(last.out);
          break;
        }
        line.state = "differs";
      }
      deps.changed();
    }
    this.end(t, "done");
  }

  private end(t: Track, state: Track["state"]) {
    t.state = state;
    t.question = undefined;
    this.deps.changed();
  }

  async run() {
    const byId = (s: Session) => this.tracks.find((t) => t.session === s)!;
    const lost = () => this.tracks.filter((t) => t.state === "stopped").length;
    for (const [n, wave] of this.waves.entries()) {
      const left = this.waves.slice(n).flat().map(byId);
      // Il primo deve arrivare in fondo; dopo, se qualcuno si è fermato, decide la persona.
      if (n && (this.halted || this.tracks[0].state !== "done" || ((n === 1 || lost()) && !(await this.deps.onward(left, lost()))) || this.halted)) {
        for (const t of left) t.state = "skipped";
        break;
      }
      const queue = wave.map(byId);
      await Promise.all(Array.from({ length: Math.min(TOGETHER, queue.length) }, async () => {
        for (let t = queue.shift(); t; t = queue.shift()) await (this.halted ? this.end(t, "stopped") : this.serve(t, n === 0));
      }));
    }
    this.deps.changed();
  }
}

const STATES = (): Record<Track["state"], string> => ({
  waiting: tr("In attesa"), running: tr("In corso"), asking: tr("Aspetta una tua risposta"), done: tr("Finito"), stopped: tr("Fermato"), skipped: tr("Non eseguito"),
});
export const stateOf = (t: Track) => STATES()[t.state];
export function lineOf(l: Line, step: Step): string {
  if (l.state === "running") return tr("In corso");
  if (l.state === "skipped") return tr("Saltato");
  if (l.state === "ok") return l.other ? tr("Riuscito, ma risponde in modo diverso dal primo server") : tr("Riuscito");
  return l.result?.error ? engine(l.result.error) : tr`Codice ${l.result?.code ?? tr("sconosciuto")}, atteso ${step.code}`;
}

/** Il resoconto: che cosa è successo su ogni server. */
export function report(title: string, when: string, steps: Step[], tracks: Track[]): string {
  return `${[
    `# ${plain(title)}: ${when}`,
    ...tracks.flatMap((t) => [
      `## ${plain(label(t.session))} (${plain(address(t.session))}): ${stateOf(t)}`,
      ...(host(t.session).env === "prod" ? [tr("In produzione")] : []),
      ...steps.flatMap((s, i) => {
        const l = t.lines[i];
        if (!l) return t.state === "skipped" ? [] : [`${i + 1}. ${plain(s.title)}: ${tr("Non eseguito")}`];
        return [`${i + 1}. ${plain(s.title)}: ${plain(lineOf(l, s))}`, fenced(l.cmd), ...(l.result?.out.trim() ? [fenced(l.result.out)] : [])];
      }),
    ]),
  ].join("\n\n")}\n`;
}

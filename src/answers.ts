// Flotta senza schermo: ondate, risposte uguali, confronto ed esportazione.
import { address, bytes, ENVS, label, type Session } from "./api";
import { envOf } from "./defaults";
import type { Line } from "./story";
import { engine, tr } from "./i18n";

export type Kind = "command" | "send" | "collect";
export type State = "waiting" | "connecting" | "running" | "done" | "error" | "skipped";

/** Novità dal motore: `text` si aggiunge, il resto sostituisce ciò che c'era. */
export interface Event {
  sessionId: string;
  state: State;
  code: number | null;
  text: string;
  tail: string;
  skipped: number;
  mark: string;
  note: string;
}

/** Risposta uguale di uno o più server. */
export interface Group {
  key: string;
  state: State;
  code: number | null;
  /** Messaggio dell'app, ancora da tradurre. */
  note: string;
  head: string;
  tail: string;
  skipped: number;
  /** La sessione del primo server: due server possono avere lo stesso indirizzo. */
  id?: string;
  servers: Host[];
}
export interface Host {
  name: string;
  address: string;
  env: string;
}
export interface Run {
  at: number;
  kind: Kind;
  title: string;
  groups: Group[];
}

/** Prima uno, poi pochi, poi tutti gli altri. `null`: sono tutti in produzione, e il
 *  primo lo deve scegliere la persona. La produzione viene sempre dopo il resto. */
export function waves(list: Session[], first?: string): Session[][] | null {
  if (list.length < 2) return [list];
  const rank = (s: Session) => ({ prod: 2, test: 0, dev: 0, none: 1, "": 1 })[envOf(s)];
  const calm = [...list].sort((a, b) => rank(a) - rank(b));
  const lead = list.find((s) => s.id === first) ?? (envOf(calm[0]) === "prod" ? null : calm[0]);
  if (!lead) return null;
  const rest = calm.filter((s) => s !== lead);
  const few = Math.max(3, Math.ceil(list.length / 10));
  return [[lead], rest.slice(0, few), rest.slice(few)].filter((w) => w.length);
}

export const host = (s: Session): Host => ({ name: label(s), address: address(s), env: envOf(s) });
export const ended = (g: { state: State }) => g.state === "done" || g.state === "error" || g.state === "skipped";
export const good = (g: { state: State; code: number | null }) => g.state === "done" && g.code === 0;

/** Risposte di un'esecuzione, mentre arrivano. */
export class Answers {
  private all = new Map<string, Event & { head: string }>();

  constructor(private targets: Session[]) {
    for (const s of targets) this.all.set(s.id, { sessionId: s.id, state: "waiting", code: null, head: "", text: "", tail: "", skipped: 0, mark: "", note: "" });
  }

  add(news: Event[]) {
    for (const e of news) this.all.set(e.sessionId, { ...e, text: "", head: (this.all.get(e.sessionId)?.head ?? "") + e.text });
  }

  /** Il motore non dirà altro: chi non ha finito si è fermato. */
  close(note: string) {
    for (const e of this.all.values()) if (!ended(e)) Object.assign(e, { state: "error", note });
  }

  /** L'impronta copre tutto l'output, anche la parte che qui non c'è. */
  groups(): Group[] {
    const out = new Map<string, Group>();
    for (const s of this.targets) {
      const { state, code, note, head, tail, skipped, mark } = this.all.get(s.id)!;
      const key = JSON.stringify([state, code, note, state === "waiting" || state === "connecting" ? "" : mark]);
      const g = out.get(key);
      if (g) g.servers.push(host(s));
      else out.set(key, { key, state, code, note, head, tail, skipped, id: s.id, servers: [host(s)] });
    }
    // Prima i gruppi piccoli: di solito sono le eccezioni da guardare.
    const rank = (g: Group) => (g.state === "skipped" ? 1 : ended(g) ? 0 : g.state === "running" ? 2 : g.state === "connecting" ? 3 : 4);
    return [...out.values()].sort((a, b) => rank(a) - rank(b) || a.servers.length - b.servers.length);
  }
}

/** Il testo di una risposta; senza un limite è tutto quello arrivato fin qui. */
export function textOf(g: Group, max = Infinity): string {
  let { head, tail, skipped } = g;
  if (head.length + tail.length > max) {
    const half = Math.floor(max / 2);
    // Quando c'è solo l'inizio, la fine sta lì.
    const all = skipped ? null : head + tail;
    const [a, b] = [all ? all.slice(0, half) : head.slice(0, half), (all ?? tail).slice(-half)];
    skipped += head.length + tail.length - a.length - b.length;
    [head, tail] = [a, b];
  }
  return (skipped ? `${head}\n[… ${tr`${bytes(skipped)} non mostrati`} …]\n${tail}` : head + tail).trimEnd();
}

export const envName = (e: string) => ENVS[e] ?? "";
export function outcome(g: Group): string {
  if (g.state === "error") return tr("Errore");
  if (g.state === "skipped") return tr("Non eseguito");
  return g.code === 0 ? tr("Riuscito") : tr`Codice ${g.code ?? tr("sconosciuto")}`;
}

/** Il massimo di testo che si salva o si esporta per ogni risposta diversa. */
const KEEP = 256 * 1024;
export const record = (at: number, kind: Kind, title: string, groups: Group[]): Run => ({
  at, kind, title, groups: groups.filter(ended).map(({ id: _, ...g }) => ({ ...g, head: textOf(g, KEEP), tail: "", skipped: 0 })),
});
export const summary = (r: Run) => ({
  at: r.at, kind: r.kind, title: r.title.slice(0, 300),
  servers: r.groups.reduce((n, g) => n + g.servers.length, 0), bad: r.groups.filter((g) => !good(g)).reduce((n, g) => n + g.servers.length, 0),
});
export type Summary = ReturnType<typeof summary>;

/** Un recinto più lungo di quelli dentro il testo, che altrimenti lo chiuderebbero. */
export function fenced(text: string) {
  const long = Math.max(2, ...[...text.matchAll(/`+/g)].map((m) => m[0].length));
  const f = "`".repeat(long + 1);
  return `${f}text\n${text}\n${f}`;
}
export const plain = (t: string) => t.replace(/[\r\n]+/g, " ").replace(/[\\`*_[\]<>|#]/g, "\\$&");

export function markdown(r: Run, when: string): string {
  return [
    `# ${tr("Flotta")}: ${when}`, "", fenced(r.title), "",
    ...r.groups.flatMap((g) => [
      `## ${outcome(g)}: ${g.servers.length} server`, "",
      ...g.servers.map((s) => `- ${plain(s.name)} (${plain(s.address)})${s.env ? `, ${envName(s.env)}` : ""}`), "",
      ...(g.note ? [plain(engine(g.note)), ""] : []),
      ...(textOf(g) ? [fenced(textOf(g)), ""] : []),
    ]),
  ].join("\n");
}

/** Un foglio di calcolo eseguirebbe come formula una cella che comincia così. */
const cell = (t: string) => `"${(/^[=+\-@\t\r]/.test(t) ? `'${t}` : t).replace(/"/g, '""')}"`;

export function csv(r: Run): string {
  const rows = [[tr("Server"), tr("Indirizzo"), tr("Ambiente"), tr("Esito"), tr("Codice"), tr("Messaggio"), "Output"]];
  for (const g of r.groups) for (const s of g.servers) rows.push([s.name, s.address, envName(s.env), outcome(g), String(g.code ?? ""), g.note && engine(g.note), textOf(g)]);
  // Il segno iniziale fa riconoscere gli accenti a Excel.
  return `\ufeff${rows.map((c) => c.map(cell).join(",")).join("\r\n")}\r\n`;
}

export const json = (r: Run) => JSON.stringify({
  date: new Date(r.at).toISOString(), kind: r.kind, title: r.title,
  results: r.groups.map((g) => ({ state: g.state, code: g.code, message: g.note, output: textOf(g), servers: g.servers })),
}, null, 2);

export type Pair = [left: string | null, right: string | null, same: boolean];

/** Differenze affiancate: le righe tolte stanno accanto a quelle che le sostituiscono. */
export function pairs(d: Line[]): Pair[] {
  const out: Pair[] = [];
  let [del, add]: [string[], string[]] = [[], []];
  const flush = () => {
    for (let i = 0; i < Math.max(del.length, add.length); i++) out.push([del[i] ?? null, add[i] ?? null, false]);
    [del, add] = [[], []];
  };
  for (const [k, t] of d) {
    if (k === "-") del.push(t);
    else if (k === "+") add.push(t);
    else { flush(); out.push([t, t, true]); }
  }
  flush();
  return out;
}

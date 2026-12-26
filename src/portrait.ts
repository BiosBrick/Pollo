// Il ritratto di un server: poche cose leggere, da confrontare con un altro giorno o un altro server.
import type { Answer, Port, Services } from "./rules";
import { mask } from "./tape";
import { tr } from "./i18n";

export type Part = "packages" | "services" | "ports" | "users" | "jobs" | "files";
export const PARTS: [Part, string][] = [["packages", tr("Pacchetti")], ["services", tr("Servizi")], ["ports", tr("Porte in ascolto")], ["users", tr("Utenti")], ["jobs", tr("Lavori programmati")], ["files", tr("File di configurazione")]];

export interface Portrait {
  /** Da dove viene: cambiando indirizzo a una connessione il server può essere un altro. */
  address: string;
  /** Chi guardava: come amministratore si vede di più. */
  user: string;
  /** Una parte manca se il server non l'ha detta. */
  parts: Partial<Record<Part, Record<string, string>>>;
  /** File e cartelle che ci sono ma non si potevano leggere. */
  unread: string[];
}

/** Lo stesso crontab ha un nome diverso secondo chi lo legge. */
const cron = (f: string) => f.replace(/^\/var\/spool\/cron(\/crontabs)?(\/|$)/, "crontab ");

export function portrait(answers: Answer[], address: string): Portrait {
  const get = (id: string) => { const a = answers.find((x) => x.id === id); return a?.state === "ok" ? a.data : null; };
  const p: Portrait = { address, user: "", parts: {}, unread: [] };
  const add = (part: Part, all: [string, string][]) => {
    const box: Record<string, string> = Object.create(null);
    // Lo stesso pacchetto può esserci in più versioni.
    for (const [k, v] of all) box[k] = box[k] && box[k] !== v ? `${box[k]}, ${v}` : v;
    p.parts[part] = { ...box };
  };
  const rows = (id: string) => (get(id) as string[] | null)?.map((l) => l.split("\t"));

  const packages = get("packages") as string[] | null;
  if (packages) add("packages", packages.map((l) => { const i = l.indexOf(" "); return i < 0 ? [l, ""] : [l.slice(0, i), l.slice(i + 1)]; }));

  const units = get("units") as string[] | null;
  const services = get("services") as Services | null;
  if (units) add("services", units.map((l) => l.trim().split(/\s+/)).map(([n, state]) => [n.replace(/\.service$/, ""), state ?? ""]));
  else if (services) add("services", services.items.map((s) => [s.name, ""]));

  const ports = get("ports") as Port[] | null;
  if (ports) add("ports", ports.map((x) => [`${x.address}:${x.port}`, x.process]));

  const users = get("users") as string[] | null;
  if (users) add("users", users.map((l) => { const f = l.split(":"); return l.startsWith("@") ? [tr`gruppo ${f[0].slice(1)}`, f[3] ?? ""] : [f[0], `${f[1]}, ${f[2] || "/bin/sh"}`]; }));

  const jobs = rows("jobs");
  if (jobs) {
    p.user = jobs.find((r) => r[0] === "me")?.[1] ?? "";
    p.unread.push(...jobs.filter((r) => r[0] === "unread").map((r) => cron(r[1])));
    const lines = jobs.filter((r) => r[0] !== "me" && r[0] !== "unread");
    // Un lavoro programmato può avere una password nella riga: si copre come nelle registrazioni.
    const safe = mask(lines.map((r) => ({ cmd: r.slice(1).join(" "), out: [], at: 0, keep: true }))).acts;
    add("jobs", lines.map((r, i) => [`${cron(r[0])}: ${safe[i].cmd}`, ""]));
  }

  const files = rows("files");
  if (files) {
    p.unread.push(...files.filter((r) => r[0] === "unread").map((r) => r[1]));
    add("files", files.filter((r) => r[0] !== "unread").map((r) => [r[0], r[1] ?? ""]));
  }
  p.unread = [...new Set(p.unread)].sort();
  return p;
}

export interface Change { part: Part; added: string[]; removed: string[]; /** Nome, prima, dopo. */ changed: [string, string, string][] }
export interface Changes { list: Change[]; /** Parti che uno dei due non ha. */ missing: Part[]; /** Voci saltate perché una delle due volte non si potevano leggere. */ skipped: number }

/** Chi guardava `p` non poteva vedere questa voce: la sua assenza non dice nulla. */
function blind(p: Portrait, part: Part, key: string) {
  if (part !== "jobs" && part !== "files") return false;
  if (part === "jobs" && p.user && key.startsWith(`crontab ${p.user}: `)) return false;
  return p.unread.some((u) => key === u || key.startsWith(`${u}: `) || (u === "crontab " && key.startsWith(u)));
}

/** Dal ritratto `a` al ritratto `b`. */
export function changes(a: Portrait, b: Portrait): Changes {
  const out: Changes = { list: [], missing: [], skipped: 0 };
  for (const [part] of PARTS) {
    const [x, y] = [a.parts[part], b.parts[part]];
    if (!x || !y) { out.missing.push(part); continue; }
    const seen = (p: Portrait) => (k: string) => !blind(p, part, k) || (out.skipped++, false);
    const c: Change = {
      part,
      added: Object.keys(y).filter((k) => !Object.hasOwn(x, k)).filter(seen(a)),
      removed: Object.keys(x).filter((k) => !Object.hasOwn(y, k)).filter(seen(b)),
      // Il programma dietro una porta si vede solo come amministratore.
      changed: Object.keys(y).filter((k) => Object.hasOwn(x, k) && x[k] !== y[k] && !(part === "ports" && (!x[k] || !y[k]))).map((k) => [k, x[k], y[k]]),
    };
    if (c.added.length || c.removed.length || c.changed.length) out.list.push(c);
  }
  return out;
}

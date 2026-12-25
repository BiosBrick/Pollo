// Ciò che una connessione prende da un'identità o dalla sua cartella.
// Le stesse regole del motore, in identity.rs.
import { hasFiles, isSsh, lookup, protocol, type Proxy, type Session } from "./api";
import { settings } from "./settings";

/** Un utente e il suo modo di entrare, per più connessioni. */
export type Identity = Pick<Session, "id" | "name" | "user" | "auth" | "keyPath" | "certificate" | "agent" | "agentKey">;

/** Valori di una cartella; vuoto = come la cartella che la contiene. */
export interface Defaults { proxy: Proxy; identity: string; jump: string; env: Session["env"]; color: string }

export const COLORS = ["blue", "green", "violet", "yellow", "pink"];

/** Riempiti da sessions.ts a ogni lettura del catalogo. */
export const catalog = { sessions: [] as Session[], identities: [] as Identity[] };

const own = (folder: string): Partial<Defaults> => (Object.hasOwn(settings.folders, folder) ? settings.folders[folder] : {});

/** Il valore della cartella più vicina che ne sceglie uno; "none" compreso. */
function near<T>(folder: string, pick: (d: Partial<Defaults>) => T): T | "" {
  for (let at = folder; at; at = at.slice(0, Math.max(0, at.lastIndexOf("/")))) {
    const v = pick(own(at));
    if (v) return v;
  }
  return "";
}

const chosen = (v: string) => (v === "none" ? "" : v);
export const folderIdentity = (folder: string) => chosen(near(folder, (d) => d.identity) ?? "");
export const folderEnv = (folder: string) => chosen(near(folder, (d) => d.env) ?? "") as Session["env"];
export const folderColor = (folder: string) => near(folder, (d) => (COLORS.includes(d.color!) ? d.color : "")) ?? "";
export const folderProxy = (folder: string) => near(folder, (d) => (d.proxy?.kind ? d.proxy : undefined)) || null;

export const findIdentity = (id: string) => catalog.identities.find((i) => i.id === id) ?? null;

/** L'identità che usa una connessione, se non ha un accesso suo. */
export const identityOf = (s: Session): Identity | null =>
  !s.identity || !isSsh(s) ? null : findIdentity(s.identity === "folder" ? folderIdentity(s.folder) : s.identity);

export const userOf = (s: Session) => identityOf(s)?.user ?? s.user;
lookup.user = userOf;

export const envOf = (s: Session): Session["env"] => (s.env ? chosen(s.env) as Session["env"] : folderEnv(s.folder));

/** Id del jump host da cui passa davvero; vuoto = connessione diretta. */
export function jumpOf(s: Session): string {
  if (s.jump) return chosen(s.jump);
  // Chi ha scelto un proxy ha già scelto la sua strada.
  if (protocol(s) === "serial" || (hasFiles(s) && s.proxy.kind)) return "";
  const first = chosen(near(s.folder, (d) => d.jump) ?? "");
  // Il jump host della cartella, e chi lo precede, non passa da sé stesso.
  const seen = new Set<string>();
  for (let at = first; at && !seen.has(at); at = chosen(catalog.sessions.find((x) => x.id === at)?.jump ?? "")) {
    if (at === s.id) return "";
    seen.add(at);
  }
  return first;
}

/** I server da cui passa, dal più vicino alla destinazione al più lontano. */
export function hopsOf(s: Session): Session[] {
  const out: Session[] = [];
  const seen = new Set([s.id]);
  for (let j = catalog.sessions.find((x) => x.id === jumpOf(s)); j && !seen.has(j.id); j = catalog.sessions.find((x) => x.id === jumpOf(j!))) {
    seen.add(j.id);
    out.push(j);
  }
  return out;
}

/** Connessioni che entrano con la stessa chiave, ognuna per conto suo: conviene un'identità sola. */
export function twins(list: Session[]): Session[][] {
  const groups = new Map<string, Session[]>();
  for (const s of list) {
    const key = s.auth === "key" ? s.keyPath : s.auth === "agent" ? s.agentKey : "";
    // Delle collegate decide ~/.ssh/config.
    if (!key || !s.user || !isSsh(s) || s.linked || identityOf(s)) continue;
    const k = JSON.stringify([s.user, s.auth, key, s.certificate, s.auth === "agent" ? s.agent : ""]);
    groups.set(k, [...(groups.get(k) ?? []), s]);
  }
  return [...groups.values()].filter((g) => g.length > 2).sort((a, b) => b.length - a.length);
}

/** Connessioni rimaste senza l'identità della cartella: la tengono, indicata per nome. */
export const pinned = (before: [Session, Identity | null][], now: (s: Session) => Session = (s) => s) =>
  before.flatMap(([s, i]) => {
    const next = now(s);
    return s.identity === "folder" && i && identityOf(next)?.id !== i.id && !folderIdentity(next.folder) ? [{ ...next, identity: i.id }] : [];
  });

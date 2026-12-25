// Terminali che continuano sul server (dentro tmux) anche senza linea: qui si
// ricorda quali sono, così è chiaro anche a connessione chiusa.
import { invoke } from "@tauri-apps/api/core";
import type { Session } from "./api";
import { load, save } from "./data";

/** Per nome: connessione salvata e quando si è aperto. */
export type Records = Record<string, { session: string; at: number }>;
/** Una sessione trovata sul server. */
export interface Kept {
  name: string;
  /** Secondi dal 1970. */
  since: number;
  attached: boolean;
  command: string;
}

let records: Records = {};
export const keepHooks: (() => void)[] = [];
const changed = () => {
  keepHooks.forEach((f) => f());
  return save("kept", records);
};

export async function loadKept() {
  records = (await load<Records>("kept")) ?? {};
  keepHooks.forEach((f) => f());
}

export const newKeep = (s: Session) => `s${(s.id.replace(/[^\da-z]/gi, "") || "0").slice(0, 8)}-${crypto.randomUUID().slice(0, 8)}`;
export const isKept = (name: string) => Object.hasOwn(records, name);
const namesOf = (s: Session) => Object.keys(records).filter((n) => !!s.id && records[n].session === s.id);
export const keptOf = (s: Session) => namesOf(s).length;
/** Lavori di questa connessione che nessun terminale di qui sta mostrando. */
export const waiting = (s: Session, shown: string[]) => namesOf(s).filter((n) => !shown.includes(n)).length;

export async function remember(name: string, s: Session) {
  if (isKept(name) || !s.id) return;
  records = { ...records, [name]: { session: s.id, at: Date.now() } };
  await changed();
}

export async function forget(...names: string[]) {
  if (!names.some(isKept)) return;
  records = Object.fromEntries(Object.entries(records).filter(([n]) => !names.includes(n)));
  await changed();
}

/** L'elenco del server ha sempre ragione: ciò che lì non c'è più è finito. */
export const gone = (known: Records, session: string, list: Kept[]) =>
  Object.keys(known).filter((n) => known[n].session === session && !list.some((k) => k.name === n));

/** Sessioni aperte sul server; `null` se manca tmux. */
export async function listKept(connId: string, s: Session): Promise<Kept[] | null> {
  const list = await invoke<Kept[] | null>("keep_list", { connId });
  if (!list) return null;
  await forget(...gone(records, s.id, list));
  // Quelle nate qui portano l'inizio dell'id della connessione.
  const mine = newKeep(s).split("-")[0];
  for (const k of list) if (s.id && k.name.startsWith(`${mine}-`)) await remember(k.name, s);
  return list;
}

export async function endKept(connId: string, name: string) {
  await invoke("keep_end", { connId, name });
  await forget(name);
}

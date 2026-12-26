// Dati salvati dal motore. A ogni salvataggio parte anche il valore di partenza:
// così il motore scrive solo ciò che è cambiato qui e non cancella le modifiche
// fatte da un'altra finestra dell'app.
import { invoke } from "@tauri-apps/api/core";

const known = new Map<string, unknown>();
const turns = new Map<string, Promise<unknown>>();

export async function load<T>(name: string): Promise<T | null> {
  const value = await invoke<T | null>("data_load", { name });
  known.set(name, structuredClone(value));
  return value;
}

/** `adopt` riceve i dati uniti se sul disco c'era altro; risponde se li ha accettati. */
export function save<T>(name: string, value: T, adopt?: (all: T) => boolean): Promise<void> {
  const mine = structuredClone(value);
  // Uno alla volta: il valore di partenza è l'ultimo salvato davvero.
  const run = (turns.get(name) ?? Promise.resolve()).then(async () => {
    const all = await invoke<T | null>("data_save", { name, base: known.get(name) ?? null, value: mine });
    known.set(name, all !== null && adopt?.(all) ? structuredClone(all) : mine);
  });
  turns.set(name, run.catch(() => {}));
  return run;
}

// Cronologia dei comandi: quali conservare, e con i segreti già coperti.
// Il motore li cifra su questo computer. I file del server non si leggono mai.
import { invoke } from "@tauri-apps/api/core";
import { label, type Session } from "./api";
import { settings } from "./settings";
import type { Diary } from "./story";
import { mask } from "./tape";
import { fail } from "./ui";
import { isLocked, vault } from "./secrets";

export interface Entry {
  at: number;
  server: string;
  name: string;
  cmd: string;
  code?: number | null;
  took?: number | null;
}

/** Decide la connessione, altrimenti le impostazioni. Una connessione rapida non si potrebbe ritrovare. */
export const remembered = (s: Session | null): s is Session =>
  settings.history && !!s?.id && s.history !== "off" &&
  (s.history === "on" || settings.historyAll || settings.historyFolders.some((f) => s.folder === f || s.folder.startsWith(`${f}/`)));

let waiting: Entry[] = [];
let timer = 0;
let told = false;

/** Più comandi insieme: incollandone cento si scrive una volta sola. */
export async function flushDiary() {
  clearTimeout(timer);
  timer = 0;
  const list = waiting;
  waiting = [];
  if (!list.length || !settings.history) return;
  try {
    await invoke("history_add", { list });
    told = false;
  } catch (e) {
    // Con la cassaforte bloccata aspettano qui, già coperti: si scrivono appena si sblocca.
    if (await isLocked()) {
      waiting = [...list, ...waiting].slice(-1000);
      return;
    }
    // Se il portachiavi è chiuso basta dirlo una volta, non a ogni comando.
    if (!told) fail(e);
    told = true;
  }
}

/** Quanti comandi aspettano lo sblocco della cassaforte: chiudendo adesso andrebbero persi. */
export const heldBack = () => (settings.history && vault.locked ? waiting.length : 0);

addEventListener("vault", () => { if (!vault.locked && waiting.length) void flushDiary(); });

/** Dove annotare i comandi di questa connessione; `null` se non va fatto. `able`: la shell può dire l'esito. */
export function diaryOf(s: Session | null, able: boolean): Diary | null {
  if (!remembered(s)) return null;
  return {
    hook: able && settings.historyResult,
    add: (a) => {
      const [safe] = mask([{ ...a, out: [], keep: true }]).acts;
      waiting.push({ at: a.at, server: s.id, name: label(s), cmd: safe.cmd, code: a.code, took: a.took === undefined ? undefined : Math.round(a.took) });
      timer ||= window.setTimeout(() => void flushDiary(), 500);
    },
  };
}

/** Un giorno del calendario in millisecondi; `next`: il giorno dopo, così quello scelto è compreso. */
export function day(value: string, next = 0): number | null {
  const [y, m, d] = value.split("-").map(Number);
  const t = new Date(y, m - 1, d + next).getTime();
  return value && Number.isFinite(t) ? t : null;
}

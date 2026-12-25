// Shell di questo computer: elenco, scelta e shell predefinita.
import { invoke } from "@tauri-apps/api/core";
import type { Shell } from "./api";
import { engine } from "./i18n";
import { settings } from "./settings";

/** Shell trovate all'ultima ricerca. */
export let shells: Shell[] = [];
export async function loadShells() {
  shells = await invoke<Shell[]>("shells_list");
  return shells;
}

export const shellName = (s: Shell) => engine(s.name);
export const sameShell = (a: Shell | null, b: Shell | null) => a?.program === b?.program && a?.distro === b?.distro;

/** Divide gli argomenti agli spazi; le virgolette tengono insieme una frase. */
export const splitArgs = (text: string) =>
  [...text.matchAll(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g)].map(([a]) => a.replace(/"([^"]*)"|'([^']*)'/g, (_, d, s) => d ?? s));

/** La shell da aprire, con cartella e argomenti delle Impostazioni. */
export function localShell(chosen: Shell | null = settings.shell): Shell {
  const s = chosen ?? { name: "", program: "", args: [], distro: "", dir: "" };
  const custom = sameShell(chosen, settings.shell) && splitArgs(settings.shellArgs);
  return { ...s, args: chosen && custom && custom.length ? custom : s.args, dir: settings.shellDir };
}

/** Vero se nell'output c'è del testo, e non solo comandi per il terminale. */
export const hasText = (data: Uint8Array) =>
  !!new TextDecoder().decode(data).replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]|\x1b.|[\s\x00-\x1f]/g, "");

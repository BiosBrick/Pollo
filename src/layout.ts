// Disposizione delle schede: ordine, pannelli divisi e ciò che serve a ritrovarli.
import type { Session, Shell } from "./api";

/** Un pannello, oppure due metà con la parte di spazio della prima. */
export type Shape = null | { dir: "row" | "column"; at: number; a: Shape; b: Shape };

export interface Saved {
  /** Connessione del catalogo. */
  id?: string;
  /** Connessione rapida, non salvata nel catalogo. */
  session?: Partial<Session>;
  /** Terminale locale: il programma scelto, vuoto = quello predefinito. */
  shell?: Pick<Shell, "program" | "distro">;
  kind?: "File" | "Server";
  name?: string;
  pinned?: boolean;
  panes?: Shape;
  /** Lavori rimasti sul server, uno per pannello; vuoto = nessuno. */
  keep?: string[];
}

export const MAX_NAME = 80;
export const cleanName = (v: unknown) => (typeof v === "string" ? v.replace(/\s+/g, " ").trim().slice(0, MAX_NAME) : "");

/** Il file si può modificare a mano: una forma sbagliata diventa un solo pannello. */
export function readShape(v: unknown, left = { panes: 15 }): Shape {
  const s = v as Shape;
  if (!s || typeof s !== "object" || (s.dir !== "row" && s.dir !== "column") || left.panes-- <= 0) return null;
  const at = Number.isFinite(s.at) ? Math.min(0.9, Math.max(0.1, s.at)) : 0.5;
  return { dir: s.dir, at, a: readShape(s.a, left), b: readShape(s.b, left) };
}

/** Quanti pannelli ci sono in una forma. */
export const leaves = (s: Shape): number => (s ? leaves(s.a) + leaves(s.b) : 1);

/** Legge le schede salvate, anche quelle delle versioni precedenti: "id" oppure "id#File". */
export function readSaved(list: unknown): Saved[] {
  if (!Array.isArray(list)) return [];
  return list.flatMap((e): Saved[] => {
    if (typeof e === "string") {
      const [id, kind] = e.split("#");
      return id ? [{ id, ...((kind === "File" || kind === "Server") && { kind }) }] : [];
    }
    if (!e || typeof e !== "object") return [];
    const name = cleanName(e.name);
    const more: Saved = {
      ...((e.kind === "File" || e.kind === "Server") && { kind: e.kind }),
      ...(name && { name }), ...(e.pinned === true && { pinned: true }), ...(readShape(e.panes) && { panes: readShape(e.panes) }),
      ...(Array.isArray(e.keep) && { keep: e.keep.slice(0, 16).map((k: unknown) => (typeof k === "string" && /^s[\da-z-]{1,38}$/i.test(k) ? k : "")) }),
    };
    if (typeof e.id === "string" && e.id) return [{ id: e.id, ...more }];
    if (typeof e.session?.host === "string" && e.session.host) return [{ session: e.session, ...more }];
    if (typeof e.shell?.program === "string") return [{ shell: { program: e.shell.program, distro: String(e.shell.distro ?? "") }, ...more }];
    return [];
  });
}

/** Sposta una scheda; quelle fissate restano sempre prima delle altre. */
export function moved<T extends { pinned: boolean }>(list: T[], item: T, to: number): T[] {
  const rest = list.filter((x) => x !== item);
  const pins = rest.filter((x) => x.pinned).length;
  const at = item.pinned ? Math.min(pins, Math.max(0, to)) : Math.min(rest.length, Math.max(pins, to));
  return [...rest.slice(0, at), item, ...rest.slice(at)];
}

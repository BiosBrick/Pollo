// I due lati del gestore file: chi sono, e in che verso vanno i dati. `null` è questo computer.
import { address, hasFiles, label, type Session } from "./api";
import { tr } from "./i18n";

/** Testo e descrizione del pulsante che copia da un lato all'altro. */
export function arrow(from: string | null, to: string | null, right: boolean): [text: string, title: string] {
  const verb = from === null ? tr("Carica") : to === null ? tr("Scarica") : tr("Copia");
  const here = tr("Questo computer");
  return [right ? `${verb} →` : `← ${verb}`, tr`Da ${from ?? here} a ${to ?? here}`];
}

export const keyOf = (s: Session) => s.id || address(s);

/** Server tra cui scegliere, con l'indirizzo dove il nome non basta a distinguerli. */
export function choices(saved: Session[], open: (Session | null)[]): [key: string, name: string, session: Session][] {
  const all = new Map<string, Session>();
  // Una sessione aperta può non essere nel catalogo.
  for (const s of [...saved, ...open]) if (hasFiles(s) && !all.has(keyOf(s))) all.set(keyOf(s), s);
  const list = [...all.values()];
  return list.map((s) => [keyOf(s), list.some((x) => x !== s && label(x) === label(s)) ? `${label(s)} (${address(s)})` : label(s), s]);
}

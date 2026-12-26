// Uso da tastiera e con i lettori di schermo: parti comuni a tutta l'interfaccia.

/** La persona ha chiesto al sistema meno movimento. */
export const still = matchMedia("(prefers-reduced-motion: reduce)");
/** La persona ha chiesto al sistema più contrasto. */
export const sharp = matchMedia("(prefers-contrast: more)");

const CAN = 'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), summary, [tabindex="0"]';
/** Elementi raggiungibili con Tab dentro `root`, compreso `root`. */
export const reachable = (root: Element) =>
  [root, ...root.querySelectorAll(CAN)].filter((e): e is HTMLElement => e.matches(CAN) && !e.matches('[tabindex="-1"]') && e.getClientRects().length > 0);

let spoken: HTMLElement | null = null;
/** Fa leggere un messaggio dal lettore di schermo, senza spostare il focus. */
export function announce(text: string, urgent = false) {
  // Con una finestra modale aperta il resto della pagina è muto.
  const host = [...document.querySelectorAll("dialog:modal")].pop() ?? document.body;
  spoken?.remove();
  const region = (spoken = document.createElement("div"));
  region.className = "spoken";
  region.setAttribute("role", urgent ? "alert" : "status");
  host.append(region);
  // La zona deve esistere già quando il testo arriva.
  setTimeout(() => { region.textContent = text; }, 80);
}

/** Ritrova `at` anche dopo che la sua voce è stata ridisegnata: si riconosce da `data-key`. */
export function tracked(at: HTMLElement | null, root: ParentNode = document) {
  const item = at?.closest<HTMLElement>("[data-key]");
  const n = item ? reachable(item).indexOf(at!) : -1;
  return () => {
    if (!item || at!.isConnected) return at;
    const now = root.querySelector<HTMLElement>(`[data-key="${CSS.escape(item.dataset.key!)}"]`);
    return now && (reachable(now)[n] ?? reachable(now)[0]);
  };
}

/** Ridisegna `root` senza far perdere il posto a chi usa la tastiera. */
export function redraw(root: HTMLElement, draw: () => void) {
  const at = document.activeElement as HTMLElement | null;
  const place = at && root.contains(at) ? tracked(at, root) : null;
  draw();
  if (place && !at!.isConnected) place()?.focus();
}

/** Voce attiva di un elenco: il focus resta sull'elenco e il lettore legge la voce. */
let ids = 0;
export function point(list: HTMLElement, row?: Element) {
  if (row) list.setAttribute("aria-activedescendant", (row.id ||= `voce-${++ids}`));
  else list.removeAttribute("aria-activedescendant");
}

/** Divisorio spostabile anche con le frecce. `get`: posizione da 0 a 100; `move` riceve -1 o 1. */
export function splitter(el: HTMLElement, label: string, vertical: boolean, get: () => number, move: (step: number) => void) {
  el.tabIndex = 0;
  const say = () => el.setAttribute("aria-valuenow", String(Math.round(get())));
  for (const [k, v] of Object.entries({ role: "separator", "aria-label": label, "aria-orientation": vertical ? "vertical" : "horizontal", "aria-valuemin": "0", "aria-valuemax": "100" })) el.setAttribute(k, v);
  say();
  el.onfocus = say;
  el.onkeydown = (e) => {
    const step = { [vertical ? "ArrowLeft" : "ArrowUp"]: -1, [vertical ? "ArrowRight" : "ArrowDown"]: 1 }[e.key];
    if (!step) return;
    e.preventDefault();
    move(step);
    say();
  };
}

/** Nelle file di schede ci si sposta con le frecce; Invio o Spazio aprono. */
addEventListener("keydown", (e) => {
  const list = (e.target as HTMLElement).closest?.("[role=tablist]");
  if (!list || !(e.target as HTMLElement).matches("[role=tab]") || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
  const all = [...list.querySelectorAll<HTMLElement>("[role=tab]")];
  const i = all.indexOf(e.target as HTMLElement);
  const to = { ArrowRight: i + 1, ArrowLeft: i - 1 + all.length, Home: 0, End: all.length - 1 }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  all[to % all.length].focus();
});

/** Porta il focus nella zona dopo quella attuale. `enter`: come entrare in quella che ha un modo suo. */
export function nextZone(zones: HTMLElement[], enter: (zone: HTMLElement) => boolean) {
  const at = zones.findIndex((z) => z.contains(document.activeElement));
  for (let i = 1; i <= zones.length; i++) {
    const zone = zones[(at + i) % zones.length];
    if (zone.hidden) continue;
    if (enter(zone)) return;
    // Di una fila di schede conta quella scelta.
    const to = zone.querySelector<HTMLElement>("[role=tab][aria-selected=true]") ?? reachable(zone)[0];
    if (to) return to.focus();
  }
}

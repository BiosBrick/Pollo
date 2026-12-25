// Pagina delle scorciatoie: elenco delle azioni, ricerca e scelta dei nuovi tasti.
import { settings } from "./settings";
import { actions, assign, capture, combos, keysOf, original, owners, reserved, show, shown, usable, type Action } from "./shortcuts";
import { applySettings } from "./terminal";
import { confirm, h, iconButton } from "./ui";
import { tr } from "./i18n";

/** `drawn` è chiamata a ogni ridisegno; `stop` interrompe l'attesa dei tasti. */
export function shortcutList(drawn: () => void): { el: HTMLElement; reload: () => void; stop: () => void } {
  const list = h("div", { className: "shortcuts" });
  const find = h("input", { type: "search", placeholder: tr("Cerca un'azione o una connessione"), "aria-label": tr("Cerca un'azione o una connessione"), oninput: () => paint() });
  const all = h("button", { type: "button", onclick: () => void resetAll() }, tr("Ripristina tutte"));
  /** Azione che aspetta i tasti, e quello che c'è da dire su quelli premuti. */
  let waiting = "";
  let note = "";
  let clash: { id: string; combo: string } | null = null;

  const name = (a: Action) => a.name ?? a.title;
  const save = (keys: Record<string, string>) => {
    settings.keys = keys;
    applySettings();
  };
  const stop = () => {
    waiting = "";
    capture.on = false;
    removeEventListener("keydown", key, true);
    removeEventListener("blur", cancel);
    for (const type of ["focusin", "pointerdown"]) removeEventListener(type, away, true);
  };
  const cancel = () => { stop(); note = ""; paint(); };
  /** Chi passa ad altro non sta più scegliendo: i tasti tornano a chi li aspetta. */
  const away = (e: Event) => { if (!list.contains(e.target as Node)) cancel(); };

  /** Assegna, oppure segnala chi usa già quei tasti. */
  function give(id: string, combo: string) {
    const other = actions().find((a) => a.id !== id && owners(combo).includes(a.id));
    stop();
    note = "";
    clash = other ? { id, combo } : null;
    if (!other) save(assign(id, combo));
    paint(id);
  }

  function key(e: KeyboardEvent) {
    // La scheda può cambiare, o una domanda comparire, anche senza un clic.
    if (!list.getClientRects().length || document.querySelector("dialog[open]")) return cancel();
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.repeat) return;
    const bare = !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey;
    const id = waiting;
    if (bare && e.key === "Escape") { cancel(); return focus(id); }
    if (bare && (e.key === "Backspace" || e.key === "Delete")) {
      stop();
      note = "";
      save(assign(id, ""));
      return paint(id);
    }
    const combo = combos(e)[0];
    if (!combo) return;
    if (!usable(combo)) note = tr("Aggiungi Ctrl, Alt o il tasto comando: da solo questo tasto serve a scrivere.");
    else if (reserved(combo)) note = tr`${show(combo)} serve già al sistema o per copiare e incollare. Scegline un'altra.`;
    else return give(id, combo);
    paint();
  }

  function listen(id: string) {
    stop();
    clash = null;
    note = "";
    waiting = id;
    capture.on = true;
    addEventListener("keydown", key, true);
    addEventListener("blur", cancel);
    for (const type of ["focusin", "pointerdown"]) addEventListener(type, away, true);
    paint(id);
  }

  async function resetAll() {
    if (await confirm(tr("Ripristinare tutte le scorciatoie?"), tr("Tornano quelle originali. Le altre impostazioni non cambiano."), tr("Ripristina"))) save({});
  }

  const focus = (id: string) => list.querySelector<HTMLElement>(`[data-id="${CSS.escape(id)}"] .keys-now`)?.focus();

  function row(a: Action) {
    const mine = a.id === waiting;
    const now = h("button", { type: "button", className: "keys-now", onclick: () => (mine ? cancel() : listen(a.id)), title: tr("Cambia scorciatoia"), "aria-label": `${name(a)}: ${mine ? tr("Premi i nuovi tasti…") : shown(a.id) || tr("Nessuna")}` },
      mine ? tr("Premi i nuovi tasti…") : shown(a.id) ? h("kbd", {}, shown(a.id)) : tr("Nessuna"));
    const back = settings.keys[a.id] !== undefined && iconButton("refresh", original(a.id) ? tr`Torna a ${show(original(a.id))}` : tr("Togli la scorciatoia"), () => {
      if (original(a.id)) return give(a.id, original(a.id));
      const { [a.id]: _, ...rest } = settings.keys;
      save(rest);
      paint(a.id);
    });
    const other = clash?.id === a.id && actions().find((x) => x.id !== a.id && owners(clash!.combo).includes(x.id));
    const warn = other
      ? h("div", { className: "clash", role: "alert" }, h("span", {}, tr`${show(clash!.combo)} è già di "${name(other)}".`),
          h("button", { type: "button", onclick: () => { const { id, combo } = clash!; clash = null; save(assign(id, combo)); paint(id); } }, tr("Usala qui")),
          h("button", { type: "button", onclick: () => { clash = null; paint(a.id); } }, tr("Annulla")))
      : mine && h("small", { role: "status" }, note || tr("Esc per annullare, Canc per non avere nessuna scorciatoia."));
    return h("div", { className: "opt", "data-id": a.id }, h("span", { className: "about" }, h("strong", {}, name(a)), a.hint && h("small", {}, a.hint), warn), h("span", { className: "keys-end" }, back, now));
  }

  function paint(at = "") {
    const q = find.value.trim().toLowerCase();
    const found = actions().filter((a) => {
      if (q) return `${name(a)} ${a.hint ?? ""} ${shown(a.id)}`.toLowerCase().includes(q);
      // Connessioni e ricette possono essere centinaia: si vedono cercando, o se hanno già dei tasti.
      return !a.id.includes(":") || keysOf(a.id).length > 0 || settings.keys[a.id] !== undefined;
    }).sort((a, b) => +a.id.includes(":") - +b.id.includes(":"));
    list.replaceChildren(...found.slice(0, 200).map(row), ...(found.length ? [] : [h("p", { className: "empty" }, tr("Nessun risultato."))]));
    all.disabled = !Object.keys(settings.keys).length;
    drawn();
    if (at) focus(at);
  }

  return { el: h("div", {}, h("div", { className: "shortcuts-bar" }, find, all), list), reload: () => paint(), stop };
}

// Palette comandi: ogni azione, sessione e ricetta a portata di tastiera.
import { point } from "./access";
import { h, fail } from "./ui";
import { tr } from "./i18n";

export interface Command {
  title: string;
  hint?: string;
  /** Scorciatoia, già scritta per essere letta. */
  keys?: string;
  run: () => unknown;
}

/** Punteggio di corrispondenza a lettere sparse; più basso è meglio, -1 = no. */
function score(text: string, query: string): number {
  const t = text.toLowerCase();
  const direct = t.indexOf(query);
  if (direct >= 0) return direct;
  let at = -1;
  let gaps = 100;
  for (const c of query) {
    const next = t.indexOf(c, at + 1);
    if (next < 0) return -1;
    gaps += next - at;
    at = next;
  }
  return gaps;
}

export function openPalette(commands: Command[], fallback: (text: string) => Command | null = () => null, placeholder = tr("Cerca azioni, connessioni e ricette, o scrivi utente@host")) {
  if (document.querySelector("dialog[open]")) return;
  const input = h("input", { type: "text", placeholder, spellcheck: false, role: "combobox", "aria-expanded": "true", "aria-controls": "palette-list", "aria-label": placeholder });
  const list = h("div", { id: "palette-list", role: "listbox", "aria-label": tr("Palette comandi") });
  const d = h("dialog", { className: "palette", "aria-label": tr("Palette comandi") }, input, list);
  const back = document.activeElement as HTMLElement | null;
  let shown: Command[] = [];
  let at = 0;
  let picked: Command | null = null;

  const choose = (c: Command | undefined) => {
    if (!c) return;
    picked = c;
    d.close();
  };
  const paint = () => {
    [...list.children].forEach((e, i) => e.setAttribute("aria-selected", String(i === at)));
    point(input, shown.length ? list.children[at] : undefined);
    list.children[at]?.scrollIntoView({ block: "nearest" });
  };
  const update = () => {
    const q = input.value.trim().toLowerCase();
    const extra = fallback(input.value);
    shown = commands
      .map((c, i) => ({ c, i, s: q ? score([c.title, c.hint, c.keys].filter(Boolean).join(" "), q) : 0 }))
      .filter((x) => x.s >= 0)
      .sort((a, b) => a.s - b.s || a.i - b.i)
      .slice(0, 80)
      .map((x) => x.c);
    if (extra) shown.unshift(extra);
    at = 0;
    list.replaceChildren(
      ...shown.map((c) => {
        const row = h("div", { className: "row", role: "option" }, h("span", { className: "name" }, c.title), h("small", {}, c.hint ?? ""), c.keys && h("kbd", {}, c.keys));
        row.onclick = () => choose(c);
        return row;
      }),
    );
    if (!shown.length) list.append(h("p", { className: "empty" }, tr("Nessun risultato.")));
    paint();
  };
  input.oninput = update;
  input.onkeydown = (e) => {
    if (e.key === "ArrowDown") at = Math.min(shown.length - 1, at + 1);
    else if (e.key === "ArrowUp") at = Math.max(0, at - 1);
    else if (e.key === "Enter") { e.preventDefault(); return choose(shown[at]); }
    else return;
    e.preventDefault();
    paint();
  };
  d.onclick = (e) => { if (e.target === d) d.close(); };
  // L'azione parte dopo aver restituito il focus, così può spostarlo altrove.
  d.onclose = () => {
    d.remove();
    back?.focus();
    const c = picked;
    if (c) void (async () => c.run())().catch(fail);
  };
  document.body.append(d);
  d.showModal();
  update();
}

import { announce, tracked } from "./access";
import { trace } from "./diary";
import { engine, tr } from "./i18n";
import { askHelp, helpFor } from "./trouble";

let titles = 0;
type Child = Node | string | null | undefined | false;

export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Record<string, unknown> = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  // Host, utenti e comandi non sono prosa: il sistema non deve "correggerli".
  if (tag === "input" || tag === "textarea") {
    for (const k of ["autocorrect", "autocapitalize", "autocomplete"]) e.setAttribute(k, "off");
    e.spellcheck = false;
  }
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === false) continue;
    if (k in e && !k.startsWith("aria")) (e as unknown as Record<string, unknown>)[k] = v;
    else e.setAttribute(k, String(v));
  }
  e.append(...children.filter((c): c is Node | string => !!c));
  // Il lettore di schermo annuncia una finestra con il suo titolo.
  const title = tag === "dialog" && !e.hasAttribute("aria-label") && e.querySelector("h2");
  if (title) e.setAttribute("aria-labelledby", (title.id ||= `titolo-${++titles}`));
  return e;
}

const PATHS = {
  plus: "M8 3v10M3 8h10",
  close: "M4 4l8 8M12 4l-8 8",
  check: "M3 8.5l3.2 3.2L13 5",
  right: "M2 3h12v10H2zM8 3v10",
  down: "M2 3h12v10H2zM2 8h12",
  term: "M3 4l4 4-4 4M8 12h5",
  cast: "M8 8v0M5 5a4 4 0 000 6M11 5a4 4 0 010 6M3 3a7 7 0 000 10M13 3a7 7 0 010 10",
  up: "M8 13V3M4 7l4-4 4 4",
  refresh: "M13 8a5 5 0 11-1.5-3.5M13 2v3h-3",
  upload: "M8 11V3M5 6l3-3 3 3M3 13h10",
  folder: "M2 4h4l1.5 2H14v7H2z",
  file: "M4 2h5l3 3v9H4zM9 2v3h3",
  edit: "M3 13l1-3 7-7 2 2-7 7z",
  book: "M3 3h6a2 2 0 012 2v8H5a2 2 0 01-2-2zM13 5v8h-2",
  screen: "M2 3h12v8H2zM6 14h4M8 11v3",
  gear: "M2 5h6M12 5h2M10 3v4M2 11h2M8 11h6M6 9v4",
  home: "M2 8l6-5 6 5M4 7v6h8V7",
  star: "M8 2l1.8 3.8 4.2.5-3.1 2.9.8 4.1L8 11.3l-3.7 2 .8-4.1L2 6.3l4.2-.5z",
  more: "M3 8h.01M8 8h.01M13 8h.01",
  pulse: "M1 8h3l2-5 3 10 2-5h4",
  save: "M4 2h8v12l-4-3-4 3z",
  cable: "M5 2v4M11 2v4M3 6h10v2a5 5 0 01-10 0zM8 13v2",
  key: "M10 6a3 3 0 11-2.6 4.5L4 14H2v-2l3.6-3.6A3 3 0 0110 6z",
  fleet: "M2 3h12v3H2zM2 7h12v3H2zM2 11h12v3H2z",
  spark: "M8 2l1.4 4.6L14 8l-4.6 1.4L8 14l-1.4-4.6L2 8l4.6-1.4z",
  warn: "M8 2.5L14 13H2zM8 6.5v3M8 11.2v.3",
  record: "M8 3.5a4.5 4.5 0 100 9 4.5 4.5 0 000-9zM8 7a1 1 0 100 2 1 1 0 000-2z",
  stop: "M4.5 4.5h7v7h-7z",
  pause: "M5.5 4v8M10.5 4v8",
  play: "M5 3l8 5-8 5z",
  search: "M7 3a4 4 0 100 8 4 4 0 000-8zM10 10l4 4",
  moon: "M13.5 9.6A5.8 5.8 0 116.4 2.5a4.6 4.6 0 007.1 7.1z",
  sun: "M8 5.2a2.8 2.8 0 100 5.6 2.8 2.8 0 000-5.6zM8 1.2v1.4M8 13.4v1.4M1.2 8h1.4M13.4 8h1.4M3.2 3.2l1 1M11.8 11.8l1 1M12.8 3.2l-1 1M4.2 11.8l-1 1",
  copy: "M6 6h7v7H6zM10 6V3H3v7h3",
  trash: "M3 4.5h10M6 4.5V3h4v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5M7 7v3.5M9 7v3.5",
  back: "M10 3L5 8l5 5",
  globe: "M8 2a6 6 0 100 12A6 6 0 008 2zM2 8h12M8 2c2.2 2 2.2 10 0 12M8 2c-2.2 2-2.2 10 0 12",
  chip: "M4.5 4.5h7v7h-7zM6.5 2v2.5M9.5 2v2.5M6.5 11.5V14M9.5 11.5V14M2 6.5h2.5M2 9.5h2.5M11.5 6.5H14M11.5 9.5H14",
  disks: "M3 2h10v12H3zM3 6h10M3 10h10M5.5 4v0M5.5 8v0M5.5 12v0",
  history: "M3 8a5 5 0 101.5-3.6M3 2.5v3h3M8 5.5V8l2 1.5",
  info: "M8 2a6 6 0 100 12A6 6 0 008 2zM8 7.5V11M8 5v0",
  pin: "M5.5 2h5M6.5 2v5L4 9.5h8L9.5 7V2M8 9.5V14",
  keys: "M1.5 4h13v8h-13zM4 6.5v0M6.7 6.5v0M9.4 6.5v0M12 6.5v0M5 9.5h6",
  shield: "M8 1.8l5 1.9v3.9c0 3.1-2 5.3-5 6.6-3-1.3-5-3.5-5-6.6V3.7z",
  look: "M8 2a6 6 0 100 12c1.2 0 1.5-.8 1-1.6-.6-1 0-2 1.2-2H12a2 2 0 002-2.2A6 6 0 008 2zM5 8v0M6.5 5.2v0M10 5.2v0",
};

export type IconName = keyof typeof PATHS;
export function icon(name: keyof typeof PATHS): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("aria-hidden", "true");
  const p = document.createElementNS(ns, "path");
  p.setAttribute("d", PATHS[name]);
  svg.append(p);
  return svg;
}

export function iconButton(name: keyof typeof PATHS, title: string, onclick: (e: MouseEvent) => void) {
  return h("button", { className: "icon", title, "aria-label": title, type: "button", onclick }, icon(name));
}

/** Pulsante verso la pagina che spiega un errore; `null` se non ce n'è una. */
export function helpButton(text: string) {
  const page = helpFor(text);
  return page && h("button", { type: "button", className: "help-button", onclick: () => askHelp(page) }, tr("Come risolvere"));
}

let toasts: HTMLElement | null = null;
function pop(t: HTMLElement) {
  toasts ??= document.body.appendChild(h("div", { id: "toasts", popover: "manual" }));
  toasts.append(t);
  // Riaprendolo torna sopra a eventuali finestre modali.
  if (toasts.matches(":popover-open")) toasts.hidePopover();
  toasts.showPopover();
}

/** Un messaggio che resta finché serve; chi lo mostra lo toglie. */
export function stay(text: string): () => void {
  const t = h("div", { className: "toast" }, text);
  pop(t);
  announce(text, true);
  return () => t.remove();
}

/** `action`: pulsante accanto al testo, es. "Annulla"; il messaggio resta più a lungo. */
export function toast(text: string, error = false, action?: [string, () => unknown]) {
  const page = error && !action && helpFor(text);
  if (page) action = [tr("Come risolvere"), () => askHelp(page)];
  const t = h("div", { className: error ? "toast error" : "toast" }, text);
  t.onclick = () => t.remove();
  if (action) t.append(h("button", { type: "button", onclick: () => void (async () => action[1]())().catch(fail) }, action[0]));
  pop(t);
  announce(action ? `${text} ${action[0]}` : text, error);
  // Chi lo sta leggendo o è arrivato al pulsante non lo vede sparire.
  const leave = () => { if (t.matches(":hover, :focus-within")) setTimeout(leave, 2000); else t.remove(); };
  setTimeout(leave, action ? 12000 : error ? 9000 : 4000);
}

export const fail = (e: unknown) => { trace(e); toast(engine(e), true); };

export interface DialogField {
  name: string;
  label: string;
  type?: "text" | "password" | "number" | "select" | "checkbox" | "area";
  value?: string;
  placeholder?: string;
  hint?: string;
  required?: boolean;
  options?: [string, string][];
  /** Mostra il campo solo quando la condizione è vera. */
  when?: (v: Record<string, string>) => boolean;
  /** Valori proposti mentre si scrive. */
  suggest?: string[];
  /** Raggruppa i campi in una sezione richiudibile; "+" iniziale = già aperta. */
  group?: string;
  /** Pulsante accanto al campo, es. "Sfoglia". */
  pick?: { label: string; run: () => Promise<string | null> };
}

export interface DialogOptions {
  title: string;
  message?: string;
  fields?: DialogField[];
  ok?: string;
  cancel?: string;
  danger?: boolean;
  signal?: AbortSignal;
}

/** Finestra modale; restituisce i valori, o `null` se annullata. */
export function dialog(o: DialogOptions): Promise<Record<string, string> | null> {
  return new Promise((resolve) => {
    const back = tracked(document.activeElement as HTMLElement | null);
    const inputs = new Map<string, HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>();
    const rows: [DialogField, HTMLElement][] = [];
    const values = () =>
      Object.fromEntries(
        [...inputs].map(([k, i]) => [
          k,
          i instanceof HTMLInputElement && i.type === "checkbox" ? (i.checked ? "1" : "") : i.value,
        ]),
      );
    const sync = () => {
      const v = values();
      for (const [f, row] of rows) {
        const show = !f.when || f.when(v);
        row.hidden = !show;
        inputs.get(f.name)!.disabled = !show;
      }
    };
    for (const f of o.fields ?? []) {
      let input: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement;
      if (f.type === "select") {
        input = h("select", {}, ...f.options!.map(([v, t]) => h("option", { value: v }, t)));
        input.value = f.value ?? "";
      } else if (f.type === "area") {
        input = h("textarea", { rows: 5, spellcheck: false, required: !!f.required, placeholder: f.placeholder ?? "", value: f.value ?? "" });
      } else {
        input = h("input", {
          type: f.type ?? "text", placeholder: f.placeholder ?? "", required: !!f.required,
          autocomplete: "off", spellcheck: false, autocapitalize: "off",
        });
        if (f.type === "checkbox") { input.checked = !!f.value; input.className = "switch"; }
        else input.value = f.value ?? "";
      }
      input.oninput = sync;
      inputs.set(f.name, input);
      let hints: HTMLElement | undefined;
      if (f.suggest?.length) {
        const id = `suggest-${f.name}`;
        hints = h("datalist", { id }, ...f.suggest.map((v) => h("option", { value: v })));
        input.setAttribute("list", id);
      }
      const line = h("span", { className: "line" }, input);
      if (f.pick) {
        const run = async () => {
          const v = await f.pick!.run();
          if (v !== null) input.value = v;
        };
        line.append(h("button", { type: "button", onclick: () => void run().catch(fail) }, f.pick.label));
      }
      const row = h(
        "label",
        { className: f.type === "checkbox" ? "field check" : "field" },
        h("span", {}, f.label),
        line,
        hints,
        f.hint && h("small", {}, f.hint),
      );
      rows.push([f, row]);
    }
    const groups = new Map<string, HTMLDetailsElement>();
    const body: Node[] = [];
    for (const [f, row] of rows) {
      if (!f.group) {
        body.push(row);
        continue;
      }
      let g = groups.get(f.group);
      if (!g) {
        g = h("details", { open: f.group.startsWith("+") }, h("summary", {}, f.group.replace("+", "")));
        groups.set(f.group, g);
        body.push(g);
      }
      g.append(row);
    }
    const cancel = h("button", { type: "button" }, o.cancel ?? tr("Annulla"));
    const d = h(
      "dialog",
      {},
      h(
        "form",
        { method: "dialog" },
        h("h2", {}, o.title),
        o.message && h("p", {}, o.message),
        o.message && helpButton(o.message),
        ...body,
        h("menu", {}, cancel, h("button", { className: o.danger ? "danger" : "primary", type: "submit" }, o.ok ?? "OK")),
      ),
    );
    let result: Record<string, string> | null = null;
    d.querySelector("form")!.onsubmit = () => { result = values(); };
    cancel.onclick = () => d.close();
    d.onclose = () => {
      d.remove();
      back()?.focus();
      resolve(result);
    };
    o.signal?.addEventListener("abort", () => d.close());
    document.body.append(d);
    sync();
    d.showModal();
    // Le azioni pericolose non partono con un Invio distratto.
    if (o.danger) cancel.focus();
    else d.querySelector<HTMLElement>(".field:not([hidden]) :is(input, select, textarea)")?.focus();
  });
}

export const confirm = (title: string, message: string, ok: string, danger = true) =>
  dialog({ title, message, ok, danger }).then((r) => r !== null);

/** Testo, azione e scorciatoia da mostrare accanto. */
/** Testo, azione, scorciatoia e, se qui non si può fare, il motivo. */
export type MenuItem = [string, () => unknown, string?, string?] | null;

export function menu(e: MouseEvent, items: MenuItem[]) {
  e.preventDefault();
  document.querySelector(".menu")?.remove();
  const back = tracked(document.activeElement as HTMLElement | null);
  const m = h("div", { className: "menu", role: "menu" });
  const close = () => {
    const inside = m.contains(document.activeElement);
    m.remove();
    if (inside) back()?.focus();
    removeEventListener("pointerdown", outside, true);
    removeEventListener("keydown", key, true);
  };
  const outside = (ev: Event) => { if (!m.contains(ev.target as Node)) close(); };
  const key = (ev: KeyboardEvent) => {
    const all = [...m.querySelectorAll("button")];
    const i = all.indexOf(document.activeElement as HTMLButtonElement);
    if (ev.key === "Escape" || ev.key === "Tab") close();
    else if (ev.key === "Home") all[0].focus();
    else if (ev.key === "End") all[all.length - 1].focus();
    else if (ev.key === "ArrowDown") all[(i + 1) % all.length].focus();
    else if (ev.key === "ArrowUp") all[(i - 1 + all.length) % all.length].focus();
    else return;
    ev.preventDefault();
    ev.stopPropagation();
  };
  for (const it of items) {
    if (!it) m.append(h("hr"));
    else {
      const run = async () => { close(); await it[1](); };
      const why = it[3];
      // Resta raggiungibile da tastiera: chi non può usarla deve sapere perché.
      m.append(h("button", { role: "menuitem", type: "button", "aria-disabled": why ? "true" : null, onclick: () => { if (!why) void run().catch(fail); } }, h("span", {}, it[0], why && h("small", {}, why)), it[2] && h("kbd", {}, it[2])));
    }
  }
  m.oncontextmenu = (ev) => ev.preventDefault();
  document.body.append(m);
  // Premuto da tastiera un pulsante non ha un punto: il menu si apre sotto di lui.
  const at = !e.clientX && !e.clientY && e.target instanceof Element ? (e.target.closest("button") ?? e.target).getBoundingClientRect() : { left: e.clientX, bottom: e.clientY };
  m.style.left = `${Math.min(at.left, innerWidth - m.offsetWidth - 6)}px`;
  m.style.top = `${Math.min(at.bottom, innerHeight - m.offsetHeight - 6)}px`;
  m.querySelector("button")?.focus();
  addEventListener("pointerdown", outside, true);
  addEventListener("keydown", key, true);
}

/** Maiusc+F10 o tasto Menu: lo stesso menu del clic destro. Nel terminale il tasto è del server. */
addEventListener("keydown", (e) => {
  const at = e.target as HTMLElement;
  if (!(e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) || at.closest(".xterm, input, textarea, dialog, .menu")) return;
  const row = at.querySelector<HTMLElement>('[aria-selected="true"]') ?? at;
  const r = row.getBoundingClientRect();
  e.preventDefault();
  row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + 24, clientY: r.bottom }));
});

/** Trascinamento di un divisorio. */
export function drag(e: PointerEvent, move: (ev: PointerEvent) => void, end?: () => void) {
  e.preventDefault();
  const stop = () => {
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", stop);
    end?.();
  };
  addEventListener("pointermove", move);
  addEventListener("pointerup", stop);
}

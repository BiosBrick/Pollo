import { engine, tr } from "./i18n";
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
  return e;
}

const PATHS = {
  plus: "M8 3v10M3 8h10",
  close: "M4 4l8 8M12 4l-8 8",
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
  play: "M5 3l8 5-8 5z",
  search: "M7 3a4 4 0 100 8 4 4 0 000-8zM10 10l4 4",
  theme: "M8 3a5 5 0 100 10zM8 3a5 5 0 010 10",
};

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

let toasts: HTMLElement | null = null;
export function toast(text: string, error = false) {
  toasts ??= document.body.appendChild(h("div", { id: "toasts", role: "status", popover: "manual" }));
  const t = h("div", { className: error ? "toast error" : "toast" }, text);
  t.onclick = () => t.remove();
  toasts.append(t);
  // Riaprendolo torna sopra a eventuali finestre modali.
  if (toasts.matches(":popover-open")) toasts.hidePopover();
  toasts.showPopover();
  setTimeout(() => t.remove(), error ? 9000 : 4000);
}

export const fail = (e: unknown) => toast(engine(e), true);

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
    const back = document.activeElement as HTMLElement | null;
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
        if (f.type === "checkbox") input.checked = !!f.value;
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
        ...body,
        h("menu", {}, cancel, h("button", { className: o.danger ? "danger" : "primary", type: "submit" }, o.ok ?? "OK")),
      ),
    );
    let result: Record<string, string> | null = null;
    d.querySelector("form")!.onsubmit = () => { result = values(); };
    cancel.onclick = () => d.close();
    d.onclose = () => {
      d.remove();
      back?.focus();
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

export interface Choice<T> {
  icon: keyof typeof PATHS;
  title: string;
  text: string;
  value: T;
}

/** Scelta tra poche alternative, con pulsanti grandi e spiegati. */
export function choose<T>(title: string, choices: Choice<T>[], message = ""): Promise<T | null> {
  return new Promise((resolve) => {
    let result: T | null = null;
    const d = h(
      "dialog",
      { className: "choose" },
      h("h2", {}, title),
      message && h("p", {}, message),
      ...choices.map((c) =>
        h("button", { type: "button", className: "choice", onclick: () => { result = c.value; d.close(); } },
          icon(c.icon), h("span", {}, h("strong", {}, c.title), h("small", {}, c.text)))),
      h("menu", {}, h("button", { type: "button", onclick: () => d.close() }, tr("Annulla"))),
    );
    d.onclose = () => { d.remove(); resolve(result); };
    document.body.append(d);
    d.showModal();
  });
}

export const confirm = (title: string, message: string, ok: string, danger = true) =>
  dialog({ title, message, ok, danger }).then((r) => r !== null);

export type MenuItem = [string, () => unknown] | null;

export function menu(e: MouseEvent, items: MenuItem[]) {
  e.preventDefault();
  document.querySelector(".menu")?.remove();
  const m = h("div", { className: "menu", role: "menu" });
  const close = () => {
    m.remove();
    removeEventListener("pointerdown", outside, true);
    removeEventListener("keydown", key, true);
  };
  const outside = (ev: Event) => { if (!m.contains(ev.target as Node)) close(); };
  const key = (ev: KeyboardEvent) => {
    const all = [...m.querySelectorAll("button")];
    const i = all.indexOf(document.activeElement as HTMLButtonElement);
    if (ev.key === "Escape") close();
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
      m.append(h("button", { role: "menuitem", type: "button", onclick: () => void run().catch(fail) }, it[0]));
    }
  }
  m.oncontextmenu = (ev) => ev.preventDefault();
  document.body.append(m);
  m.style.left = `${Math.min(e.clientX, innerWidth - m.offsetWidth - 6)}px`;
  m.style.top = `${Math.min(e.clientY, innerHeight - m.offsetHeight - 6)}px`;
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

type Child = Node | string | null | undefined | false;

export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Record<string, unknown> = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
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

export const fail = (e: unknown) => toast(String(e), true);

export interface DialogField {
  name: string;
  label: string;
  type?: "text" | "password" | "number" | "select" | "checkbox";
  value?: string;
  placeholder?: string;
  hint?: string;
  required?: boolean;
  options?: [string, string][];
  /** Mostra il campo solo quando la condizione è vera. */
  when?: (v: Record<string, string>) => boolean;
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
    const inputs = new Map<string, HTMLInputElement | HTMLSelectElement>();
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
      let input: HTMLInputElement | HTMLSelectElement;
      if (f.type === "select") {
        input = h("select", {}, ...f.options!.map(([v, t]) => h("option", { value: v }, t)));
        input.value = f.value ?? "";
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
        f.hint && h("small", {}, f.hint),
      );
      rows.push([f, row]);
    }
    const cancel = h("button", { type: "button" }, o.cancel ?? "Annulla");
    const d = h(
      "dialog",
      {},
      h(
        "form",
        { method: "dialog" },
        h("h2", {}, o.title),
        o.message && h("p", {}, o.message),
        ...rows.map(([, r]) => r),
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
    else d.querySelector<HTMLElement>(".field:not([hidden]) :is(input, select)")?.focus();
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
  document.body.append(m);
  m.style.left = `${Math.min(e.clientX, innerWidth - m.offsetWidth - 6)}px`;
  m.style.top = `${Math.min(e.clientY, innerHeight - m.offsetHeight - 6)}px`;
  m.querySelector("button")?.focus();
  addEventListener("pointerdown", outside, true);
  addEventListener("keydown", key, true);
}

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

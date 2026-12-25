// Aiuto dentro l'app: le stesse pagine di docs/guide, leggibili senza internet.
import { invoke } from "@tauri-apps/api/core";
import { parse, plain, type Block, type Inline } from "./help-text";
import { openView, type View } from "./terminal";
import { fail, h, icon, iconButton } from "./ui";
import { lang, tr } from "./i18n";

const files = import.meta.glob<string>("../docs/guide/*/*.md", { query: "?raw", import: "default", eager: true });
const images = import.meta.glob<string>("../docs/guide/*/*.webp", { query: "?url", import: "default", eager: true });
const root = `../docs/guide/${lang === "it" ? "it" : "en"}/`;
const read = (page: string) => files[`${root}${page}.md`];

/** Pagina aperta l'ultima volta. */
let now = "index";
let paint: (() => void) | null = null;

function piece(x: Inline, go: (page: string) => void): Node | string {
  if (x.kind === "text") return x.text;
  if (x.kind !== "link") return h(x.kind, {}, x.text);
  const page = /^([\w-]+)\.md$/.exec(x.to)?.[1];
  return h("a", { href: page ? `#${page}` : x.to, onclick: (e: MouseEvent) => {
    e.preventDefault();
    if (page) go(page);
    else void invoke("open_link", { url: x.to }).catch(fail);
  } }, x.text);
}

function block(b: Block, go: (page: string) => void): HTMLElement {
  const line = (l: Inline[]) => l.map((x) => piece(x, go));
  if (b.kind === "title") return h(`h${b.level}` as "h1", b.level === 1 ? { tabIndex: -1 } : {}, ...line(b.line));
  if (b.kind === "list") return h(b.ordered ? "ol" : "ul", {}, ...b.items.map((i) => h("li", {}, ...line(i))));
  if (b.kind === "code") return h("pre", {}, b.text);
  if (b.kind === "image") return h("img", { src: images[root + b.src], alt: b.alt });
  return h("p", { className: b.kind === "note" ? "note" : "" }, ...line(b.line));
}

/** Riempie `el` con una pagina e porta lì la lettura. */
function fill(el: HTMLElement, page: string, go: (page: string) => void, focus: boolean) {
  el.replaceChildren(h("article", { className: "help-page" }, ...parse(read(page) ?? read("index")).map((b) => block(b, go))));
  el.scrollTop = 0;
  if (focus) el.querySelector("h1")?.focus({ preventScroll: true });
}

function view(): View {
  const main = h("section", {});
  const list = h("nav", { className: "tape-list", "aria-label": tr("Aiuto") });
  const go = (page: string) => { now = page; draw(true); };
  // L'indice delle pagine è a sua volta una pagina.
  const groups = parse(read("index")).flatMap((b): HTMLElement[] => {
    if (b.kind === "title" && b.level === 2) return [h("h3", {}, plain(b.line))];
    return b.kind === "list" ? b.items.flatMap((i) => i.flatMap((x) => {
      const page = x.kind === "link" && x.to.replace(/\.md$/, "");
      return page && read(page) ? [h("button", { type: "button", "data-page": page, onclick: () => go(page) }, h("span", {}, x.text))] : [];
    })) : [];
  });
  list.append(...groups);
  const draw = (focus: boolean) => {
    for (const b of list.querySelectorAll("button")) b.setAttribute("aria-current", String(b.dataset.page === now));
    fill(main, now, go, focus);
  };
  paint = () => draw(true);
  draw(false);
  return {
    el: h("div", { className: "view guides help" }, h("aside", {}, h("h2", {}, tr("Aiuto")), h("small", {}, tr("Si legge anche senza internet")), list), main),
    live: false,
    dispose: () => { paint = null; },
  };
}

/** Sopra una domanda già aperta la pagina è una finestra: chiudendola si torna alla domanda. */
function over(page: string) {
  const back = document.activeElement as HTMLElement | null;
  const body = h("div", { className: "stage" });
  const go = (p: string) => fill(body, p, go, true);
  const d: HTMLDialogElement = h("dialog", { className: "wizard help-over", "aria-label": tr("Aiuto") },
    h("header", {}, icon("info"), h("strong", { className: "grow" }, tr("Aiuto")), iconButton("close", tr("Chiudi"), () => d.close())), body);
  d.onclose = () => { d.remove(); back?.focus(); };
  document.body.append(d);
  d.showModal();
  go(page);
}

export function openHelp(page = "index") {
  if (document.querySelector("dialog:modal")) return over(page);
  now = page;
  openView(tr("Aiuto"), view);
  paint?.();
}

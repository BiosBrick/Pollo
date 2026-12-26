// Elenchi lunghi: si disegna solo ciò che si vede, più un po' di margine per chi scorre in fretta.
import { h } from "./ui";

/** Righe da avere nella pagina: quelle in vista, una schermata prima e una dopo, e `keep` ovunque sia. */
export function span(top: number, view: number, row: number, count: number, keep = -1): number[] {
  const extra = Math.max(10, Math.ceil(view / row));
  // Dopo un filtro l'elenco può essere più corto del punto a cui si era arrivati.
  const from = Math.max(0, Math.min(Math.floor(top / row), count - 1) - extra);
  const to = Math.min(count, Math.ceil((top + view) / row) + extra);
  const out: number[] = [];
  if (keep >= 0 && keep < from && keep < count) out.push(keep);
  for (let i = from; i < to; i++) out.push(i);
  if (keep >= Math.max(to, from) && keep < count) out.push(keep);
  return out;
}

/**
 * Righe tutte alte uguali in un elenco che scorre. `data-i` dice quale voce è ciascuna;
 * al posto delle altre c'è uno spazio vuoto alto quanto loro.
 */
export class Rows {
  private made = new Map<number, HTMLElement>();
  private count = 0;
  private make: (i: number) => HTMLElement = () => h("div");
  private dress: (row: HTMLElement, i: number) => void = () => {};
  private keep = -1;
  private tall = 28;

  constructor(private list: HTMLElement) {
    list.addEventListener("scroll", () => this.draw(), { passive: true });
    // Anche quando l'elenco compare, o cambia la dimensione dei testi.
    new ResizeObserver(() => this.draw()).observe(list);
  }

  /** Elenco nuovo: `make` crea una riga, `dress` ne aggiorna la selezione. */
  fill(count: number, make = this.make, dress = this.dress) {
    Object.assign(this, { count, make, dress });
    // Vuotandolo tornerebbe in cima: aggiornando una cartella si resta dove si era.
    const top = this.list.scrollTop;
    this.made.clear();
    this.list.replaceChildren();
    this.keep = -1;
    this.draw(top);
    this.list.scrollTop = top;
  }

  /** La selezione è cambiata. `keep`: voce della tastiera, che il lettore di schermo deve sempre trovare. */
  paint(keep = -1): HTMLElement | undefined {
    this.keep = keep;
    this.draw();
    this.made.forEach(this.dress);
    return this.made.get(keep);
  }

  /** Porta in vista una voce, anche se non è disegnata. */
  show(i: number) {
    const top = i * this.tall;
    if (top < this.list.scrollTop) this.list.scrollTop = top;
    else if (top + this.tall > this.list.scrollTop + this.list.clientHeight) this.list.scrollTop = top + this.tall - this.list.clientHeight;
    this.draw();
  }

  private draw(top = this.list.scrollTop) {
    if (!this.count) return;
    const { list, made, count } = this;
    this.tall = made.values().next().value?.getBoundingClientRect().height || this.tall;
    const want = span(top, list.clientHeight, this.tall, count, this.keep);
    if (want.length === made.size && want.every((i) => made.has(i))) return this.space(want);
    const wanted = new Set(want);
    for (const [i, row] of made) if (!wanted.has(i)) { row.remove(); made.delete(i); }
    let next: Element | null = null;
    // Dal fondo: ogni riga si mette prima della successiva, quelle già al loro posto non si toccano.
    for (const i of [...want].reverse()) {
      let row = made.get(i);
      if (!row) {
        made.set(i, (row = this.make(i)));
        row.dataset.i = String(i);
        // Le altre righe non ci sono: al lettore di schermo si dice quante sono e a che punto è.
        row.setAttribute("aria-setsize", String(count));
        row.setAttribute("aria-posinset", String(i + 1));
        this.dress(row, i);
      }
      if (row.parentNode !== list || row.nextElementSibling !== next) list.insertBefore(row, next);
      next = row;
    }
    this.space(want);
  }

  /** I margini tengono il posto delle righe assenti: niente elementi estranei tra le voci. */
  private space(want: number[]) {
    want.forEach((i, n) => {
      const { style } = this.made.get(i)!;
      const gap = (lines: number) => (lines ? `${lines * this.tall}px` : "");
      const [above, below] = [gap(i - (want[n - 1] ?? -1) - 1), n === want.length - 1 ? gap(this.count - i - 1) : ""];
      if (style.marginTop !== above) style.marginTop = above;
      if (style.marginBottom !== below) style.marginBottom = below;
    });
  }
}

/** Voce sotto quell'elemento, o -1. */
export const indexOf = (row: Element | null) => Number((row as HTMLElement | null)?.dataset.i ?? -1);

// ---- schede del catalogo ----

/**
 * Voci complete solo quando stanno per vedersi, dentro `root` che scorre. La funzione che restituisce
 * chiama `fill` quando serve; `now` = subito. Il nome della voce deve esserci sempre: chi usa Tab
 * o un lettore di schermo la raggiunge comunque.
 */
export function lazily(root: HTMLElement) {
  const later = new WeakMap<Element, () => void>();
  /** Voci vicine a ciò che si vede: ridisegnando nascono già complete. */
  const near = new Set<string>();
  const watch = new IntersectionObserver((seen) => {
    for (const { target, isIntersecting } of seen) {
      const key = (target as HTMLElement).dataset.key!;
      // Ridisegnando l'elenco quelle vecchie spariscono: non dicono nulla su cosa si vede.
      if (!target.isConnected) { watch.unobserve(target); continue; }
      if (!isIntersecting) { near.delete(key); continue; }
      near.add(key);
      later.get(target)?.();
      later.delete(target);
    }
  }, { root, rootMargin: "800px 0px" });
  return (el: HTMLElement, now: boolean, fill: () => void) => {
    if (now || near.has(el.dataset.key!)) fill();
    else later.set(el, fill);
    watch.observe(el);
  };
}

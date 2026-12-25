// Grafico a linea per una percentuale nel tempo, con lettura al passaggio del mouse.
import { h } from "./ui";
import { locale, tr } from "./i18n";

const NS = "http://www.w3.org/2000/svg";
const W = 300;
const H = 72;
const HOUR = 3600_000;
/** All'inizio si vedono cinque minuti, poi il grafico si allarga fino a un'ora. */
const MIN = 300_000;
/** Oltre questa pausa tra due misure la linea si interrompe: non si sa cosa sia successo. */
const GAP = 90_000;

function svg(tag: string, attrs: Record<string, string | number>) {
  const e = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, String(v));
  return e;
}

export class PercentChart {
  private points: { t: number; v: number }[] = [];
  private value = h("strong", { className: "value" }, "…");
  private note = h("small", {});
  private tip = h("span", { className: "tip", hidden: true });
  private since = h("small", { className: "since" });
  private root = svg("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none", role: "img" }) as SVGSVGElement;
  private area = svg("path", { class: "area" });
  private line = svg("path", { class: "line" });
  private cross = svg("line", { class: "cross", y1: 0, y2: H, visibility: "hidden" });
  el: HTMLElement;

  constructor(private title: string) {
    for (const y of [0, H / 2, H]) this.root.append(svg("line", { class: "grid-line", x1: 0, x2: W, y1: y, y2: y }));
    this.root.append(this.area, this.line, this.cross);
    this.root.setAttribute("aria-label", title);
    const plot = h("div", { className: "plot" }, h("small", { className: "top" }, "100%"), h("small", { className: "bottom" }, "0"), this.since, this.tip);
    plot.append(this.root);
    plot.onpointermove = (e) => this.hover(e.offsetX / plot.clientWidth, plot.clientWidth);
    plot.onpointerleave = () => {
      this.tip.hidden = true;
      this.cross.setAttribute("visibility", "hidden");
    };
    this.el = h("div", { className: "tile chart" }, h("span", { className: "what" }, title), this.value, this.note, plot);
  }

  private get span() {
    const p = this.points;
    return Math.min(HOUR, Math.max(MIN, p.length ? p[p.length - 1].t - p[0].t : 0));
  }
  private x = (t: number) => W * (1 - (this.points[this.points.length - 1].t - t) / this.span);
  private y = (v: number) => H - (Math.min(100, Math.max(0, v)) / 100) * H;

  add(v: number, note: string) {
    const now = Date.now();
    this.points.push({ t: now, v });
    while (this.points[0].t < now - HOUR) this.points.shift();
    this.value.textContent = `${Math.round(v)}%`;
    this.note.textContent = note;
    this.since.textContent = tr`Ultimi ${Math.round(this.span / 60_000)} minuti`;
    let line = "";
    let area = "";
    this.points.forEach((p, i) => {
      const at = `${this.x(p.t).toFixed(1)} ${this.y(p.v).toFixed(1)}`;
      const before = this.points[i - 1];
      const start = !before || p.t - before.t > GAP;
      if (start && before) area += `L${this.x(before.t).toFixed(1)} ${H}Z`;
      line += `${start ? "M" : "L"}${at}`;
      area += start ? `M${this.x(p.t).toFixed(1)} ${H}L${at}` : `L${at}`;
    });
    this.line.setAttribute("d", line);
    this.area.setAttribute("d", `${area}L${W} ${H}Z`);
    const peak = Math.max(...this.points.map((p) => p.v));
    this.root.setAttribute("aria-label", tr`${this.title}: ora ${Math.round(v)}%, massimo ${Math.round(peak)}%`);
  }

  /** Dice perché non c'è nulla da disegnare. */
  missing(why: string) {
    if (this.points.length) return;
    this.value.textContent = tr("Non disponibile");
    this.note.textContent = why;
  }

  private hover(at: number, width: number) {
    const n = this.points.length;
    if (!n) return;
    const t = this.points[n - 1].t - (1 - at) * this.span;
    const p = this.points.reduce((a, b) => (Math.abs(b.t - t) < Math.abs(a.t - t) ? b : a));
    const x = this.x(p.t);
    this.cross.setAttribute("x1", String(x));
    this.cross.setAttribute("x2", String(x));
    this.cross.setAttribute("visibility", "visible");
    this.tip.textContent = tr`${Math.round(p.v)}% alle ${new Date(p.t).toLocaleTimeString(locale)}`;
    this.tip.hidden = false;
    const px = (x / W) * width;
    this.tip.style.left = `${Math.min(width - this.tip.offsetWidth, Math.max(0, px - this.tip.offsetWidth / 2))}px`;
  }
}

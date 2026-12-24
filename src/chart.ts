// Grafico a linea per una percentuale nel tempo, con lettura al passaggio del mouse.
import { h } from "./ui";
import { locale, tr } from "./i18n";

const NS = "http://www.w3.org/2000/svg";
const W = 300;
const H = 72;
const MAX = 100;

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
  private root = svg("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none", role: "img" }) as SVGSVGElement;
  private area = svg("path", { class: "area" });
  private line = svg("path", { class: "line" });
  private cross = svg("line", { class: "cross", y1: 0, y2: H, visibility: "hidden" });
  el: HTMLElement;

  constructor(private title: string) {
    for (const y of [0, H / 2, H]) this.root.append(svg("line", { class: "grid-line", x1: 0, x2: W, y1: y, y2: y }));
    this.root.append(this.area, this.line, this.cross);
    const plot = h("div", { className: "plot" }, h("small", { className: "top" }, "100%"), h("small", { className: "bottom" }, "0"), this.tip);
    plot.append(this.root);
    plot.onpointermove = (e) => this.hover(e.offsetX / plot.clientWidth, plot.clientWidth);
    plot.onpointerleave = () => {
      this.tip.hidden = true;
      this.cross.setAttribute("visibility", "hidden");
    };
    this.el = h("div", { className: "tile chart" }, h("span", { className: "what" }, title), this.value, this.note, plot);
  }

  private x = (i: number) => ((MAX - this.points.length + i) / (MAX - 1)) * W;
  private y = (v: number) => H - (Math.min(100, Math.max(0, v)) / 100) * H;

  add(v: number, note: string) {
    this.points.push({ t: Date.now(), v });
    if (this.points.length > MAX) this.points.shift();
    this.value.textContent = `${Math.round(v)}%`;
    this.note.textContent = note;
    const d = this.points.map((p, i) => `${i ? "L" : "M"}${this.x(i).toFixed(1)} ${this.y(p.v).toFixed(1)}`).join("");
    this.line.setAttribute("d", d);
    this.area.setAttribute("d", `${d}L${W} ${H}L${this.x(0).toFixed(1)} ${H}Z`);
    const peak = Math.max(...this.points.map((p) => p.v));
    this.root.setAttribute("aria-label", tr`${this.title}: ora ${Math.round(v)}%, massimo ${Math.round(peak)}%`);
  }

  private hover(at: number, width: number) {
    const n = this.points.length;
    if (!n) return;
    const i = Math.min(n - 1, Math.max(0, Math.round(at * (MAX - 1)) - (MAX - n)));
    const p = this.points[i];
    const x = this.x(i);
    this.cross.setAttribute("x1", String(x));
    this.cross.setAttribute("x2", String(x));
    this.cross.setAttribute("visibility", "visible");
    this.tip.textContent = tr`${Math.round(p.v)}% alle ${new Date(p.t).toLocaleTimeString(locale)}`;
    this.tip.hidden = false;
    const px = (x / W) * width;
    this.tip.style.left = `${Math.min(width - this.tip.offsetWidth, Math.max(0, px - this.tip.offsetWidth / 2))}px`;
  }
}

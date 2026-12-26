// Prove degli elenchi lunghi e dei conti sulle misure.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";
import { family, middle, report, worst } from "../prove/velocita/conto.mjs";

const TALL = 28;
/** Quel poco di pagina che serve a un elenco: figli in ordine, altezze e margini. */
const element = () => {
  const kids = [];
  const attrs = {};
  const el = {
    style: { marginTop: "", marginBottom: "" }, dataset: {}, attrs, scrollTop: 0, clientHeight: 280, children: kids, parentNode: null,
    get nextElementSibling() { return el.parentNode?.children[el.parentNode.children.indexOf(el) + 1] ?? null; },
    setAttribute: (k, v) => { attrs[k] = v; }, addEventListener: (_, f) => { el.scroll = f; },
    getBoundingClientRect: () => ({ height: TALL }),
    remove() { const l = el.parentNode.children; l.splice(l.indexOf(el), 1); el.parentNode = null; },
    replaceChildren() { for (const k of [...kids]) k.remove(); el.scrollTop = 0; },
    insertBefore(k, next) { if (k.parentNode) k.remove(); k.parentNode = el; kids.splice(next ? kids.indexOf(next) : kids.length, 0, k); },
  };
  return el;
};
globalThis.ResizeObserver ??= class { observe() {} };
const rows = {};
const js = ts.transpile(readFileSync(new URL("../src/rows.ts", import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
new Function("exports", "require", js)(rows, () => ({ h: element }));
const { Rows, indexOf, span } = rows;

test("si disegnano le righe in vista, un margine e quella della tastiera", () => {
  assert.deepEqual(span(0, 0, 28, 0), []);
  assert.deepEqual(span(0, 280, 28, 5), [0, 1, 2, 3, 4]);
  const mid = span(28000, 280, 28, 20000, 3);
  assert.deepEqual([mid[0], mid[1], mid.at(-1), mid.length], [3, 990, 1019, 31]);
  assert.equal(span(0, 280, 28, 20000, 19999).at(-1), 19999);
  // Già in vista: non si ripete. Fuori dall'elenco: non esiste.
  assert.equal(span(0, 280, 28, 20000, 5).filter((i) => i === 5).length, 1);
  assert.ok(!span(0, 280, 28, 20, 20).includes(20));
  // L'elenco si è accorciato più in su di dove si era.
  assert.deepEqual(span(28000, 280, 28, 3), [0, 1, 2]);
});

test("un elenco di 20.000 voci resta alto uguale e non perde la voce attiva", () => {
  const list = element();
  const r = new Rows(list);
  let made = 0;
  const picked = new Set();
  r.fill(20000, (i) => { made++; return Object.assign(element(), { name: `voce ${i}` }); }, (row, i) => row.setAttribute("aria-selected", String(picked.has(i))));
  const tall = () => list.children.reduce((n, k) => n + TALL + (parseFloat(k.style.marginTop) || 0) + (parseFloat(k.style.marginBottom) || 0), 0);
  const order = () => list.children.map(indexOf);
  const check = () => {
    assert.equal(tall(), 20000 * TALL);
    assert.deepEqual(order(), [...order()].sort((a, b) => a - b));
    assert.ok(list.children.length < 60, `${list.children.length} righe`);
  };
  check();
  picked.add(2);
  const active = r.paint(2);
  assert.equal(active.attrs["aria-selected"], "true");
  assert.deepEqual([active.attrs["aria-setsize"], active.attrs["aria-posinset"]], ["20000", "3"]);
  for (const top of [500, 280000, 20000 * TALL - 280, 90000, 0]) {
    list.scrollTop = top;
    list.scroll();
    check();
    // La stessa riga, non una copia: il lettore di schermo ci sta puntando.
    assert.equal(list.children.find((k) => indexOf(k) === 2), active);
    const first = Math.floor(top / TALL);
    for (let i = first; i < Math.min(20000, first + 10); i++) assert.ok(order().includes(i), `manca ${i}`);
  }
  // Portare in vista: solo se serve, e di quanto basta.
  r.show(5);
  assert.equal(list.scrollTop, 0);
  r.show(10);
  assert.equal(list.scrollTop, TALL);
  r.show(19999);
  assert.equal(list.scrollTop, 20000 * TALL - 280);
  assert.ok(made < 400, `${made} righe create`);
  // Aggiornando la cartella si resta dove si era.
  list.scrollTop = 28000;
  r.fill(20000);
  assert.equal(list.scrollTop, 28000);
  assert.ok(order().includes(1000));
  r.fill(0);
  assert.equal(list.children.length, 0);
  assert.equal(indexOf(null), -1);
});

test("conti sulle misure", () => {
  assert.equal(middle([9, 1, 5]), 5);
  assert.equal(worst(Array.from({ length: 100 }, (_, i) => i + 1)), 95);
  const all = [{ pid: 1, parent: 0 }, { pid: 5, parent: 4 }, { pid: 4, parent: 2 }, { pid: 2, parent: 1 }, { pid: 9, parent: 1 }, { pid: 7, parent: 9 }];
  assert.deepEqual(family(all, 2).map((p) => p.pid), [5, 4, 2]);
  assert.deepEqual(family(all, 2, [9]).map((p) => p.pid), [5, 4, 2, 9, 7]);
});

test("tabella delle misure", () => {
  const limits = JSON.parse(readFileSync(new URL("../prove/velocita/limiti.json", import.meta.url), "utf8"));
  for (const [k, l] of Object.entries(limits)) assert.ok(l.name && l.unit && l.max > 0, k);
  const { text, over } = report({ paginaAvvio: 5000, cartellaTasto: 0.2 }, limits, "prova");
  assert.equal(over.length, 1);
  assert.match(text, /\*\*5000 ms\*\* \| 1000 ms/);
  assert.match(text, /0\.20 ms \| 5 ms/);
  // Senza l'app compilata le sue righe non ci sono.
  assert.doesNotMatch(text, /App:/);
  assert.throws(() => report({ paginaAvvio: NaN }, limits, "prova"));
  // Il workflow ritrova la tabella da questi segni quando aggiorna le note.
  assert.ok(text.startsWith("<!-- velocita -->\n") && text.endsWith("<!-- /velocita -->\n"));
});

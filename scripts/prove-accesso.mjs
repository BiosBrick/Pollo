// Colori leggibili in ogni tema, colore principale e schema del terminale.
// I controlli sulla pagina vera sono in prove/accesso.mjs.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const css = readFileSync("src/style.css", "utf8");
const load = (path, need = {}) => {
  const out = {};
  const js = ts.transpile(readFileSync(path, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", "localStorage", "matchMedia", js)(out, () => need, {}, () => ({ matches: false, addEventListener() {} }));
  return out;
};
const rgb = (h) => (h.length === 4 ? [1, 2, 3].map((i) => h[i] + h[i]) : [1, 3, 5].map((i) => h.slice(i, i + 2))).map((x) => parseInt(x, 16));
const light = (c) => { const [r, g, b] = c.map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
const ratio = (a, b) => { const [x, y] = [light(a), light(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
const vars = (selector) => Object.fromEntries([...css.slice(css.indexOf(`${selector} {`)).split("}")[0].matchAll(/(--[\w-]+): (#[0-9a-f]{3,6});/g)].map((m) => [m[1], rgb(m[2])]));
const dark = vars(":root");
const THEMES = { scuro: dark, chiaro: { ...dark, ...vars(':root[data-theme="light"]') } };
const { ACCENTS, SCHEMES } = load("src/settings.ts");

for (const [name, v] of Object.entries(THEMES)) {
  test(`tema ${name}`, () => {
    for (const bg of ["--bg", "--panel", "--raised"]) {
      for (const fg of ["--text", "--dim", "--bad", "--good", "--cast", "--env-dev"]) {
        assert.ok(ratio(v[fg], v[bg]) >= 4.5, `${fg} su ${bg}: ${ratio(v[fg], v[bg]).toFixed(2)}`);
      }
      for (const { name: accent, colors } of Object.values(ACCENTS)) {
        // Come --focus nel foglio di stile: nel tema chiaro il colore è metà nero.
        const c = rgb(colors[name === "scuro" ? 0 : 1]);
        const focus = name === "scuro" ? c : c.map((x) => x / 2);
        assert.ok(ratio(focus, v[bg]) >= 3, `focus ${accent} su ${bg}`);
        assert.ok(ratio(v["--on-accent"], c) >= 4.5, `testo sul colore ${accent}`);
      }
    }
  });
}

test("schemi del terminale", () => {
  for (const { name, theme } of Object.values(SCHEMES)) {
    for (const [k, c] of Object.entries(theme)) {
      // Il nero e il bianco sono anche sfondi; il cursore e la selezione non sono testo.
      if (!/^#[0-9a-f]{6}$/i.test(c) || /background|cursor|selection|^black$|white$/i.test(k)) continue;
      assert.ok(ratio(rgb(c), rgb(theme.background)) >= 4.5, `${name}, ${k}: ${ratio(rgb(c), rgb(theme.background)).toFixed(2)}`);
    }
  }
});

test("dimensioni e movimento", () => {
  for (const [, n] of css.matchAll(/font-size: ([\d.]+)px/g)) assert.ok(+n >= 11, `testo di ${n}px`);
  assert.match(css, /prefers-reduced-motion: reduce/);
  assert.match(css, /--focus: color-mix\(in srgb, var\(--accent\) 50%, #000\)/);
});

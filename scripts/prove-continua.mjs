// Prove dei terminali che continuano sul server e della scelta di che cosa importare.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const load = (name, deps = {}) => {
  const out = {};
  const code = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", code)(out, (k) => deps[k] ?? {});
  return out;
};

test("i lavori sul server si ricordano finché ci sono", async () => {
  const s = { id: "ab12cd34-0000", name: "web" };
  let saved;
  let onServer = [];
  const calls = [];
  const invoke = async (cmd, a) => { calls.push([cmd, a.name]); return cmd === "keep_list" ? onServer : null; };
  const keep = load("keep", { "@tauri-apps/api/core": { invoke }, "./data": { load: async () => ({ "sab12cd34-vecchia": { session: s.id, at: 1 }, "saltra-1": { session: "altra", at: 1 } }), save: async (_, v) => { saved = v; } } });
  await keep.loadKept();
  const name = keep.newKeep(s);
  assert.match(name, /^sab12cd34-[\da-f]{8}$/);
  await keep.remember(name, s);
  assert.equal(keep.keptOf(s), 2);
  // Una connessione rapida non si può ritrovare: non si ricorda.
  await keep.remember("sx-1", { id: "" });
  assert.ok(!keep.isKept("sx-1"));

  // Sul server la vecchia non c'è più, e ce n'è una aperta da un altro computer.
  const at = { since: 1, attached: false, command: "apt" };
  onServer = [{ name, ...at }, { name: "sab12cd34-altrove", ...at }, { name: "sffffffff-1", ...at }];
  assert.equal((await keep.listKept("c", s)).length, 3);
  assert.deepEqual(Object.keys(saved).sort(), [name, "sab12cd34-altrove", "saltra-1"].sort());
  await keep.endKept("c", name);
  assert.deepEqual([calls.at(-1), keep.isKept(name)], [["keep_end", name], false]);
  // Senza tmux non si sa nulla: ciò che era noto resta.
  onServer = null;
  assert.equal(await keep.listKept("c", s), null);
  assert.equal(keep.keptOf(s), 1);
});

test("che cosa si importa", () => {
  const { startRows, picks, withJumps } = load("import", { "./i18n": { tr: (x) => x }, "./sessions": { cleanFolder: (t) => t.split("/").map((x) => x.trim()).filter(Boolean).join("/") } });
  const item = (id, state, extra = {}) => ({ session: { id, folder: "Web", jump: "", ...extra }, state, existing: state === "new" ? null : `c-${id}`, changes: [], needs: "", note: "" });
  const rows = startRows([item("a", "new", { jump: "b" }), item("b", "new", { jump: "c" }), item("c", "new"), item("d", "same"), item("e", "different")]);
  // Di partenza solo le nuove: ciò che c'è già non si tocca.
  assert.deepEqual(rows.map((r) => r.choice), ["add", "add", "add", "", ""]);
  rows[1].choice = rows[2].choice = "";
  // Togliere il server da cui si passa lascerebbe la prima irraggiungibile.
  assert.deepEqual(withJumps(rows).map((r) => r.choice), ["add", "add", "add", "", ""]);
  assert.equal(rows[1].choice, "");
  rows[0].choice = "";
  rows[4].choice = "update";
  rows[4].folder = " Casa / ";
  assert.deepEqual(picks(rows, "Vecchio"), [{ session: { id: "e", folder: "Vecchio/Casa", jump: "" }, into: "c-e" }]);
  rows[4].choice = "add";
  assert.equal(picks(rows, "")[0].into, null);
});

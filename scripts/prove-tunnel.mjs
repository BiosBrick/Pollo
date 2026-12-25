// Prove dei tunnel visti dalle schede: riuso di quelli senza terminale e porte del server ancora occupate.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const load = (name, deps, browser = {}) => {
  const out = {};
  const code = ts.transpile(readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", ...Object.keys(browser), code)(out, (k) => deps[k] ?? {}, ...Object.values(browser));
  return out;
};
const settle = () => new Promise((ok) => setImmediate(ok));

test("un tunnel senza terminale che si ferma si spegne anche nelle schede", async () => {
  let rows = [];
  let changed;
  const ended = [];
  const lost = [];
  const tab = (connId, id) => ({ connId, session: { id }, lostTunnel: (t, again) => lost.push([connId, t, again]) });
  load("tunnels", {
    "@tauri-apps/api/core": { invoke: async () => rows },
    "@tauri-apps/api/event": { listen: async (_, f) => { changed = f; } },
    "./terminal": { tabs: [tab("c1", "s"), tab("c2", "s"), tab("c3", "altra")] },
    "./ui": { fail: (e) => { throw e; } },
  }, { dispatchEvent: (e) => ended.push(e.detail) });
  const now = async (...list) => {
    rows = list.map(([connId, id, state = "on"]) => ({ sessionId: "s", connId, spec: { id }, state }));
    changed({ payload: null });
    await settle();
    return [lost.splice(0), ended.splice(0)];
  };
  // c2 ha un tunnel suo: quello non si tocca, nemmeno quando cade la sua linea.
  assert.deepEqual(await now(["", "a"], ["", "b", "wait"], ["c2", "a"]), [[], []]);
  assert.deepEqual(await now(["c2", "a"], ["", "b"]), [[["c1", "a", false]], []]);
  // Si è arreso: alla prossima connessione la scheda lo riapre.
  assert.deepEqual(await now(["c2", "a"], ["", "b", "off"]), [[["c1", "b", true], ["c2", "b", true]], ["keep:s"]]);
  assert.deepEqual(await now(["", "b", "off"]), [[], []]);
});

test("dopo una caduta si riprova la porta occupata sul server", async () => {
  let busy = 0;
  let conn = 0;
  const calls = [];
  const said = [];
  const timers = [];
  const any = () => new Proxy(class { }, { get: (t, k) => (k in t ? t[k] : () => {}) });
  const invoke = async (cmd, a) => {
    if (cmd === "conn_info") return [];
    if (cmd !== "tunnel_start") return null;
    calls.push(a.spec.id);
    if (a.spec.kind === "remote" && busy > 0) { busy--; throw "Il server ha rifiutato la porta 9: no"; }
    return a.spec.listenPort;
  };
  const on = { addEventListener() {} };
  const el = () => ({ append() {}, dataset: {}, style: {} });
  const { Tab } = load("terminal", {
    "@tauri-apps/api/core": { invoke, Channel: class {} }, "./api": { isSsh: () => true, uid: () => `c${++conn}`, label: () => "" },
    "./ui": { h: el, fail: (e) => said.push(e), icon: el, iconButton: el }, "./access": { still: on, sharp: on }, "./i18n": { tr: String, engine: String }, "./settings": { settings: {}, systemLight: on },
    "@xterm/xterm": { Terminal: any() },
  }, { navigator: { userAgent: "" }, window: { setTimeout: (f, ms) => timers.push([f, ms]) }, document: { body: el(), addEventListener() {}, documentElement: el() }, addEventListener() {}, localStorage: {}, matchMedia: () => ({ addEventListener() {} }), ResizeObserver: any() });
  const t = { id: "r", kind: "remote", listenPort: 9 };
  const l = { id: "l", kind: "local", listenPort: 8 };
  const tab = new Tab({ id: "s", tunnels: [t, l] });
  const tick = async () => { const [f, ms] = timers.shift(); assert.equal(ms, 10000); f(); await settle(); };
  await tab.connect();
  assert.deepEqual([calls.splice(0), timers.length], [["r", "l"], 0]);

  busy = 2;
  await tab.connect(true);
  assert.deepEqual([calls.splice(0), said.length, [...tab.runningTunnels.keys()]], [["r", "l"], 1, ["l"]]);
  await tick();
  await tick();
  // L'avviso è uno solo, e una volta aperto non si riprova più.
  assert.deepEqual([calls.splice(0), said.length, timers.length, tab.runningTunnels.get("r")], [["r", "r"], 1, 0, 9]);

  // Un tunnel tolto, o una connessione nuova, fermano i tentativi.
  busy = 1;
  await tab.connect(true);
  tab.session.tunnels = [l];
  await tick();
  tab.session.tunnels = [t, l];
  busy = 1;
  await tab.connect(true);
  await tab.connect(true);
  calls.length = 0;
  await tick();
  assert.deepEqual([calls, timers.length], [[], 0]);
});

// Identità e valori delle cartelle: che cosa vale davvero per una connessione.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import ts from "typescript";

const load = (name, deps) => {
  const out = {};
  const code = ts.transpile(readFileSync(`src/${name}.ts`, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", "navigator", code)(out, (k) => deps[k] ?? {}, { userAgent: "Mac" });
  return out;
};
const i18n = { locale: "it", tr: (t, ...v) => (typeof t === "string" ? t : t.reduce((a, p, i) => a + v[i - 1] + p)), engine: String };
const settings = { folders: {} };
const api = load("api", { "./i18n": i18n, "./diary": { trace() {} } });
const d = load("defaults", { "./api": api, "./settings": { settings } });
const s = (id, folder = "", more = {}) => ({ ...api.emptySession(), id, folder, host: `${id}.lan`, user: "suo", ...more });
const deploy = { id: "i1", name: "Deploy", user: "deploy", auth: "key", keyPath: "~/.ssh/deploy", certificate: "", agent: "", agentKey: "" };

test("cambiare un'identità cambia tutte le connessioni che la usano", () => {
  settings.folders = { A: { identity: "i1" }, "A/B": { identity: "none" } };
  const all = [s("1", "", { identity: "i1" }), s("2", "A", { identity: "folder" }), s("3", "A/x", { identity: "folder" })];
  for (const user of ["deploy", "nuovo"]) {
    d.catalog.identities = [{ ...deploy, user }];
    for (const x of all) assert.equal(api.address(x), `${user}@${x.host}`);
  }
  // Senza identità, o con una che non c'è più, resta ciò che è scritto nella connessione.
  for (const x of [s("4", "A"), s("5", "A/B", { identity: "folder" }), s("6", "", { identity: "persa" }), s("7", "", { identity: "folder" })]) assert.equal(api.address(x), `suo@${x.host}`);
  assert.equal(d.identityOf(s("8", "A", { identity: "i1", protocol: "vnc" })), null);
});

test("vale il valore della cartella più vicina", () => {
  settings.folders = { A: { env: "prod", color: "pink" }, "A/B": { env: "none", color: "rosso" }, toString: { env: "dev" } };
  const env = (folder, more) => d.envOf(s("x", folder, more));
  assert.deepEqual([env("A"), env("A/x/y"), env("A/B/z"), env(""), env("AB"), env("constructor"), env("toString")], ["prod", "prod", "", "", "", "", "dev"]);
  assert.deepEqual([env("A", { env: "test" }), env("A", { env: "none" })], ["test", ""]);
  assert.deepEqual([d.folderColor("A/B"), d.folderColor("B")], ["pink", ""]);
});

test("il jump host della cartella, senza girare in tondo", () => {
  settings.folders = { A: { jump: "bastione" }, "A/diretti": { jump: "none" } };
  const all = d.catalog.sessions = [
    s("web", "A"), s("bastione", "A", { jump: "fuori" }), s("fuori", "A"), s("dmz", "A/diretti"), s("no", "A", { jump: "none" }), s("suo", "A", { jump: "dmz" }),
    s("proxy", "A", { proxy: { ...api.emptySession().proxy, kind: "none" } }), s("vnc", "A", { protocol: "vnc" }), s("cavo", "A", { protocol: "serial" }),
  ];
  const road = Object.fromEntries(all.map((x) => [x.id, d.hopsOf(x).map((h) => h.id).join(" ")]));
  // Le stesse strade della prova del motore, in identity.rs.
  assert.deepEqual(road, { web: "bastione fuori", bastione: "fuori", fuori: "", dmz: "", no: "", suo: "dmz", proxy: "", vnc: "bastione fuori", cavo: "" });
});

test("propone un'identità solo a chi ha davvero la stessa chiave", () => {
  settings.folders = {};
  d.catalog.identities = [deploy];
  const key = { auth: "key", keyPath: "~/.ssh/a" };
  const list = [s("1", "", key), s("2", "", key), s("3", "", key), s("4", "", { ...key, user: "altro" }), s("5", "", { ...key, linked: true }), s("6", "", { ...key, identity: "i1" }),
    ...["7", "8"].map((id) => s(id, "", { auth: "agent", agentKey: "SHA256:x" })), ...["9", "10", "11"].map((id) => s(id, "", { auth: "agent" })), ...["12", "13", "14"].map((id) => s(id))];
  assert.deepEqual(d.twins(list).map((g) => g.map((x) => x.id)), [["1", "2", "3"]]);
  assert.deepEqual(d.twins(list.slice(1)), []);
});

test("chi perde l'identità della cartella continua a usarla", () => {
  d.catalog.identities = [deploy, { ...deploy, id: "i2" }];
  settings.folders = { A: { identity: "i1" }, B: { identity: "i2" } };
  const all = [s("1", "A", { identity: "folder" }), s("2", "A"), s("3", "B", { identity: "folder" })];
  const before = all.map((x) => [x, d.identityOf(x)]);
  // Spostata: altrove vale quella di là, altrimenti resta la sua.
  assert.deepEqual(d.pinned(before, (x) => ({ ...x, folder: "" })).map((x) => [x.id, x.identity]), [["1", "i1"], ["3", "i2"]]);
  assert.deepEqual(d.pinned(before, (x) => ({ ...x, folder: "B" })), []);
  // Tolta dalla cartella.
  settings.folders = { B: { identity: "i1" } };
  assert.deepEqual(d.pinned(before).map((x) => [x.id, x.identity]), [["1", "i1"]]);
});

test("il certificato dice chi lo ha firmato e fino a quando vale", () => {
  const { access, signed } = load("details", { "./ui": {}, "./i18n": i18n });
  const c = { id: "web", authority: "SHA256:abc", names: ["a.it", "b.it"], until: Date.UTC(2030, 5, 15, 12) / 1000 };
  assert.match(signed(c), /^Nome: web\nFirmato da: SHA256:abc\nVale per: a\.it, b\.it\nScade: 15 giu 2030/);
  assert.equal(signed({ ...c, id: "", names: [], until: null }), "Firmato da: SHA256:abc\nNon scade");
  assert.equal(access({ kind: "key", name: "k", fingerprint: "", certificate: c }), "Certificato della chiave k");
  assert.equal(access({ kind: "key", name: "k", fingerprint: "", certificate: null }), "Chiave k");
});

test("i motivi del certificato si leggono anche in inglese", () => {
  const en = load("en", {});
  const { engineText, reader } = load("translate", {});
  const text = (t) => engineText(t, reader(Object.keys(en.ENGINE)), [en]);
  assert.equal(text("h:22: Il certificato è scaduto il 2020-02-02 00:00:00 UTC. Il server h:22 non si può riconoscere: connessione rifiutata. Chiedi a chi lo gestisce un certificato nuovo."),
    "h:22: The certificate expired on 2020-02-02 00:00:00 UTC. The server h:22 cannot be recognised: connection refused. Ask whoever runs it for a new certificate.");
});

/** La finestra vera di un'identità, con una pagina finta e un motore che salva il catalogo e poi il portachiavi. */
async function identityWindow(keychain, i, adopt = [], disk = () => {}) {
  const saved = new Map(i?.id ? [[i.id, { ...i }]] : []);
  const errors = [];
  let dialog;
  const managed = [], shown = {};
  const flat = (l) => l.flat(9).filter((x) => x && typeof x === "object");
  const h = (tag, props = {}, ...kids) => {
    const el = { tag, value: "", ...props, kids: flat(kids), contains: () => true, close() { this.open = false; this.onclose?.({ target: this }); }, showModal() { this.open = true; }, remove() {}, focus() {}, querySelector: (t) => el.kids.find((k) => k.tag === t) };
    if (tag === "dialog") dialog = el;
    return el;
  };
  const cat = { sessions: [], identities: [...saved.values()] };
  const tabs = adopt.map((x) => ({ session: { ...x } }));
  const segs = (_, __, value) => ({ el: h("div"), value });
  const bases = [];
  const engine = async (cmd, { identity, secret, base }) => {
    assert.equal(cmd, "identity_save");
    bases.push(base);
    disk();
    const all = { ...identity, id: identity.id || `nuovo${saved.size}` };
    saved.set(all.id, all);
    if (secret) keychain();
    return all;
  };
  globalThis.document = { body: { append() {} }, activeElement: null };
  try {
    const { editIdentity } = load("identity", {
      "@tauri-apps/api/core": { invoke: engine }, "./api": api, "./defaults": { ...d, catalog: cat, findIdentity: (id) => cat.identities.find((x) => x.id === id) ?? null }, "./i18n": i18n,
      "./editor": { agentPicker: () => ({ el: h("div"), value: ["", ""], need() {} }), segs, show(el, on) { if (el.type === "password") el.disabled = !on; }, toggle: () => ({ el: h("div"), input: { checked: false } }) },
      "./secrets": { managerPicker: () => ({ el: h("div"), given: () => !!shown.given, async save(id) { if (shown.broken) throw shown.broken; managed.push(id); } }), savedNote: () => "" },
      "./sessions": { reload: async () => { cat.identities = [...saved.values()]; } }, "./settings": { settings }, "./terminal": { tabs },
      "./ui": { h, fail: (e) => void errors.push(e), icon: () => null, iconButton: () => null }, "./wizard": { field: (_, el) => el },
    });
    const done = editIdentity(i, adopt);
    const form = dialog.kids[0];
    form.kids.find((k) => k.type === "password").value = "segreta";
    const send = () => (dialog.open ? form.onsubmit({ preventDefault() {} }) : null);
    return { saved, errors, managed, bases, tabs, send, done, shown, form, isOpen: () => dialog.open };
  } catch (e) {
    delete globalThis.document;
    throw e;
  }
}

test("un portachiavi che non risponde non raddoppia l'identità", async () => {
  const no = () => { throw "Portachiavi: no"; };
  const w = await identityWindow(no, { name: "Deploy", user: "deploy" }, [s("1")]);
  for (let i = 0; i < 3; i++) await w.send();
  assert.equal(w.saved.size, 1);
  // È salvata: la finestra si chiude, l'avviso dice che cosa manca e le schede aperte la usano.
  assert.deepEqual([w.isOpen(), w.errors], [false, ["Portachiavi: no"]]);
  const saved = await w.done;
  assert.deepEqual([saved.name, w.tabs[0].session.identity], ["Deploy", saved.id]);
});

test("un'identità che non si salva resta nella finestra", async () => {
  let full = true;
  const w = await identityWindow(() => {}, { ...deploy, auth: "password", keyPath: "", user: "nuovo" }, [], () => { if (full) throw "Disco pieno"; });
  w.saved.set("i1", { ...deploy, auth: "password", keyPath: "" });
  await w.send();
  assert.deepEqual([w.isOpen(), w.errors], [true, ["Disco pieno"]]);
  full = false;
  await w.send();
  assert.deepEqual([w.isOpen(), (await w.done).user, w.saved.size], [false, "nuovo", 1]);
  // La voce del gestore si salva solo con l'identità.
  assert.deepEqual(w.managed, ["identity:i1"]);
});

test("la password rifiutata di un'identità già salvata resta nella finestra", async () => {
  let locked = true;
  const vault = () => { if (locked) throw "La cassaforte è bloccata"; };
  const w = await identityWindow(() => {}, { ...deploy, auth: "password", keyPath: "" }, [], vault);
  await w.send();
  assert.deepEqual([w.isOpen(), w.errors, w.managed], [true, ["La cassaforte è bloccata"], []]);
  locked = false;
  await w.send();
  assert.deepEqual([w.isOpen(), (await w.done).id], [false, "i1"]);
  // Lo stesso per una appena salvata senza la voce del gestore.
  const n = await identityWindow(() => {}, { name: "Nuova", user: "io" }, [], vault);
  n.shown.broken = "La cassaforte è bloccata";
  await n.send();
  [n.shown.broken, locked] = ["", true];
  await n.send();
  assert.deepEqual([n.isOpen(), n.saved.size], [true, 1]);
});

test("se la voce del gestore non si salva la finestra dell'identità resta aperta", async () => {
  const w = await identityWindow(() => {}, { name: "Deploy", user: "deploy" }, [s("1")]);
  w.shown.broken = "La cassaforte è bloccata";
  await w.send();
  assert.deepEqual([w.isOpen(), w.errors, w.saved.size], [true, ["La cassaforte è bloccata"], 1]);
  w.shown.broken = "";
  await w.send();
  const saved = await w.done;
  assert.deepEqual([w.isOpen(), w.saved.size, w.managed, w.bases.map((b) => b?.id)], [false, 1, [`identity:${saved.id}`], [undefined, saved.id]]);
});

test("la password che dà il gestore non si scrive, neanche dopo altre modifiche", async () => {
  const w = await identityWindow(() => {}, { ...deploy, auth: "password" });
  const secret = w.form.kids.find((k) => k.type === "password");
  w.form.oninput();
  assert.equal(secret.disabled, false);
  w.shown.given = true;
  w.form.oninput();
  assert.equal(secret.disabled, true);
});

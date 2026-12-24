// Chiavi SSH, licenze, esportazione e importazione delle sessioni.
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { isSsh } from "./api";
import { reload } from "./sessions";
import { openView, tabs, type View } from "./terminal";
import { dialog, fail, h, icon, toast } from "./ui";
import { tr } from "./i18n";

interface Key {
  name: string;
  path: string;
  kind: string;
  fingerprint: string;
  public: string;
}

function keysView(): View {
  const list = h("div", { className: "keys" });
  const button = (text: string, run: () => Promise<unknown>) =>
    h("button", { type: "button", onclick: () => void run().catch(fail) }, text);

  async function refresh() {
    const keys = await invoke<Key[]>("keys_list");
    list.replaceChildren(
      ...keys.map((k) =>
        h("div", { className: "card", "data-tone": k.kind.toLowerCase().includes("ed25519") ? "green" : "blue" },
          h("span", { className: "badge" }, icon("key")),
          h("div", { className: "grow" }, h("strong", {}, k.name), h("small", {}, `${k.kind}\n${k.fingerprint}`)),
          button(tr("Copia pubblica"), async () => { await writeText(k.public); toast(tr("Chiave pubblica copiata")); }),
          button(tr("Installa su un server…"), () => install(k))),
      ),
    );
    if (!keys.length) list.append(h("div", { className: "nothing", "data-tone": "green" }, h("span", { className: "badge" }, icon("key")), h("strong", {}, tr("Nessuna chiave in ~/.ssh.")), h("p", {}, tr("Con una chiave entri nei server senza scrivere la password ogni volta."))));
  }

  async function install(k: Key) {
    const ready = tabs.filter((t) => isSsh(t.session) && t.connected && t.live);
    if (!ready.length) return fail(tr("Prima apri una sessione sul server in cui installare la chiave"));
    const r = await dialog({
      title: tr("Installa chiave"),
      message: tr`${k.name} potrà accedere al server senza password, con l'utente della sessione.`,
      ok: tr("Installa"),
      fields: [{ name: "conn", label: "Server", type: "select", value: ready[0].connId, options: ready.map((t) => [t.connId, t.title]) }],
    });
    if (!r) return;
    await invoke("key_install", { connId: r.conn, public: k.public });
    toast(tr("Chiave installata"));
  }

  async function create() {
    const r = await dialog({
      title: tr("Nuova chiave Ed25519"),
      ok: tr("Crea"),
      fields: [
        { name: "name", label: tr("Nome del file"), value: "id_ed25519", required: true, hint: tr("Salvata in ~/.ssh. Le chiavi esistenti non vengono mai sovrascritte.") },
        { name: "a", label: "Passphrase", type: "password", hint: tr("Consigliata: protegge la chiave se il file viene copiato.") },
        { name: "b", label: tr("Ripeti passphrase"), type: "password" },
      ],
    });
    if (!r) return;
    if (r.a !== r.b) return fail(tr("Le passphrase non coincidono"));
    await invoke("key_generate", { name: r.name.trim(), passphrase: r.a });
    toast(tr("Chiave creata"));
    await refresh();
  }

  const add = h("button", { type: "button", className: "primary", onclick: () => void create().catch(fail) }, tr("Nuova chiave…"));
  return {
    el: h("div", { className: "view page" }, h("header", {}, h("div", { className: "grow" }, h("h2", {}, tr("Chiavi SSH")), h("small", {}, tr("Entra nei server senza password: installa la chiave una volta sola."))), add), list),
    live: false,
    focus: () => void refresh().catch(fail),
  };
}

function licensesView(): View {
  const text = h("pre", {}, tr("Caricamento…"));
  return {
    el: h("div", { className: "view page" }, h("h2", {}, tr("Licenze di terze parti")), text),
    live: false,
    start: () => void invoke<string>("licenses").then((t) => { text.textContent = t; }, fail),
  };
}

export const openKeys = () => openView(tr("Chiavi SSH"), keysView);
export const openLicenses = () => openView(tr("Licenze"), licensesView);

const JSON_FILE = [{ name: "JSON", extensions: ["json"] }];

export async function exportSessions() {
  const path = await save({ title: tr("Esporta sessioni"), defaultPath: tr("sessioni.json"), filters: JSON_FILE });
  if (!path) return;
  const n = await invoke<number>("sessions_export", { path });
  toast(tr`Sessioni esportate: ${n}. Le password non sono incluse.`);
}

export async function importSessions() {
  const path = await open({ title: tr("Importa sessioni"), filters: JSON_FILE });
  if (!path) return;
  const n = await invoke<number>("sessions_import", { path });
  await reload();
  toast(tr`Sessioni importate: ${n}`);
}

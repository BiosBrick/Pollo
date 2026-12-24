// Chiavi SSH, licenze, esportazione e importazione delle sessioni.
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { isSsh } from "./api";
import { reload } from "./sessions";
import { openView, tabs, type View } from "./terminal";
import { dialog, fail, h, toast } from "./ui";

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
        h("div", { className: "card" },
          h("div", { className: "grow" }, h("strong", {}, k.name), h("small", {}, `${k.kind}\n${k.fingerprint}`)),
          button("Copia pubblica", async () => { await writeText(k.public); toast("Chiave pubblica copiata"); }),
          button("Installa su un server…", () => install(k))),
      ),
    );
    if (!keys.length) list.append(h("p", { className: "empty" }, "Nessuna chiave in ~/.ssh."));
  }

  async function install(k: Key) {
    const ready = tabs.filter((t) => isSsh(t.session) && t.connected && t.live);
    if (!ready.length) return fail("Prima apri una sessione sul server in cui installare la chiave");
    const r = await dialog({
      title: "Installa chiave",
      message: `${k.name} potrà accedere al server senza password, con l'utente della sessione.`,
      ok: "Installa",
      fields: [{ name: "conn", label: "Server", type: "select", value: ready[0].connId, options: ready.map((t) => [t.connId, t.title]) }],
    });
    if (!r) return;
    await invoke("key_install", { connId: r.conn, public: k.public });
    toast("Chiave installata");
  }

  async function create() {
    const r = await dialog({
      title: "Nuova chiave Ed25519",
      ok: "Crea",
      fields: [
        { name: "name", label: "Nome del file", value: "id_ed25519", required: true, hint: "Salvata in ~/.ssh. Le chiavi esistenti non vengono mai sovrascritte." },
        { name: "a", label: "Passphrase", type: "password", hint: "Consigliata: protegge la chiave se il file viene copiato." },
        { name: "b", label: "Ripeti passphrase", type: "password" },
      ],
    });
    if (!r) return;
    if (r.a !== r.b) return fail("Le passphrase non coincidono");
    await invoke("key_generate", { name: r.name.trim(), passphrase: r.a });
    toast("Chiave creata");
    await refresh();
  }

  const add = h("button", { type: "button", className: "primary", onclick: () => void create().catch(fail) }, "Nuova chiave…");
  return {
    el: h("div", { className: "view page" }, h("header", {}, h("h2", { className: "grow" }, "Chiavi SSH"), add), list),
    live: false,
    focus: () => void refresh().catch(fail),
  };
}

function licensesView(): View {
  const text = h("pre", {}, "Caricamento…");
  return {
    el: h("div", { className: "view page" }, h("h2", {}, "Licenze di terze parti"), text),
    live: false,
    start: () => void invoke<string>("licenses").then((t) => { text.textContent = t; }, fail),
  };
}

export const openKeys = () => openView("Chiavi SSH", keysView);
export const openLicenses = () => openView("Licenze", licensesView);

const JSON_FILE = [{ name: "JSON", extensions: ["json"] }];

export async function exportSessions() {
  const path = await save({ title: "Esporta sessioni", defaultPath: "sessioni.json", filters: JSON_FILE });
  if (!path) return;
  const n = await invoke<number>("sessions_export", { path });
  toast(`Sessioni esportate: ${n}. Le password non sono incluse.`);
}

export async function importSessions() {
  const path = await open({ title: "Importa sessioni", filters: JSON_FILE });
  if (!path) return;
  const n = await invoke<number>("sessions_import", { path });
  await reload();
  toast(`Sessioni importate: ${n}`);
}

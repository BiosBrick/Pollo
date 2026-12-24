import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { emptySession, label, parseTarget, uid, type Session, type TunnelSpec } from "./api";
import { active, openTab, tabs } from "./terminal";
import { confirm, dialog, fail, h, icon, iconButton, menu, toast } from "./ui";

let sessions: Session[] = [];
const closedFolders = new Set<string>(JSON.parse(localStorage.closedFolders ?? "[]"));
const search = h("input", {
  type: "search", placeholder: "Cerca o utente@host", spellcheck: false, "aria-label": "Cerca sessioni o connetti",
});
const listEl = h("div", { className: "list" });
const view = h(
  "div",
  { className: "sessions" },
  h(
    "div",
    { className: "bar" },
    search,
    iconButton("plus", "Aggiungi", (e) =>
      menu(e, [
        ["Nuova sessione…", () => editSession()],
        ["Importa da ~/.ssh/config", importConfig],
      ]),
    ),
  ),
  listEl,
);

export const sessionsView = () => view;
export const focusSearch = () => search.select();

export async function reload() {
  sessions = await invoke<Session[]>("sessions_list");
  render();
}

function matches(): Session[] {
  const q = search.value.trim().toLowerCase();
  return sessions.filter((s) => `${s.name} ${s.folder} ${s.user}@${s.host}`.toLowerCase().includes(q));
}

function render() {
  const found = matches();
  const quick = parseTarget(search.value);
  const folders = new Map<string, Session[]>();
  for (const s of [...found].sort((a, b) => label(a).localeCompare(label(b)))) {
    folders.set(s.folder, [...(folders.get(s.folder) ?? []), s]);
  }
  const out: Node[] = [];
  if (quick) {
    out.push(
      h("button", { className: "quick", type: "button", onclick: () => connectQuick(quick) },
        `Connetti a ${quick.user}@${quick.host}${quick.port === 22 ? "" : `:${quick.port}`}`),
    );
  }
  for (const [name, items] of [...folders].sort(([a], [b]) => a.localeCompare(b))) {
    const rows = items.map(row);
    if (!name) {
      out.push(...rows);
      continue;
    }
    const det = h("details", { open: !!search.value || !closedFolders.has(name) }, h("summary", {}, name), ...rows);
    det.ontoggle = () => {
      if (search.value) return;
      det.open ? closedFolders.delete(name) : closedFolders.add(name);
      localStorage.closedFolders = JSON.stringify([...closedFolders]);
    };
    out.push(det);
  }
  if (!sessions.length && !quick) {
    out.push(h("p", { className: "empty" }, "Nessuna sessione salvata. Scrivi utente@host qui sopra per connetterti subito."));
  } else if (!out.length) {
    out.push(h("p", { className: "empty" }, "Nessun risultato."));
  }
  listEl.replaceChildren(...out);
}

function row(s: Session) {
  const el = h(
    "div",
    { className: "row", tabIndex: 0, role: "button", title: `${s.user}@${s.host}:${s.port}` },
    icon("term"),
    h("span", { className: "name" }, label(s)),
    iconButton("edit", `Modifica ${label(s)}`, (e) => { e.stopPropagation(); void editSession(s); }),
  );
  el.ondblclick = () => openTab(s);
  el.onkeydown = (e) => { if (e.key === "Enter" && e.target === el) openTab(s); };
  el.oncontextmenu = (e) =>
    menu(e, [
      ["Connetti", () => openTab(s)],
      ["Modifica…", () => editSession(s)],
      ["Duplica…", () => editSession({ ...structuredClone(s), id: "", name: `${label(s)} (copia)` })],
      null,
      ["Elimina…", () => remove(s)],
    ]);
  return el;
}

function connectQuick(s: Session) {
  search.value = "";
  render();
  openTab(s);
}

search.oninput = render;
search.onkeydown = (e) => {
  if (e.key !== "Enter") return;
  const quick = parseTarget(search.value);
  const found = matches();
  if (quick) connectQuick(quick);
  else if (search.value && found.length === 1) openTab(found[0]);
};

export async function importConfig() {
  try {
    const n = await invoke<number>("import_ssh_config");
    await reload();
    toast(n ? `Sessioni importate: ${n}` : "Nessun nuovo host da importare");
  } catch (e) {
    fail(e);
  }
}

async function remove(s: Session) {
  if (!(await confirm(`Eliminare ${label(s)}?`, "Vengono rimosse la sessione e la password salvata.", "Elimina"))) return;
  try {
    await invoke("session_delete", { id: s.id });
  } catch (e) {
    fail(e);
  }
  await reload();
}

export async function editSession(s: Session = emptySession()) {
  const r = await dialog({
    title: s.id ? "Modifica sessione" : "Nuova sessione",
    ok: "Salva",
    fields: [
      { name: "host", label: "Host", value: s.host, required: true, placeholder: "server.esempio.it" },
      { name: "port", label: "Porta", value: String(s.port), type: "number", required: true },
      { name: "user", label: "Utente", value: s.user, required: true },
      { name: "name", label: "Nome", value: s.name, placeholder: "Facoltativo" },
      { name: "folder", label: "Cartella", value: s.folder, placeholder: "Facoltativa" },
      {
        name: "auth", label: "Accesso", type: "select", value: s.auth,
        options: [["auto", "Automatico (agent, chiavi, password)"], ["password", "Password"], ["key", "File di chiave"]],
      },
      {
        name: "keyPath", label: "Chiave privata", value: s.keyPath, required: true, when: (v) => v.auth === "key",
        pick: { label: "Sfoglia", run: () => open({ title: "Chiave privata" }) },
      },
      {
        name: "secret", label: "Password o passphrase", type: "password",
        placeholder: s.id ? "Lascia vuoto per non cambiarla" : "Facoltativa",
        hint: "Salvata nel portachiavi del sistema, mai su file.",
      },
      { name: "forget", label: "Dimentica quella salvata", type: "checkbox", when: () => !!s.id },
      {
        name: "jump", label: "Passa da (jump host)", type: "select", value: s.jump,
        options: [["", "Connessione diretta"], ...sessions.filter((x) => x.id !== s.id).map((x) => [x.id, label(x)] as [string, string])],
      },
    ],
  });
  if (!r) return;
  const port = +r.port;
  if (!Number.isInteger(port) || port < 1 || port > 65535) return fail("La porta deve essere tra 1 e 65535");
  const session: Session = {
    ...s,
    host: r.host.trim(), port, user: r.user.trim(), name: r.name.trim(), folder: r.folder.trim(),
    auth: r.auth as Session["auth"], keyPath: r.keyPath.trim(), jump: r.jump,
  };
  try {
    await invoke("session_save", { session, secret: r.secret ? r.secret : r.forget ? "" : null });
  } catch (e) {
    fail(e);
  }
  await reload();
}

// ---- tunnel ----

const KINDS: Record<TunnelSpec["kind"], string> = { local: "Locale", remote: "Remoto", dynamic: "SOCKS5" };

function describe(t: TunnelSpec, port?: number) {
  const listen = port ?? (t.listenPort || "auto");
  if (t.kind === "dynamic") return `Proxy su localhost:${listen}`;
  const side = t.kind === "remote" ? "server" : "localhost";
  return `${side}:${listen} → ${t.targetHost}:${t.targetPort}`;
}

export function tunnelsView(): HTMLElement {
  const tab = active;
  if (!tab?.session) return h("p", { className: "empty" }, "Apri una sessione SSH per gestire i suoi tunnel.");
  const s = tab.session;
  const persist = async () => {
    for (const x of tabs) if (s.id && x.session?.id === s.id && x !== tab) x.session.tunnels = structuredClone(s.tunnels);
    if (!s.id) return;
    // Solo i tunnel: il resto della sessione può essere cambiato nel frattempo.
    const saved = sessions.find((x) => x.id === s.id);
    if (saved) await invoke("session_save", { session: { ...saved, tunnels: s.tunnels }, secret: null });
    await reload();
  };
  const add = async () => {
    const r = await dialog({
      title: "Nuovo tunnel",
      ok: "Avvia",
      fields: [
        {
          name: "kind", label: "Tipo", type: "select", value: "local",
          options: [
            ["local", "Locale: raggiungi un servizio del server"],
            ["remote", "Remoto: esponi al server un servizio tuo"],
            ["dynamic", "SOCKS5: naviga attraverso il server"],
          ],
        },
        { name: "listen", label: "Porta in ascolto", type: "number", value: "0", required: true, hint: "0 = scelta automaticamente" },
        { name: "host", label: "Host di destinazione", value: "localhost", required: true, when: (v) => v.kind !== "dynamic" },
        { name: "port", label: "Porta di destinazione", type: "number", required: true, when: (v) => v.kind !== "dynamic" },
      ],
    });
    if (!r) return;
    const t: TunnelSpec = {
      id: uid(), kind: r.kind as TunnelSpec["kind"], listenPort: +r.listen,
      targetHost: r.host.trim(), targetPort: +r.port,
    };
    const valid = (n: number, min: number) => Number.isInteger(n) && n >= min && n <= 65535;
    if (!valid(t.listenPort, 0) || (t.kind !== "dynamic" && !valid(t.targetPort, 1))) return fail("Porta non valida");
    await tab.startTunnel(t);
    s.tunnels.push(t);
    await persist();
  };
  return h(
    "div",
    { className: "tunnels" },
    ...s.tunnels.map((t) => {
      const port = tab.runningTunnels.get(t.id);
      const toggle = h("input", { type: "checkbox", checked: port !== undefined, disabled: !tab.connected, "aria-label": "Attivo" });
      toggle.onchange = () => void (toggle.checked ? tab.startTunnel(t) : tab.stopTunnel(t.id)).catch((e) => {
        toggle.checked = !toggle.checked;
        fail(e);
      });
      const del = async () => {
        if (port !== undefined) await tab.stopTunnel(t.id);
        s.tunnels = s.tunnels.filter((x) => x.id !== t.id);
        await persist();
      };
      return h(
        "div",
        { className: "tunnel" },
        toggle,
        h("div", {}, h("strong", {}, KINDS[t.kind]), h("small", {}, describe(t, port))),
        iconButton("close", "Rimuovi tunnel", () => void del().catch(fail)),
      );
    }),
    !s.tunnels.length && h("p", { className: "empty" }, "Nessun tunnel."),
    h("button", { type: "button", disabled: !tab.connected, onclick: () => void add().catch(fail) }, "Nuovo tunnel…"),
    s.id && h("small", { className: "note" }, "I tunnel si riaprono da soli a ogni connessione."),
  );
}

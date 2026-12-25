// Desktop remoti: VNC e RDP dentro l'app; RDP, se si vuole, con il client del sistema.
import RFB from "@novnc/novnc";
import { Channel, invoke } from "@tauri-apps/api/core";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { address, uid, type Session } from "./api";
import { jumpOf } from "./defaults";
import { rdpTab } from "./rdp";
import { viewFor, type Tab, type View } from "./terminal";
import { dialog, fail, h, toast } from "./ui";
import { engine, tr } from "./i18n";

/** Il minimo che noVNC si aspetta da un WebSocket, sopra i canali dell'app. */
class Pipe {
  binaryType = "arraybuffer";
  protocol = "";
  readyState = "connecting";
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: ArrayBuffer }) => void) | null = null;
  onclose: ((e: object) => void) | null = null;
  onerror: ((e: unknown) => void) | null = null;
  private id = uid();
  private early: ArrayBuffer[] = [];
  private last: Promise<unknown> = Promise.resolve();

  async open(connId: string, session: Session) {
    const ch = new Channel<ArrayBuffer | { exit: string }>();
    ch.onmessage = (m) => {
      if (!(m instanceof ArrayBuffer)) return this.ended(engine(m.exit));
      if (this.readyState === "connecting") this.early.push(m);
      else if (this.readyState === "open") this.deliver(m);
    };
    await invoke("net_open", { connId, termId: this.id, session, cols: 0, rows: 0, onOutput: ch });
    if (this.readyState !== "connecting") return void invoke("term_close", { id: this.id });
    this.readyState = "open";
    this.onopen?.();
    this.early.splice(0).forEach((m) => this.deliver(m));
  }

  private deliver(m: ArrayBuffer) {
    this.onmessage?.({ data: m });
    void invoke("term_ack", { id: this.id, bytes: m.byteLength });
  }

  send(data: Uint8Array) {
    // noVNC riusa il buffer: serve una copia. Gli invii restano in ordine.
    const copy = data.slice();
    this.last = this.last
      .then(() => invoke("pipe_write", copy, { headers: { "term-id": this.id } }))
      .catch((e) => this.onerror?.(e));
  }

  ended(reason: string) {
    if (this.readyState === "closed") return;
    this.readyState = "closed";
    void invoke("term_close", { id: this.id });
    this.onclose?.({ code: 1000, reason, wasClean: true });
  }

  close() {
    this.ended(tr("Chiusa"));
  }
}

function vncView(tab: Tab): View {
  const s = tab.session!;
  const screen = h("div", { className: "screen" });
  const status = h("span", { className: "grow" }, tr("Connessione in corso…"));
  const button = (text: string, run: () => unknown) =>
    h("button", { type: "button", onclick: () => void Promise.resolve(run()).catch(fail) }, text);
  let rfb: RFB | null = null;
  let remoteClip = "";
  let disposed = false;
  let triedSaved = false;

  const only = h("input", { type: "checkbox" });
  only.onchange = () => { if (rfb) rfb.viewOnly = only.checked; };
  const again = button(tr("Riconnetti"), () => connect());
  const el = h(
    "div",
    { className: "view" },
    h(
      "header",
      {},
      status,
      h("label", { className: "inline" }, only, tr("Solo visione")),
      button(tr("Invia appunti"), async () => { rfb?.clipboardPasteFrom(await readText()); toast(tr("Appunti inviati al server")); }),
      button(tr("Copia dal server"), async () => {
        if (!remoteClip) return toast(tr("Il server non ha ancora inviato appunti"));
        await writeText(remoteClip);
        toast(tr("Copiato"));
      }),
      button(tr("Ctrl+Alt+Canc"), () => rfb?.sendCtrlAltDel()),
      again,
    ),
    screen,
  );

  const set = (live: boolean, text: string) => {
    view.live = live;
    status.textContent = text;
    again.hidden = live;
    tab.changed();
  };

  async function credentials(types: string[]) {
    const saved = !triedSaved && s.id ? await invoke<string | null>("vnc_secret", { session: s }).catch((e) => { fail(e); return null; }) : null;
    triedSaved = true;
    const known: Record<string, string> = { username: s.user, password: saved ?? "", target: s.host };
    if (types.every((t) => known[t])) return known;
    return dialog({
      title: address(s),
      ok: tr("Continua"),
      fields: types.map((t) => ({
        name: t,
        label: { username: tr("Utente"), password: "Password", target: tr("Destinazione") }[t] ?? t,
        type: t === "password" ? ("password" as const) : ("text" as const),
        value: known[t],
      })),
    });
  }

  async function connect() {
    rfb?.disconnect();
    screen.replaceChildren();
    set(false, tr("Connessione in corso…"));
    again.hidden = true;
    const pipe = new Pipe();
    let refused = "";
    try {
      await tab.connect(tab.connected && !!jumpOf(s));
      if (disposed) return;
      const r = (rfb = new RFB(screen, pipe, { shared: true }));
      r.scaleViewport = true;
      r.background = "transparent";
      r.viewOnly = only.checked;
      r.addEventListener("connect", () => { set(true, tr`Connesso a ${address(s)}`); r.focus(); });
      r.addEventListener("disconnect", () => { if (rfb === r && !disposed) set(false, refused || tr("Connessione chiusa")); });
      r.addEventListener("clipboard", (e) => { remoteClip = (e as CustomEvent<{ text: string }>).detail.text; });
      r.addEventListener("securityfailure", (e) => {
        refused = tr`Accesso rifiutato. ${(e as CustomEvent<{ reason?: string }>).detail.reason ?? ""}`;
      });
      r.addEventListener("serververification", () => {
        refused = tr("Il server chiede una verifica della chiave non supportata");
        r.disconnect();
      });
      r.addEventListener("credentialsrequired", async (e) => {
        const c = await credentials((e as CustomEvent<{ types: string[] }>).detail.types);
        if (c) r.sendCredentials(c);
        else { refused = tr("Accesso annullato"); r.disconnect(); }
      });
      await pipe.open(tab.connId, s);
    } catch (e) {
      pipe.close();
      if (!disposed) set(false, engine(e));
    }
  }

  const view: View = {
    el,
    live: false,
    start: () => void connect(),
    focus: () => rfb?.focus(),
    dispose: () => { disposed = true; rfb?.disconnect(); },
  };
  return view;
}

/** Porte dei tunnel già aperti verso un desktop, una per scheda. */
const ports = new WeakMap<Tab, number>();

/** Apre il desktop con il programma del sistema, attraverso il jump host se c'è. */
async function launch(tab: Tab) {
  const s = tab.session!;
  try {
    if (jumpOf(s)) {
      await tab.connect();
      if (!ports.has(tab)) ports.set(tab, await invoke<number>("tunnel_start", {
        connId: tab.connId,
        spec: { id: uid(), kind: "local", listenPort: 0, targetHost: s.host, targetPort: s.port },
      }));
    }
    await invoke("rdp_open", { session: s, port: ports.get(tab) ?? null });
  } catch (e) {
    // Con il jump host caduto il prossimo tentativo riparte da zero.
    ports.delete(tab);
    throw e;
  }
}

function rdpView(tab: Tab): View {
  const s = tab.session!;
  const status = h("p", {}, "");
  const open = h("button", { type: "button", className: "primary" }, tr("Apri Desktop remoto"));
  if (s.viewer !== "system") return rdpTab(tab, async () => { await launch(tab); });
  async function run() {
    open.disabled = true;
    status.textContent = tr("Apertura in corso…");
    try {
      await launch(tab);
      view.live = !!jumpOf(s);
      status.textContent = jumpOf(s)
        ? tr("Aperto nel client del sistema, attraverso il jump host. Tieni aperta questa scheda finché lo usi.")
        : tr("Aperto nel client del sistema. Puoi chiudere questa scheda.");
    } catch (e) {
      view.live = tab.connected = false;
      status.textContent = engine(e);
    }
    open.disabled = false;
    tab.changed();
  }
  open.onclick = () => void run();
  const view: View = {
    el: h("div", { className: "view center" }, h("h2", {}, address(s)), status, open),
    live: false,
    start: () => void run(),
    focus: () => open.focus(),
  };
  return view;
}

viewFor.vnc = vncView;
viewFor.rdp = rdpView;

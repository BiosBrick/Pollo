// Pagina con tutti i tunnel. Quelli avviati da qui non hanno bisogno di un
// terminale: li tiene aperti il motore, che si riconnette da solo.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { bytes, explain, isSsh, label, type Session, type TunnelSpec } from "./api";
import { newTunnel } from "./editor";
import { engine, tr } from "./i18n";
import { allSessions, changeHooks, describeTunnel, KINDS, saveTunnels } from "./sessions";
import { openView, otherConns, tabs, type View } from "./terminal";
import { confirm, dialog, fail, h, helpButton, icon, iconButton, toast } from "./ui";

interface Status {
  sessionId: string;
  /** Vuoto se il tunnel non dipende da un terminale. */
  connId: string;
  spec: TunnelSpec;
  port: number;
  state: "wait" | "on" | "off";
  error: string;
  up: number;
  down: number;
}

let running: Status[] = [];
/** Avvisati quando lo stato di un tunnel cambia. */
export const tunnelHooks: (() => void)[] = [];

/** In funzione senza terminale. */
const free = (r: Status) => !r.connId && r.state !== "off";
const same = (a: Status, b: Status) => a.sessionId === b.sessionId && a.spec.id === b.spec.id;

/** Un tunnel senza terminale si è fermato: lo dice alle schede che lo stavano usando. */
function stopped(r: Status) {
  const left = running.some((x) => !x.connId && same(x, r));
  for (const t of tabs) {
    if (t.session?.id === r.sessionId && !running.some((x) => x.connId === t.connId && same(x, r))) t.lostTunnel(r.spec.id, left);
  }
  // Una domanda rimasta sullo schermo non serve più.
  if (!running.some((x) => free(x) && x.sessionId === r.sessionId)) dispatchEvent(new CustomEvent("conn-ended", { detail: `keep:${r.sessionId}` }));
}

async function refresh() {
  const now = await invoke<Status[]>("tunnels_list");
  const before = running;
  running = now;
  for (const r of before) if (free(r) && !now.some((x) => free(x) && same(x, r))) stopped(r);
  tunnelHooks.forEach((f) => f());
}

void listen<string | null>("tunnels", ({ payload }) => {
  if (payload) toast(tr`Un tunnel si è fermato. ${engine(payload)}`, true);
  void refresh().catch(fail);
});

/** Tunnel tenuti aperti senza terminale: chiudendo l'app si fermano. */
export const keptCount = () => running.filter((t) => !t.connId && t.state !== "off").length;

/** Avviso per la barra di stato: c'è solo se un tunnel non funziona. */
export function tunnelAlert(): HTMLElement | null {
  const off = running.filter((t) => t.state === "off").length;
  const wait = running.filter((t) => t.state === "wait" && t.error).length;
  if (!off && !wait) return null;
  return h("button", { type: "button", className: "tunnel-alert", onclick: openTunnels }, off ? tr("Tunnel fermo") : tr("Tunnel in riconnessione"));
}

const connOf = (s: Session) => `keep:${s.id}`;

/** Avvia un tunnel salvato; con la porta occupata ne propone un'altra. */
async function keep(s: Session, t: TunnelSpec): Promise<void> {
  otherConns.add(connOf(s));
  try {
    await invoke("tunnel_keep", { sessionId: s.id, id: t.id, attended: true });
  } catch (e) {
    const free = t.kind === "remote" || !t.listenPort ? t.listenPort : await invoke<number>("port_free", { port: t.listenPort });
    if (free === t.listenPort) throw e;
    if (!(await confirm(tr("Porta occupata"), engine(e), tr`Usa la ${free}`, false))) return;
    const now = { ...t, listenPort: free };
    await saveTunnels(s.id, saved(s).map((x) => (x.id === t.id ? now : x)));
    return keep(s, now);
  }
  await refresh();
}

/** I tunnel di adesso: la riga sullo schermo può essere vecchia. */
const saved = (s: Session) => allSessions().find((x) => x.id === s.id)?.tunnels ?? [];

async function halt(r: Status) {
  const tab = r.connId && tabs.find((t) => t.connId === r.connId);
  if (tab) await tab.stopTunnel(r.spec.id);
  else if (r.connId) await invoke("tunnel_stop", { connId: r.connId, id: r.spec.id });
  else await invoke("tunnel_release", { sessionId: r.sessionId, id: r.spec.id });
  await refresh();
}

/** All'avvio dell'app: nessuna domanda, perché può non esserci nessuno a rispondere. */
export async function startAutoTunnels() {
  for (const s of allSessions().filter(isSsh)) {
    for (const t of s.tunnels.filter((t) => t.autoStart)) {
      otherConns.add(connOf(s));
      await invoke("tunnel_keep", { sessionId: s.id, id: t.id, attended: false }).catch((e) => toast(`${label(s)}: ${engine(e)}`, true));
    }
  }
  await refresh();
}

async function add() {
  const list = allSessions().filter(isSsh).sort((a, b) => label(a).localeCompare(label(b)));
  if (!list.length) return toast(tr("Salva prima una connessione SSH: il tunnel passa da lì."));
  const pick = list.length === 1 ? { id: list[0].id } : await dialog({
    title: tr("Nuovo tunnel"),
    fields: [{ name: "id", label: tr("Da quale server passa"), type: "select", value: list[0].id, options: list.map((s) => [s.id, label(s)]) }],
    ok: tr("Continua"),
  });
  const s = pick && list.find((x) => x.id === pick.id);
  const t = s && (await newTunnel(label(s)));
  if (!t) return;
  await saveTunnels(s.id, [...saved(s), t]);
  await keep(s, t);
}

function page(): View {
  const list = h("div", { className: "keys" });
  let shown = "";
  let traffic: [HTMLElement, () => string][] = [];

  const amount = (r?: Status) => (r && r.up + r.down ? tr`${bytes(r.up)} inviati, ${bytes(r.down)} ricevuti` : "");
  const find = (sessionId: string, connId: string, id: string) => running.find((r) => r.sessionId === sessionId && r.connId === connId && r.spec.id === id);

  function card(s: Session | undefined, t: TunnelSpec, r?: Status) {
    const state = r?.state ?? "off";
    const text = state === "on" ? (r!.connId ? tr("Attivo finché la sua scheda resta aperta") : tr("Attivo"))
      : state === "wait" ? (r!.error ? tr`Non collegato, riprovo da solo. ${explain(r!.error)}` : tr("Connessione in corso…"))
      : r ? tr`Fermo. ${explain(r.error)}` : tr("Fermo");
    const act = (name: string, run: () => Promise<unknown>, cls = "") => {
      const b = h("button", { type: "button", className: cls, onclick: () => {
        b.disabled = true;
        void run().catch(fail).finally(() => { b.disabled = false; });
      } }, name);
      return b;
    };
    const at = r?.port || t.listenPort;
    const copy = async () => {
      // Numerico: con "localhost" alcuni programmi, come MySQL, non usano la rete.
      await writeText(`127.0.0.1:${at}`);
      toast(tr`${`127.0.0.1:${at}`} copiato`);
    };
    const auto = s && h("input", { type: "checkbox", className: "switch", checked: !!t.autoStart, onchange: () =>
      void saveTunnels(s.id, saved(s).map((x) => (x.id === t.id ? { ...x, autoStart: auto!.checked } : x))).catch(fail) });
    const drop = async () => {
      if (!(await confirm(tr("Rimuovere il tunnel?"), describeTunnel(t, r?.port), tr("Rimuovi")))) return;
      if (r) await halt(r);
      await saveTunnels(s!.id, saved(s!).filter((x) => x.id !== t.id));
    };
    const count = h("small", { className: "amount" }, amount(r));
    if (r) traffic.push([count, () => amount(find(r.sessionId, r.connId, t.id))]);
    return h("div", { className: "card tunnel-card", "data-state": state },
      h("span", { className: "badge", "data-tone": state === "on" ? "green" : "blue" }, icon("cable")),
      h("div", { className: "grow" },
        h("strong", {}, `${s ? label(s) : tabs.find((x) => x.connId === r?.connId)?.title ?? tr("Connessione")}, ${KINDS[t.kind]}`),
        h("small", {}, describeTunnel(t, r?.port)),
        h("small", { className: "state" }, text), count, r?.error && helpButton(text)),
      h("div", { className: "acts" },
        auto && h("label", { className: "inline", title: tr("Si apre da solo quando avvii Shellhen") }, auto, tr("Con l'app")),
        at > 0 && t.kind !== "remote" && act(tr("Copia indirizzo"), copy),
        r && state !== "off" ? act(tr("Ferma"), () => halt(r)) : s && act(tr("Avvia"), () => keep(s, t), "primary"),
        s && iconButton("trash", tr("Rimuovi tunnel"), () => void drop().catch(fail))));
  }

  function paint() {
    const rest = new Set(running);
    const rows = allSessions().filter(isSsh).flatMap((s) => s.tunnels.map((t) => {
      const mine = running.filter((r) => r.sessionId === s.id && r.spec.id === t.id);
      const r = mine.find((x) => !x.connId) ?? mine[0];
      if (r) rest.delete(r);
      return { s, t: t as TunnelSpec, r };
    }));
    const all: { s?: Session; t: TunnelSpec; r?: Status }[] = [...rows, ...[...rest].map((r) => ({ t: r.spec, r }))];
    // Il traffico cambia ogni secondo: ridisegnare tutto toglierebbe il fuoco ai pulsanti.
    const now = JSON.stringify(all.map(({ s, t, r }) => [s && label(s), t, r && { ...r, up: 0, down: 0 }]));
    if (now === shown) return traffic.forEach(([el, text]) => { el.textContent = text(); });
    shown = now;
    traffic = [];
    list.replaceChildren(...(all.length ? all.map(({ s, t, r }) => card(s, t, r)) : [
      h("div", { className: "nothing" }, h("span", { className: "badge", "data-tone": "green" }, icon("cable")), h("strong", {}, tr("Nessun tunnel.")),
        h("p", {}, tr("Un tunnel porta sul tuo computer un servizio del server, per esempio un database.")))]));
  }

  tunnelHooks.push(paint);
  changeHooks.push(paint);
  let timer = 0;
  const el = h("div", { className: "view page" },
    h("header", {}, h("h2", { className: "grow" }, tr("Tunnel")), h("button", { type: "button", className: "primary", onclick: () => void add().catch(fail) }, tr("Nuovo tunnel…"))),
    h("small", {}, tr("Restano aperti anche senza terminale, finché Shellhen è in funzione, e rispondono solo a questo computer.")),
    list);
  return {
    el,
    live: false,
    start: () => {
      paint();
      void refresh().catch(fail);
      timer = window.setInterval(() => { if (el.offsetParent && !document.hidden) void refresh().catch(() => {}); }, 1000);
    },
    dispose: () => {
      clearInterval(timer);
      for (const hooks of [tunnelHooks, changeHooks]) hooks.splice(hooks.indexOf(paint), 1);
    },
  };
}

export function openTunnels() {
  openView(tr("Tunnel"), page);
}

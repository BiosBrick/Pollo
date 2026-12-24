import { invoke } from "@tauri-apps/api/core";
import { engine, tr } from "./i18n";

export interface TunnelSpec {
  id: string;
  kind: "local" | "remote" | "dynamic";
  listenPort: number;
  targetHost: string;
  targetPort: number;
}

export type Protocol = "ssh" | "telnet" | "serial" | "vnc" | "rdp";

export interface Session {
  /** Vuoto nelle sessioni della prima versione: vale "ssh". */
  protocol: Protocol | "";
  id: string;
  name: string;
  folder: string;
  host: string;
  port: number;
  user: string;
  auth: "auto" | "password" | "key";
  keyPath: string;
  jump: string;
  tunnels: TunnelSpec[];
  x11: boolean;
  agentForward: boolean;
  baud: number;
  tags: string[];
  env: "" | "dev" | "test" | "prod";
  favorite: boolean;
  notes: string;
  startCommand: string;
  openWith: "" | "terminal" | "files" | "server";
}

export const ENVS: Record<string, string> = { dev: tr("Sviluppo"), test: "Test", prod: tr("Produzione") };

export interface Entry {
  name: string;
  path: string;
  isDir: boolean;
  isLink: boolean;
  size: number;
  mtime: number | null;
  mode: number | null;
  perms: string;
}

export interface Progress {
  file: string;
  done: number;
  total: number;
  skipped: number;
}

export interface Prompt {
  id: string;
  connId: string;
  ask: {
    kind: "hostkey" | "secret";
    title: string;
    message: string;
    fields: { label: string; echo: boolean }[];
    canRemember: boolean;
  };
}

export interface Stats {
  load: number;
  cpus: number;
  memUsed: number;
  memTotal: number;
  disk: string;
}

export const isMac = navigator.userAgent.includes("Mac");
export const uid = () => crypto.randomUUID();

export function emptySession(): Session {
  return {
    protocol: "ssh", id: "", name: "", folder: "", host: "", port: 22, user: "",
    auth: "auto", keyPath: "", jump: "", tunnels: [], x11: false, agentForward: false, baud: 115200,
    tags: [], env: "", favorite: false, notes: "", startCommand: "", openWith: "",
  };
}

export const PORTS: Record<Protocol, number> = { ssh: 22, telnet: 23, serial: 0, vnc: 5900, rdp: 3389 };
export const protocol = (s: Session): Protocol => s.protocol || "ssh";
export const isSsh = (s: Session | null | undefined): s is Session => !!s && protocol(s) === "ssh";

/** Indirizzo leggibile, es. `utente@host:2222` o `vnc host:5901`. */
export function address(s: Session): string {
  const p = protocol(s);
  if (p === "serial") return `${s.host}, ${s.baud} baud`;
  const user = s.user ? `${s.user}@` : "";
  const port = s.port === PORTS[p] ? "" : `:${s.port}`;
  return `${p === "ssh" ? "" : `${p} `}${user}${s.host}${port}`;
}

export const label = (s: Session) => s.name || address(s);

/** Interpreta `utente@host:porta`, `ssh utente@host -p porta`, `vnc://host`, `telnet://host:porta`. */
export function parseTarget(text: string): Session | null {
  const url = /^(telnet|vnc|rdp):\/\/(?:([^\s@/]+)@)?(\[[0-9a-fA-F:]+\]|[^\s:@/]+)(?::(\d{1,5}))?\/?$/.exec(text.trim());
  if (url) {
    const kind = url[1] as Protocol;
    const n = url[4] ? +url[4] : PORTS[kind];
    if (n < 1 || n > 65535) return null;
    return { ...emptySession(), protocol: kind, user: url[2] ?? "", host: url[3].replace(/^\[|\]$/g, ""), port: n };
  }
  let t = text.trim().replace(/^ssh(:\/\/|\s+)/, "");
  let port = 22;
  t = t.replace(/\s*-p\s*(\d+)\s*/, (_, p) => ((port = +p), " ")).trim();
  const m = /^([^\s@]+)@(\[[0-9a-fA-F:]+\]|[^\s:@/]+)(?::(\d+))?\/?$/.exec(t);
  if (!m) return null;
  if (m[3]) port = +m[3];
  if (port < 1 || port > 65535) return null;
  return { ...emptySession(), user: m[1], host: m[2].replace(/^\[|\]$/g, ""), port };
}

/** Aggiunge un consiglio in parole semplici agli errori più comuni. */
export function explain(e: unknown): string {
  const t = String(e);
  const hints: [RegExp, string][] = [
    [/lookup|resolve|nodename|name or service|host.*(unknown|not known|sconosciuto)/i, tr("L'indirizzo non esiste o manca la connessione a internet. Controlla che il nome sia scritto bene.")],
    [/refused/i, tr("Il computer risponde, ma non accetta connessioni su questa porta. Controlla la porta e che il servizio sia attivo.")],
    [/non risponde|timed? ?out|tempo scaduto/i, tr("Il computer non risponde. Può essere spento, fuori dalla tua rete o protetto da un firewall o una VPN.")],
    [/unreachable|no route/i, tr("Il computer non è raggiungibile da questa rete. Se serve una VPN, attivala e riprova.")],
    [/accesso negato/i, tr("Utente, password o chiave non sono corretti.")],
    [/no common|algorithm/i, tr("Il server usa metodi di cifratura troppo vecchi o non compatibili.")],
  ];
  const hint = hints.find(([r]) => r.test(t))?.[1];
  return hint ? `${engine(t)}\n${hint}` : engine(t);
}

// I tasti devono arrivare in ordine: un solo invio alla volta, e nel
// frattempo ciò che si digita viene accumulato.
const queue: { ids: string[]; data: string }[] = [];
let sending = false;
export async function write(ids: string[], data: string) {
  const last = queue[queue.length - 1];
  if (last && last.ids.join() === ids.join()) last.data += data;
  else queue.push({ ids, data });
  if (sending) return;
  sending = true;
  try {
    while (queue.length) await invoke("term_write", { ...queue.shift()! });
  } finally {
    sending = false;
  }
}

export function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
  return `${i && n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
}

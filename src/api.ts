import { invoke } from "@tauri-apps/api/core";
import { trace } from "./diary";
import { engine, tr } from "./i18n";

export interface TunnelSpec {
  id: string;
  kind: "local" | "remote" | "dynamic";
  listenPort: number;
  /** Se inizia con "/" è un socket Unix del server. */
  targetHost: string;
  targetPort: number;
  /** Si apre insieme all'app, senza terminale. */
  autoStart?: boolean;
}

/** Strada verso il server; `kind` vuoto = come la cartella. */
export interface Proxy {
  kind: "" | "none" | "socks5" | "http" | "command";
  host: string;
  port: number;
  user: string;
  command: string;
}

export type Protocol = "ssh" | "telnet" | "serial" | "vnc" | "rdp" | "s3" | "webdav" | "ftp";

export interface Session {
  /** Vuoto nelle sessioni della prima versione: vale "ssh". */
  protocol: Protocol | "";
  id: string;
  name: string;
  folder: string;
  host: string;
  port: number;
  user: string;
  auth: "auto" | "password" | "key" | "agent";
  keyPath: string;
  /** Certificato OpenSSH; vuoto = quello accanto alla chiave, se c'è. */
  certificate: string;
  /** Percorso dell'agent; vuoto = il primo che ha chiavi, "none" = nessuno. */
  agent: string;
  /** Impronta dell'unica chiave dell'agent da offrire. */
  agentKey: string;
  /** Id di un'identità; vuoto = l'accesso scritto qui, "folder" = come la cartella. */
  identity: string;
  /** Id di una connessione; vuoto = come la cartella, "none" = nessuna. */
  jump: string;
  proxy: Proxy;
  /** Accetta anche i metodi vecchi e deboli. */
  legacy: boolean;
  /** Segue ~/.ssh/config: ciò che dice il file non si cambia qui. */
  linked: boolean;
  /** Id del catalogo di squadra da cui arriva; vuoto = è di questo computer. */
  team: string;
  tunnels: TunnelSpec[];
  x11: boolean;
  agentForward: boolean;
  /** Secondi tra un controllo della linea e l'altro; 0 = predefinito. */
  keepalive: number;
  baud: number;
  /** Zero nelle sessioni vecchie: vale 8. */
  dataBits: number;
  parity: "" | "even" | "odd";
  stopBits: number;
  flow: "" | "xonxoff" | "rtscts";
  /** Millisecondi di pausa tra le righe incollate. */
  pasteDelay: number;
  tags: string[];
  /** Vuoto = come la cartella. */
  env: "" | "none" | "dev" | "test" | "prod";
  favorite: boolean;
  notes: string;
  startCommand: string;
  openWith: "" | "terminal" | "files" | "server";
  /** Schema di colori; vuoto = quello delle impostazioni. */
  scheme: string;
  /** Tipo di terminale; vuoto = "xterm-256color". */
  termType: string;
  /** Una voce per variabile: "NOME=valore". */
  envVars: string[];
  /** Registro automatico; vuoto = come la cartella. */
  log: "" | "on" | "off";
  /** Cronologia dei comandi: vuoto = come le impostazioni. */
  history: "" | "on" | "off";
  /** S3, WebDAV e FTP: vuoto = protetta con TLS, "implicit" = TLS dal primo byte, "none" = in chiaro. */
  tls: "" | "implicit" | "none";
  /** Cartella di partenza di S3, WebDAV e FTP; per S3 comincia dal contenitore. */
  base: string;
  /** Regione di S3; vuota = ricavata dall'indirizzo. */
  region: string;
  /** "off" non conserva le versioni precedenti dei file cambiati qui. */
  versions: "" | "off";
  /** Il terminale continua sul server senza linea, dentro tmux. */
  keep: boolean;
  /** Desktop remoto: "system" si apre con il programma del sistema. */
  viewer: "" | "system";
  /** Disposizione dei tasti di Windows; vuoto = si scrive con la tastiera di qui. */
  keyboard: string;
  /** Il programma del sistema può scambiare gli appunti con il server. */
  shareClipboard: boolean;
}

/** Shell di questo computer; tutto vuoto = quella del sistema. */
export interface Shell {
  name: string;
  program: string;
  args: string[];
  /** Distribuzione WSL. */
  distro: string;
  dir: string;
}

/** Porta seriale, con marca e modello del dispositivo se noti. */
export interface Port {
  path: string;
  name: string;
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
  files: number;
  copied: number;
}

/** Un file che sul server c'è già: quello da copiare e quello di là. */
export interface Clash {
  path: string;
  size: number;
  mtime: number | null;
  oldSize: number;
  oldMtime: number | null;
}

/** Com'è finito un trasferimento. */
export interface Report {
  done: number;
  copied: number;
  skipped: number;
  /** Lasciati com'erano, per scelta. */
  kept: number;
  /** Percorso sul server e nome avuto su questo computer. */
  renamed: [string, string][];
  saved: string[];
  missed: string[];
  /** Da sovrascrivere solo con il consenso: non sono stati toccati. */
  ask: string[];
  /** Ci sono già: prima di iniziare serve una risposta. */
  clash: Clash[];
  failed: { path: string; reason: string }[];
  /** È caduta la linea: si riprende con la prossima connessione. */
  lost: boolean;
  /** Tra due server: è caduta quella del server di partenza. */
  lostFrom: boolean;
  /** Gli altri file sono già a posto. */
  late: boolean;
}

export interface Prompt {
  id: string;
  connId: string;
  ask: {
    kind: "hostkey" | "hostchange" | "secret" | "command" | "admin" | "certificate" | "open";
    title: string;
    message: string;
    fields: { label: string; echo: boolean }[];
    canRemember: boolean;
    /** Solo per "hostchange": impronte registrate, con la riga del file, e quella di oggi. */
    change: { algorithm: string; known: [number, string][]; new: string } | null;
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
    auth: "auto", keyPath: "", certificate: "", agent: "", agentKey: "", identity: "", jump: "",
    proxy: { kind: "", host: "", port: 0, user: "", command: "" }, legacy: false, linked: false, team: "", tunnels: [], x11: false, agentForward: false, keepalive: 0, baud: 115200,
    dataBits: 8, parity: "", stopBits: 1, flow: "", pasteDelay: 0,
    tags: [], env: "", favorite: false, notes: "", startCommand: "", openWith: "",
    scheme: "", termType: "", envVars: [], log: "", history: "", versions: "", keep: false, tls: "", base: "", region: "",
    viewer: "", keyboard: "", shareClipboard: false,
  };
}

export const PORTS: Record<Protocol, number> = { ssh: 22, telnet: 23, serial: 0, vnc: 5900, rdp: 3389, s3: 443, webdav: 443, ftp: 21 };
/** La porta solita, che cambia con la protezione. */
export const usualPort = (p: Protocol, tls: Session["tls"] = "") => (tls === "implicit" ? 990 : tls === "none" && p !== "ftp" && PLACES.includes(p) ? 80 : PORTS[p]);
export const protocol = (s: Session): Protocol => s.protocol || "ssh";
export const isSsh = (s: Session | null | undefined): s is Session => !!s && protocol(s) === "ssh";

/** Un luogo di soli file, senza terminale. */
export const PLACES: Protocol[] = ["s3", "webdav", "ftp"];
export const isPlace = (s: Session | null | undefined): s is Session => !!s && PLACES.includes(protocol(s));
/** Ha file da mostrare nel gestore. */
export const hasFiles = (s: Session | null | undefined): s is Session => isSsh(s) || isPlace(s);

/** L'utente con cui si entra: lo può dare un'identità, vedi defaults.ts. */
export const lookup = { user: (s: Session) => s.user };

/** Indirizzo leggibile, es. `utente@host:2222` o `vnc host:5901`. */
export function address(s: Session): string {
  const p = protocol(s);
  if (p === "serial") {
    // La forma abbreviata dei manuali, es. 7E1; quella solita non si scrive.
    const line = `${s.dataBits || 8}${{ "": "N", even: "E", odd: "O" }[s.parity || ""]}${s.stopBits || 1}`;
    return `${s.host}, ${s.baud} baud${line === "8N1" ? "" : ` ${line}`}`;
  }
  const name = lookup.user(s);
  // Una chiave di accesso non è un nome da leggere.
  const user = name && p !== "s3" ? `${name}@` : "";
  const port = s.port === usualPort(p, s.tls) ? "" : `:${s.port}`;
  const base = isPlace(s) ? (s.base ?? "").replace(/^\/*(?=.)/, "/") : "";
  return `${p === "ssh" ? "" : `${p} `}${user}${s.host}${port}${base}`;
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

/** Un indirizzo incollato intero, come `https://cloud.esempio.it/dav`: `kind` è il tipo già scelto. Una password scritta dentro si ignora. */
export function parsePlace(text: string, kind: Protocol): Partial<Session> | null {
  const m = /^(https?|davs?|webdavs?|ftps?|ftpes):\/\/(?:([^\s@/:]*)(?::[^\s@/]*)?@)?(\[[0-9a-fA-F:]+\]|[^\s:@/?#]+)(?::(\d{1,5}))?(\/[^\s?#]*)?/i.exec(text.trim());
  if (!m) return null;
  const scheme = m[1].toLowerCase();
  const ftp = scheme.startsWith("ftp");
  const web = ftp ? "ftp" : kind === "s3" ? "s3" : kind === "webdav" || !scheme.startsWith("http") ? "webdav" : null;
  if (!web) return null;
  const plain = (t: string) => { try { return decodeURIComponent(t); } catch { return t; } };
  const tls = scheme === "ftps" ? "implicit" : ftp || /s$/.test(scheme) ? "" : "none";
  const port = m[4] ? +m[4] : usualPort(web, tls);
  if (port < 1 || port > 65535) return null;
  return { protocol: web, tls, host: m[3].replace(/^\[|\]$/g, ""), port, base: plain(m[5] ?? "").replace(/\/+$/, ""), ...(m[2] ? { user: plain(m[2]) } : {}) };
}

/** Aggiunge un consiglio in parole semplici agli errori più comuni. */
export function explain(e: unknown): string {
  trace(e);
  const t = String(e);
  const hints: [RegExp, string][] = [
    // Prima degli altri: dicono già chi non ha risposto.
    [/comando del proxy/i, ""],
    [/il proxy .*non risponde/i, tr("Il server non c'entra: controlla l'indirizzo del proxy o la rete da cui ti colleghi.")],
    [/non raggiunge il server/i, tr("Il proxy funziona: controlla l'indirizzo del server, o chiedi a chi gestisce il proxy se è permesso.")],
    [/lookup|resolve|nodename|name or service|host.*(unknown|not known|sconosciuto)/i, tr("L'indirizzo non esiste o manca la connessione a internet. Controlla che il nome sia scritto bene.")],
    [/refused/i, tr("Il computer risponde, ma non accetta connessioni su questa porta. Controlla la porta e che il servizio sia attivo.")],
    [/non risponde|timed? ?out|tempo scaduto/i, tr("Il computer non risponde. Può essere spento, fuori dalla tua rete o protetto da un firewall o una VPN.")],
    [/unreachable|no route/i, tr("Il computer non è raggiungibile da questa rete. Se serve una VPN, attivala e riprova.")],
    [/accesso negato/i, tr("Utente, password o chiave non sono corretti.")],
    [/no common|algorithm/i, tr("Il server conosce solo metodi vecchi. Se è un dispositivo di cui ti fidi, in Modifica, Avanzate accendi la compatibilità per questa connessione.")],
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

import { invoke } from "@tauri-apps/api/core";

export interface TunnelSpec {
  id: string;
  kind: "local" | "remote" | "dynamic";
  listenPort: number;
  targetHost: string;
  targetPort: number;
}

export interface Session {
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
}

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
    id: "", name: "", folder: "", host: "", port: 22, user: "",
    auth: "auto", keyPath: "", jump: "", tunnels: [],
  };
}

export const label = (s: Session) => s.name || `${s.user}@${s.host}`;

/** Interpreta `utente@host:porta` (anche `ssh utente@host -p porta`). */
export function parseTarget(text: string): Session | null {
  let t = text.trim().replace(/^ssh(:\/\/|\s+)/, "");
  let port = 22;
  t = t.replace(/\s*-p\s*(\d+)\s*/, (_, p) => ((port = +p), " ")).trim();
  const m = /^([^\s@]+)@(\[[0-9a-fA-F:]+\]|[^\s:@/]+)(?::(\d+))?\/?$/.exec(t);
  if (!m) return null;
  if (m[3]) port = +m[3];
  if (port < 1 || port > 65535) return null;
  return { ...emptySession(), user: m[1], host: m[2].replace(/^\[|\]$/g, ""), port };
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

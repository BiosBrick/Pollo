// Proxy e programmi per raggiungere i server. Quelli delle cartelle si scelgono in identity.ts.
import { hasFiles, type Proxy, type Session } from "./api";
import { folderProxy, jumpOf } from "./defaults";
import { tr } from "./i18n";

export const noProxy = (): Proxy => ({ kind: "", host: "", port: 0, user: "", command: "" });

/** `inherit`: testo della prima voce, quella che non sceglie nulla. */
export const proxyKinds = (inherit: string): [Proxy["kind"], string][] =>
  [["", inherit], ["none", tr("Nessuno, connessione diretta")], ["socks5", "SOCKS5"], ["http", "HTTP"], ["command", tr("Un programma di questo computer")]];

/** Il proxy da cui passa una connessione. Dietro un jump host conta quello del jump host. */
export function proxyOf(s: Session): Proxy | null {
  if (!hasFiles(s) || jumpOf(s)) return null;
  if (s.proxy.kind) return s.proxy.kind === "none" ? null : s.proxy;
  const p = folderProxy(s.folder);
  return p?.kind === "none" ? null : p;
}

export const proxyName = (p: Proxy) => (p.kind === "command" ? tr("Un programma di questo computer") : `Proxy ${p.host}:${p.port}`);

/** Toglie ciò che non riguarda il tipo scelto. */
export function tidyProxy(p: Proxy): Proxy {
  if (p.kind === "command") return { ...noProxy(), kind: p.kind, command: p.command.trim() };
  if (p.kind === "socks5" || p.kind === "http") return { ...noProxy(), kind: p.kind, host: p.host.trim(), port: p.port, user: p.user.trim() };
  return { ...noProxy(), kind: p.kind };
}

export const COMMAND_HINT = tr("Puoi usare %h per l'indirizzo, %p per la porta e %r per l'utente. La prima volta vedrai il comando e deciderai se eseguirlo.");

// Lavorare come amministratore: quali connessioni lo stanno facendo, l'avviso sempre
// in vista e la conferma in più in produzione. La password la chiede il motore.
import { invoke } from "@tauri-apps/api/core";
import { label, type Session } from "./api";
import { envOf } from "./defaults";
import { confirm, fail, h, icon } from "./ui";
import { tr } from "./i18n";

const on = new Set<string>();
/** Chiamate quando la modalità cambia: più viste possono mostrare la stessa connessione. */
export const adminHooks: (() => void)[] = [];
const changed = () => adminHooks.forEach((f) => f());
/** La modalità vale per una connessione: dopo una caduta si torna al proprio utente. */
export const isAdmin = (connId: string) => on.has(connId);

/** In produzione, anche se lo dice solo la cartella, serve un sì in più. `what`: che cosa sta per succedere. */
export const sure = async (s: Session | null, what: string) => !s || envOf(s) !== "prod" || confirm(tr`${label(s)} è in produzione`, what, tr("Conferma"));

export async function enter(s: Session | null, connId: string) {
  if (await sure(s, tr("Come amministratore ogni modifica vale per tutto il server. Continuare?"))) {
    on.add(connId);
    changed();
  }
  return on.has(connId);
}

/** Esce e dimentica la password, anche se si era scelto di ricordarla. */
export function leave(connId: string) {
  if (!on.delete(connId)) return;
  changed();
  void invoke("admin_forget", { connId }).catch(fail);
}

/** Il server ha detto di no per i permessi. */
export const denied = (e: unknown) => /permission denied/i.test(String(e));

export const badge = () => h("strong", { className: "admin-tag" }, icon("shield"), tr("Amministratore"));

/** Striscia che resta in vista finché la modalità è accesa. */
export const banner = (out: () => void) => h("div", { className: "admin-on", role: "status" },
  badge(), h("span", {}, tr("Le modifiche valgono per tutto il server.")), h("button", { type: "button", onclick: out }, tr("Esci")));

/** Un comando che nel terminale chiede da sé la password. Ogni shell capisce `sh -c`. */
export const raised = (command: string) => `sh -c 'exec $(command -v sudo || command -v doas) "$@"' sh ${command}`;

/** Le ultime righe di un log che il proprio utente non può leggere. */
export async function showLog(connId: string, kind: string, target: string) {
  const lines = h("div", { className: "lines", tabIndex: 0, role: "region", "aria-label": "Log" });
  const read = async () => {
    const text = (await invoke<string>("admin_log", { connId, kind, target })).trimEnd();
    lines.replaceChildren(h("div", {}, text || tr("Il log è vuoto.")));
    lines.scrollTop = lines.scrollHeight;
  };
  await read();
  const again = h("button", { type: "button", onclick: () => { again.disabled = true; void read().catch(fail).finally(() => { again.disabled = false; }); } }, tr("Aggiorna"));
  const close = h("button", { type: "button", className: "primary", onclick: () => w.close() }, tr("Chiudi"));
  const w = h("dialog", { className: "compare" }, h("h2", {}, tr`Log di ${target}`), badge(), lines, h("menu", {}, again, close));
  w.onclose = () => w.remove();
  document.body.append(w);
  w.showModal();
  lines.scrollTop = lines.scrollHeight;
  close.focus();
}

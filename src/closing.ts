// Chiusura dell'app e ricarica della pagina: una sola domanda per tutto quello che si interromperebbe o andrebbe perso.
import { getCurrentWindow } from "@tauri-apps/api/window";
import { transferCount } from "./files";
import { endLogs } from "./log";
import { flushDiary, heldBack } from "./remember";
import { flushSettings } from "./settings";
import { abandon, tabs } from "./terminal";
import { keptCount } from "./tunnels";
import { dialog } from "./ui";
import { tr } from "./i18n";

/** La domanda è già sullo schermo: un'altra richiesta non ne apre una seconda. */
let asking = false;

/** Quello che resta da scrivere sul disco, anche quando non c'è nulla da chiedere. */
async function finish() {
  await endLogs();
  await flushDiary();
  await flushSettings().catch(() => {});
}

/** Quello che si perderebbe, in parole; vuoto se nulla. */
function losses(reload = false) {
  // Una shell di questo computer si chiude con l'app senza chiedere, ma una ricarica nessuno se l'aspetta.
  const n = tabs.filter((t) => (t.session || (reload && !t.view)) && !t.from && t.live).length;
  // Flotta, Log, controlli e agenti AI lavorano con connessioni proprie, che nessuna scheda di sessione conta.
  const jobs = tabs.filter((t) => t.view && !t.session && t.live).length;
  const unsaved = tabs.filter((t) => t.view?.unsaved).length;
  const taping = tabs.some((t) => t.panes.some((p) => p.taping));
  // I tunnel tenuti dal motore non dipendono dalla pagina.
  const kept = reload ? 0 : keptCount();
  const copies = transferCount();
  const held = heldBack();
  if (!n && !taping && !kept && !copies && !jobs && !unsaved && !held) return "";
  const stay = tabs.flatMap((t) => t.panes).filter((p) => p.live && p.kept).length;
  return [
    unsaved && (unsaved === 1 ? tr("Un file ha modifiche non salvate, che andranno perse.") : tr`${unsaved} file hanno modifiche non salvate, che andranno perse.`),
    n && (n === 1 ? tr("C'è una sessione attiva.") : tr`Ci sono ${n} sessioni attive.`),
    stay && (stay === 1 ? tr("Un terminale continua sul server e lo ritrovi quando torni.") : tr`${stay} terminali continuano sul server e li ritrovi quando torni.`),
    kept && (kept === 1 ? tr("Un tunnel è aperto e si fermerà.") : tr`${kept} tunnel sono aperti e si fermeranno.`),
    copies && (copies === 1 ? tr("Un trasferimento non è finito e si interromperà.") : tr`${copies} trasferimenti non sono finiti e si interromperanno.`),
    jobs && (jobs === 1 ? tr("Una scheda ha qualcosa in corso, che si interromperà.") : tr`${jobs} schede hanno qualcosa in corso, che si interromperà.`),
    taping && tr("Una registrazione è in corso e andrà persa."),
    held && (held === 1 ? tr("Un comando aspetta che sblocchi la cassaforte per entrare nella cronologia, e andrà perso.") : tr`${held} comandi aspettano che sblocchi la cassaforte per entrare nella cronologia, e andranno persi.`),
  ].filter(Boolean).join(" ");
}

async function agree(title: string, message: string, ok: string) {
  asking = true;
  const r = await dialog({ title, message, ok }).finally(() => { asking = false; });
  return r !== null;
}

export async function onClose(e: { preventDefault(): void }) {
  if (asking) return e.preventDefault();
  const lost = losses();
  if (!lost) return finish();
  e.preventDefault();
  if (!(await agree(tr("Chiudere Shellhen?"), lost, tr("Chiudi tutto")))) return;
  await finish();
  await getCurrentWindow().destroy();
}

/** L'unico modo di ricaricare la pagina; `false` se la persona preferisce di no. */
export async function reloadPage(): Promise<boolean> {
  if (asking) return false;
  const lost = losses(true);
  if (lost && !(await agree(tr("Ricaricare la finestra?"), tr`Serve per applicare le nuove impostazioni. ${lost}`, tr("Ricarica")))) return false;
  await abandon();
  await endLogs();
  await flushDiary();
  location.reload();
  return true;
}

/** Tasti e menu del sistema ricaricherebbero la pagina senza chiedere nulla. */
export function keepPage(page: EventTarget = window) {
  page.addEventListener("keydown", (ev) => {
    const e = ev as KeyboardEvent;
    if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r")) e.preventDefault();
  });
  page.addEventListener("contextmenu", (e) => {
    const at = e.target as Element;
    const s = getSelection();
    // Nei campi e sul testo selezionato serve per copiare e incollare, e non ricarica.
    if (!at.closest("input, textarea, [contenteditable]") && !(s && !s.isCollapsed && s.containsNode(at, true))) e.preventDefault();
  });
}

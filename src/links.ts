// Richieste arrivate da fuori: riga di comando e collegamenti ssh://.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { emptySession } from "./api";
import { openFiles } from "./commander";
import { engine, tr } from "./i18n";
import { allSessions } from "./sessions";
import { settings } from "./settings";
import { openSession, openTab } from "./terminal";
import { dialog, fail, toast } from "./ui";

interface Address { user: string; host: string; port: number }
type Request =
  | { kind: "session"; id: string }
  | { kind: "target"; address: Address }
  | { kind: "link"; scheme: "ssh" | "sftp"; address: Address; path: string }
  | { kind: "refused"; message: string };

let asking = false;

/** Un collegamento può venire da chiunque: si vede l'indirizzo intero e si decide. */
async function openLink({ scheme, address: a, path }: Extract<Request, { kind: "link" }>) {
  const host = a.host.includes(":") ? `[${a.host}]` : a.host;
  const full = `${scheme}://${a.user && `${a.user}@`}${host}:${a.port}${path}`;
  if (!settings.links) return toast(tr`Collegamento non aperto: ${full}. Per usarli, accendili nelle Impostazioni, in Connessioni e file.`, true);
  // Una pagina potrebbe lanciarne molti: finché si decide sul primo gli altri si scartano.
  if (asking) return;
  asking = true;
  try {
    const r = await dialog({
      title: tr("Aprire questo collegamento?"),
      message: [full, tr("Arriva da un sito o da un altro programma. Connettiti solo se riconosci l'indirizzo."),
        path && tr("La cartella indicata non si apre da sola: la trovi nel gestore file.")].filter(Boolean).join("\n\n"),
      fields: a.user ? [] : [{ name: "user", label: tr("Utente"), required: true }],
      ok: tr("Connetti"),
      // Il fuoco parte da Annulla: un Invio già premuto non deve collegare.
      danger: true,
    });
    if (!r) return;
    const session = { ...emptySession(), host: a.host, port: a.port, user: a.user || r.user.trim() };
    if (scheme === "sftp") openFiles(session);
    else openTab(session);
  } finally {
    asking = false;
  }
}

function run(r: Request) {
  if (r.kind === "link") return openLink(r);
  if (r.kind === "refused") return toast(tr`Collegamento non aperto. ${engine(r.message)}`, true);
  if (r.kind === "target") return openTab({ ...emptySession(), ...r.address });
  const s = allSessions().find((x) => x.id === r.id);
  if (s) openSession(s);
}

/** Da chiamare quando il catalogo è pronto. */
export async function takeRequests() {
  const take = async () => { for (const r of await invoke<Request[]>("requests_take")) void run(r); };
  await listen("requests", () => void take().catch(fail));
  await take();
}

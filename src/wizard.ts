// Procedura guidata: crea una connessione senza conoscere i termini tecnici.
import { invoke } from "@tauri-apps/api/core";
import { emptySession, explain, label, PORTS, type Protocol, type Session } from "./api";
import { editSession, saveSession } from "./sessions";
import { openSession } from "./terminal";
import { choose, confirm, dialog, fail, type Choice } from "./ui";

type Goal = "files" | "terminal" | "desktop" | "cable" | "expert";

const MACHINES: Choice<Partial<Session> & { example: string }>[] = [
  { icon: "fleet", title: "Server o VPS a noleggio", text: "Indirizzo e utente sono nell'email del fornitore.", value: { user: "root", example: "203.0.113.10" } },
  { icon: "folder", title: "Spazio web o hosting", text: "Cerca \"accesso SSH\" o \"SFTP\" nel pannello del fornitore.", value: { example: "miosito.it" } },
  { icon: "cable", title: "Raspberry Pi", text: "Deve essere acceso, nella tua stessa rete e con SSH attivo.", value: { host: "raspberrypi.local", user: "pi", example: "raspberrypi.local" } },
  { icon: "save", title: "NAS di casa o ufficio", text: "Attiva SSH nelle impostazioni del NAS.", value: { user: "admin", example: "192.168.1.20" } },
  { icon: "screen", title: "Un altro computer", text: "Un Mac o un PC Linux con l'accesso remoto attivo.", value: { example: "192.168.1.30" } },
];

export async function guide() {
  const goal = await choose<Goal>("Cosa vuoi fare?", [
    { icon: "folder", title: "Gestire file", text: "Copiare documenti da e verso un sito, un server o un NAS.", value: "files" },
    { icon: "term", title: "Comandare un server", text: "Scrivere comandi in un terminale.", value: "terminal" },
    { icon: "screen", title: "Vedere un altro schermo", text: "Usare a distanza il desktop di un computer.", value: "desktop" },
    { icon: "cable", title: "Collegare un dispositivo con un cavo", text: "Router, schede elettroniche e apparati seriali.", value: "cable" },
    { icon: "edit", title: "Ho già tutti i dati", text: "Vai al modulo completo.", value: "expert" },
  ]);
  if (!goal) return;
  if (goal === "expert" || goal === "cable") {
    const s = await editSession({ ...emptySession(), ...(goal === "cable" ? { protocol: "serial" as const, port: 0 } : {}) });
    if (s) openSession(s);
    return;
  }

  let kind: Protocol = "ssh";
  let base: Partial<Session> & { example: string };
  if (goal === "desktop") {
    const k = await choose<Protocol>("Che computer è?", [
      { icon: "screen", title: "Windows", text: "Serve un'edizione Pro con \"Desktop remoto\" attivo nelle impostazioni.", value: "rdp" },
      { icon: "screen", title: "Mac o Linux", text: "Sul Mac attiva \"Condivisione schermo\" e la password per i visori VNC.", value: "vnc" },
    ]);
    if (!k) return;
    kind = k;
    base = { example: "192.168.1.30" };
  } else {
    const m = await choose("A cosa ti colleghi?", MACHINES);
    if (!m) return;
    base = m;
  }

  const ssh = kind === "ssh";
  const r = await dialog({
    title: "Ultimi dettagli",
    ok: "Salva e connetti",
    fields: [
      { name: "host", label: "Indirizzo", value: base.host, placeholder: base.example, required: true, hint: "Un nome come miosito.it oppure numeri come 192.168.1.20" },
      { name: "user", label: "Nome utente", value: base.user, required: ssh, when: () => kind !== "vnc" },
      { name: "secret", label: "Password", type: "password", when: () => kind !== "rdp", hint: "Resta nel portachiavi del tuo computer. Se la lasci vuota ti verrà chiesta." },
      { name: "name", label: "Come vuoi chiamarla?", placeholder: "Il mio sito" },
      { name: "port", label: "Porta", type: "number", placeholder: String(PORTS[kind]), group: "Porta diversa da quella standard" },
    ],
  });
  if (!r) return;
  const port = r.port ? +r.port : PORTS[kind];
  if (!Number.isInteger(port) || port < 1 || port > 65535) return fail("La porta deve essere tra 1 e 65535");
  const session: Session = {
    ...emptySession(),
    protocol: kind,
    host: r.host.trim().replace(/^[a-z]+:\/\//i, "").replace(/\/.*$/, ""),
    port,
    user: kind === "vnc" ? "" : r.user.trim(),
    name: r.name.trim(),
    auth: "auto",
    openWith: goal === "files" ? "files" : "",
    favorite: true,
  };
  // Meglio scoprire subito un indirizzo sbagliato, ma senza impedire di salvare.
  const alive = await invoke<Record<string, number | null>>("probe", { targets: [{ id: "x", host: session.host, port }] }).catch(() => null);
  if (alive && alive.x === null) {
    const go = await confirm(`${session.host} non risponde`, explain("Il computer non risponde.").split("\n")[1] + "\n\nVuoi salvarla lo stesso?", "Salva lo stesso", false);
    if (!go) return;
  }
  const saved = await saveSession(session, r.secret || null);
  if (saved && (alive?.x ?? null) !== null) openSession(saved);
  else if (saved) fail(`${label(saved)} è nel catalogo: aprila quando il computer sarà raggiungibile`);
}

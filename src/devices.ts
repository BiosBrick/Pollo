// Gli stessi dati su più computer: un file cifrato in un posto scelto dalla persona.
// Il motore unisce; qui si sceglie dove, e si decide ciò che non può passare da solo.
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { isSsh, label, uid } from "./api";
import { describe, refresh, type Diff } from "./backup";
import { catalog, findIdentity } from "./defaults";
import { engine, locale, tr } from "./i18n";
import { FIELDS } from "./import";
import { changeHooks } from "./sessions";
import { vault } from "./secrets";
import { flushSettings } from "./settings";
import { otherConns } from "./terminal";
import { confirm, dialog, fail, h, iconButton, toast } from "./ui";

export interface Place { kind: "folder" | "server"; path: string; session: string }
interface Status { place: Place; passwords: boolean; last: number }
export interface Clash { key: string; kind: string; name: string; deleted: "" | "here" | "there"; fields: [string, unknown, unknown][] }
export interface Warn { name: string; kind: string; text: string }
export interface Plan {
  state: "same" | "done" | "ask" | "locked"; arriving: Record<string, Diff>; leaving: Record<string, Diff>;
  clashes: Clash[]; warnings: Warn[]; secrets: number; stamp: string; gone: string[]; wrote: boolean;
}
export type Choices = Record<string, "mine" | "theirs">;

const NAME = "shellhen.age";
const PARTS: Record<string, string> = { sessions: tr("Connessioni"), identities: tr("Identità"), recipes: tr("Ricette"), folders: tr("Valori delle cartelle"), passwords: tr("Password") };

/** Ciò che va letto prima di dire sì, uno per riga. */
export const mustRead = (p: Plan): string[] => [
  ...p.warnings.map((w) => JSON.stringify([w.name, w.kind, w.text])),
  ...Object.entries(p.arriving).flatMap(([k, d]) => d.removed.map((n) => JSON.stringify([k, n]))),
];

/** `seen`: ciò che la persona ha già letto. Una scelta può portarne altro. */
export const asks = (p: Plan, seen: Set<string>) => p.clashes.length > 0 || mustRead(p).some((x) => !seen.has(x));

export function warnText({ name, kind, text }: Warn): string {
  const at = name.replace(/\s+/g, " ");
  switch (kind) {
    case "start": return tr`${at}, sul server appena connessi: ${text}`;
    case "vars": return tr`${at}, variabili per la shell del server: ${text}`;
    case "proxy": return tr`${at}, su questo computer per connettersi: ${text}`;
    case "agent": return tr`${at}: il server potrà usare le chiavi del tuo agent`;
    case "x11": return tr`${at}: i programmi del server potranno aprire finestre qui`;
    case "legacy": return tr`${at}: accetta metodi di cifratura vecchi`;
    case "plain": return tr`${at}: si collega senza protezione, e tutto viaggia leggibile`;
    case "clipboard": return tr`${at}: il server potrà leggere gli appunti di questo computer, e scriverli`;
    case "viewer": return tr`${at}: si apre con il programma del sistema, non in una scheda`;
    case "socket": return tr`${at}: usa le chiavi di un altro agent, ${text}`;
    case "moved": return tr`${at}: ora porta a ${text}. La password salvata qui per il server di prima si toglie`;
    case "way": return text ? tr`${at}: ora ci arriva passando da ${text}. La password salvata qui per la strada di prima si toglie` : tr`${at}: ora ci arriva direttamente. La password salvata qui per la strada di prima si toglie`;
    case "env": return tr`${at}: non è più in produzione, quindi chiede meno conferme`;
    case "identity": return tr`${at}: entra con la tua identità ${text}`;
    default: return `${at}: ${kind} ${text}`;
  }
}

/** Un valore come lo legge una persona. */
export function shown(field: string, v: unknown): string {
  if (field === "tls") return v === "none" ? tr("No, in chiaro") : v === "implicit" ? tr("Sì, con TLS dal primo istante") : tr("Sì, con TLS");
  if (field === "viewer") return v === "system" ? tr("Programma del sistema") : tr("In una scheda");
  if (v === null || v === undefined || v === "" || (Array.isArray(v) && !v.length)) return tr("(vuoto)");
  if (typeof v === "boolean") return v ? tr("Sì") : tr("No");
  if (field === "identity") return findIdentity(String(v))?.name ?? String(v);
  if (field === "jump") return catalog.sessions.filter((s) => s.id === v).map(label)[0] ?? String(v);
  if (typeof v !== "object") return String(v);
  const text = (x: unknown): string => (x && typeof x === "object" ? Object.values(x).map(text).filter(Boolean).join(" ") : x === false || x === null ? "" : String(x));
  return (Array.isArray(v) ? v.map(text).join(", ") : text(v)) || tr("(vuoto)");
}

const parts = (all: Record<string, Diff>) => Object.keys(PARTS).flatMap((k) => {
  const d = all[k] && describe(all[k], k);
  return d ? [h("p", { className: "said" }, h("strong", {}, PARTS[k]), "\n", d)] : [];
});

/** Che cosa cambia, e le scelte che mancano; `null` se la persona rinuncia. */
function review(p: Plan): Promise<Choices | null> {
  return new Promise((resolve) => {
    const choices: Choices = {};
    let out: Choices | null = null;
    const ok = h("button", { type: "submit", className: "primary" }, tr("Unisci"));
    const paint = () => { ok.disabled = p.clashes.some((c) => !choices[c.key]); };
    const clash = (c: Clash) => {
      const name = c.name || PARTS[c.kind];
      const text = c.kind === "passwords" ? tr("La password salvata è diversa.") : c.deleted === "here" ? tr("Eliminata qui, cambiata nel file.") : c.deleted === "there" ? tr("Cambiata qui, eliminata dal file.") : tr("Cambiata da tutte e due le parti.");
      const [mine, theirs] = c.deleted === "here" ? [tr("Eliminala"), tr("Tieni quella del file")] : c.deleted === "there" ? [tr("Tieni quella di qui"), tr("Eliminala")] : [tr("Tieni quella di qui"), tr("Tieni quella del file")];
      const pick = h("select", { "aria-label": tr`Quale tenere di ${name}` }, h("option", { value: "" }, tr("Scegli…")), h("option", { value: "mine" }, mine), h("option", { value: "theirs" }, theirs));
      pick.onchange = () => {
        if (pick.value) choices[c.key] = pick.value as "mine" | "theirs";
        else delete choices[c.key];
        paint();
      };
      return h("tr", {},
        h("td", {}, h("strong", {}, name), h("small", {}, `${PARTS[c.kind] ?? c.kind}. ${text}`)),
        h("td", {}, ...c.fields.filter(([, a, b]) => shown("", a) !== shown("", b)).map(([f, a, b]) => h("small", {}, `${FIELDS[f] ?? f}: `, ...(c.deleted ? [shown(f, c.deleted === "here" ? b : a)] : [tr`qui ${shown(f, a)}, nel file ${shown(f, b)}`]))), pick));
    };
    const [arriving, leaving] = [parts(p.arriving), parts(p.leaving)];
    const form = h("form", {},
      h("p", {}, tr("Finché non confermi non cambia nulla.")),
      !!p.clashes.length && h("div", {}, h("h3", {}, tr("Da decidere")), h("div", { className: "rows" }, h("table", {}, h("tbody", {}, ...p.clashes.map(clash))))),
      !!p.warnings.length && h("div", {}, h("h3", {}, tr("Da controllare: accetta solo ciò che riconosci")), h("ul", {}, ...p.warnings.map((w) => h("li", {}, warnText(w))))),
      !!arriving.length && h("div", {}, h("h3", {}, tr("Arriva qui")), ...arriving),
      !!p.secrets && h("p", {}, tr`Password in arrivo: ${p.secrets}`),
      !!leaving.length && h("div", {}, h("h3", {}, tr("Va nel file")), ...leaving),
      h("menu", {}, h("button", { type: "button", onclick: () => d.close() }, tr("Annulla")), ok));
    const back = document.activeElement as HTMLElement | null;
    const d = h("dialog", { className: "wizard import share" }, h("header", {}, h("h2", {}, tr("Che cosa cambia")), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" }, form));
    form.onsubmit = (e) => { e.preventDefault(); out = choices; d.close(); };
    d.onclose = () => { d.remove(); back?.focus(); resolve(out); };
    paint();
    document.body.append(d);
    d.showModal();
    d.querySelector<HTMLElement>("select")?.focus();
  });
}

/** Un lavoro che può aprire una connessione sua: le domande arrivano qui, e alla fine si chiude. */
async function owned<T>(work: (owner: string) => Promise<T>): Promise<T> {
  const owner = uid();
  otherConns.add(owner);
  try {
    return await work(owner);
  } finally {
    otherConns.delete(owner);
    dispatchEvent(new CustomEvent("conn-ended", { detail: owner }));
    void invoke("pool_close", { owner }).catch(fail);
  }
}

const run = (owner: string, mode: "auto" | "look" | "apply", choices: Choices = {}, stamp = "") => invoke<Plan>("devices_sync", { owner, how: { mode, choices, stamp } });

/** Porta nell'interfaccia ciò che il motore ha già scritto. */
async function arrived(p?: Plan) {
  if (p && !p.wrote) return;
  // Una preferenza cambiata nel frattempo non deve perdersi rileggendo.
  await flushSettings();
  await refresh();
}

let busy = false;

/** Guarda, chiede ciò che serve e unisce. `first`: la prima volta si mostra sempre. */
export async function syncNow(first = false): Promise<boolean> {
  if (busy) return false;
  busy = true;
  try {
    return await owned(async (owner) => {
      const choices: Choices = {};
      const seen = new Set<string>();
      for (let shownOnce = !first; ;) {
        await flushSettings();
        let p = await run(owner, "look", choices);
        if (p.state !== "ask") {
          await arrived(p);
          toast(tr("Questo computer e il file hanno già le stesse cose"));
          return true;
        }
        if (asks(p, seen) || !shownOnce) {
          const picked = await review(p);
          if (!picked) return false;
          Object.assign(choices, picked);
          mustRead(p).forEach((x) => seen.add(x));
          shownOnce = true;
          // Una scelta può cambiare ciò che va controllato.
          if (p.clashes.length) continue;
        }
        // Se cade la linea dopo aver scritto qui, le finestre devono saperlo lo stesso.
        p = await run(owner, "apply", choices, p.stamp).catch(async (e) => { await arrived(); throw e; });
        await arrived(p);
        // Cambiato proprio ora, qui o nel file: si riguarda.
        if (p.state === "ask") continue;
        toast(tr("Fatto: questo computer e il file hanno le stesse cose"));
        return true;
      }
    });
  } finally {
    busy = false;
  }
}

let told = "";
let on = false;

async function quietly() {
  if (!on || busy || document.querySelector("dialog[open]")) return;
  busy = true;
  let p: Plan;
  try {
    await flushSettings();
    p = await run(uid(), "auto");
    await arrived(p);
    if (p.state === "same" || p.state === "done") told = "";
  } catch (e) {
    // Una chiavetta tolta si dice una volta, non ogni minuto.
    if (told !== String(e)) toast(engine(e), true, [tr("Apri"), openDevices]);
    told = String(e);
    return;
  } finally {
    busy = false;
  }
  if (p.state === "ask" && told !== p.stamp) {
    told = p.stamp;
    toast(tr("Da un altro computer arrivano modifiche da controllare"), false, [tr("Vedi"), () => syncNow()]);
  }
}

let started = false;
async function watch() {
  const s = await invoke<Status | null>("devices_status");
  on = s?.place.kind === "folder" && !!s.last;
  if (on && !started) {
    started = true;
    let soon = 0;
    changeHooks.push(() => { clearTimeout(soon); soon = window.setTimeout(() => void quietly().catch(fail), 3000); });
    setInterval(() => void quietly().catch(fail), 60_000);
  }
}

export async function startDevices() {
  await watch();
  await quietly();
}

const where = (p: Place) => (p.kind === "folder" ? `${p.path}/${NAME}` : `${catalog.sessions.filter((s) => s.id === p.session).map(label)[0] ?? "?"}: ${p.path}`);
const PASSWORDS = tr("Di base restano fuori. Se le accendi finiscono nel file, cifrate: chi ha il file e la passphrase le ha tutte. Vale per questo computer, e gli altri le ricevono solo se le accendono anche loro.");

export async function openDevices(): Promise<void> {
  const s = await invoke<Status | null>("devices_status");
  if (!s) return setup();
  const last = s.last ? new Date(s.last).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" }) : tr("mai");
  const pass = h("input", { type: "checkbox", className: "switch", checked: s.passwords, "aria-label": tr("Anche le password") });
  pass.onchange = () => void (async () => {
    const want = pass.checked;
    if (want && !(await confirm(tr("Mettere nel file anche le password?"), PASSWORDS, tr("Metti anche le password")))) return void (pass.checked = false);
    pass.disabled = true;
    await invoke("devices_passwords", { on: want }).catch((e) => { pass.checked = !want; throw e; }).finally(() => { pass.disabled = false; pass.focus(); });
    toast(want ? tr("Dal prossimo giro ci sono anche le password") : tr("Questo computer non aggiunge e non prende più password. Quelle già nel file ci restano: per toglierle crea un file nuovo"));
  })().catch(fail);
  const act = (work: () => Promise<unknown>) => () => { d.close(); void work().catch(fail); };
  const leave = async () => {
    if (!(await confirm(tr("Scollegare questo computer?"), tr("I dati di qui e il file restano come sono. Smettono soltanto di aggiornarsi a vicenda."), tr("Scollega")))) return;
    await invoke("devices_stop");
    on = false;
    toast(tr("Questo computer è scollegato"));
  };
  // Da bloccata il giro automatico si ferma senza chiedere nulla: qui si dice.
  const held = h("p", { role: "status" });
  const paint = () => { held.textContent = vault.locked && s.place.kind === "folder" && s.last ? tr("La cassaforte è bloccata: l'aggiornamento automatico riprende quando la sblocchi.") : ""; };
  paint();
  addEventListener("vault", paint);
  const back = document.activeElement as HTMLElement | null;
  const d = h("dialog", { className: "share" }, h("form", { method: "dialog" },
    h("h2", {}, tr("Gli stessi dati su più computer")),
    h("p", {}, where(s.place)),
    h("p", {}, tr`Ultima volta: ${last}.`, " ", s.place.kind === "folder" ? tr("Si aggiorna da solo mentre l'app è aperta.") : tr("Con un server si aggiorna quando lo chiedi tu.")),
    held,
    h("label", { className: "field check" }, h("span", {}, tr("Anche le password")), h("span", { className: "line" }, pass), h("small", {}, PASSWORDS)),
    h("menu", {}, h("button", { type: "button", onclick: act(leave) }, tr("Scollega…")), h("button", { type: "submit" }, tr("Chiudi")),
      h("button", { type: "button", className: "primary", onclick: act(() => syncNow(!s.last)) }, tr("Sincronizza ora")))));
  d.onclose = () => { removeEventListener("vault", paint); d.remove(); back?.focus(); };
  document.body.append(d);
  d.showModal();
  d.querySelector<HTMLElement>("button.primary")!.focus();
}

/** Dove, poi la passphrase, poi si guarda che cosa cambia. Rinunciando non resta nulla. */
async function setup() {
  const servers = catalog.sessions.filter(isSsh).map((s): [string, string] => [s.id, label(s)]);
  const r = await dialog({
    title: tr("Gli stessi dati su più computer"), ok: tr("Continua"),
    message: tr("Connessioni, identità, ricette e valori delle cartelle in un file cifrato, in un posto tuo. Ogni computer che lo apre con la stessa passphrase unisce i suoi dati agli altri. Il progetto Shellhen non riceve nulla."),
    fields: [
      { name: "kind", label: tr("Dove tenere il file"), type: "select", value: "folder", options: [["folder", tr("In una cartella: sincronizzata, di rete o su una chiavetta")], ...(servers.length ? [["server", tr("Su un mio server, via SFTP")] as [string, string]] : [])] },
      { name: "folder", label: tr("Cartella"), required: true, when: (v) => v.kind === "folder", hint: tr`Dentro ci sarà il file ${NAME}`, pick: { label: tr("Sfoglia…"), run: () => open({ directory: true, title: tr("Dove tenere il file") }) } },
      { name: "session", label: tr("Server"), type: "select", options: servers, value: servers[0]?.[0], when: (v) => v.kind === "server" },
      { name: "path", label: tr("File sul server"), value: NAME, required: true, when: (v) => v.kind === "server", hint: tr("Senza / iniziale parte dalla tua cartella sul server") },
    ],
  });
  if (!r) return;
  const place: Place = r.kind === "server" ? { kind: "server", path: r.path, session: r.session } : { kind: "folder", path: r.folder, session: "" };
  const done = await owned(async (owner) => {
    const found = await invoke<boolean>("devices_find", { owner, place });
    for (let error = ""; ;) {
      const p = await dialog({
        title: found ? tr("Il file c'è già") : tr("Scegli una passphrase"), ok: tr("Continua"),
        message: [error, found ? tr("Scrivi la passphrase con cui è stato creato.") : tr("Serve per aprire il file su ogni computer. Shellhen la tiene con le password salvate di questo e non la manda a nessuno. Se la perdi, il file non si apre più: nessuno può recuperarla. Scrivila anche in un posto sicuro.")].filter(Boolean).join("\n\n"),
        fields: [
          { name: "word", label: tr("Passphrase"), type: "password", required: true, hint: found ? "" : tr("Almeno 12 caratteri. Quattro o cinque parole a caso vanno bene.") },
          ...(found ? [] : [{ name: "again", label: tr("Ripeti la passphrase"), type: "password" as const, required: true }]),
          { name: "passwords", label: tr("Anche le password"), type: "checkbox", hint: PASSWORDS },
        ],
      });
      if (!p) return false;
      if (!found && p.word !== p.again) { error = tr("Le due passphrase non sono uguali."); continue; }
      try {
        await invoke("devices_start", { owner, place, passphrase: p.word, passwords: !!p.passwords });
        return true;
      } catch (e) {
        error = engine(e);
      }
    }
  });
  if (!done) return;
  let good = false;
  try {
    good = await syncNow(true);
  } finally {
    if (!good) await invoke("devices_stop");
  }
  await watch();
  if (!good) toast(tr("Non è cambiato nulla"));
}


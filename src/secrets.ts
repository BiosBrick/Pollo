// Dove stanno le password: portachiavi, cassaforte o gestore di password. Le regole sono nel motore (secrets.rs):
// qui ci sono la domanda per sbloccare, le impostazioni e la scelta della voce di un gestore.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { confirm, dialog, fail, h, toast } from "./ui";
import { engine, tr } from "./i18n";

export interface Vault {
  place: "keychain" | "vault";
  locked: boolean;
  /** Minuti senza usare l'app prima del blocco; 0 = mai. */
  minutes: number;
  sleep: boolean;
}

/** Voce di un gestore di password: dice dove cercare, non è un segreto. */
export interface Reference {
  manager: string;
  item: string;
  /** Voce del codice a due fattori. */
  code: string;
}

/** Una sola copia, aggiornata dal motore. */
export const vault: Vault = { place: "keychain", locked: false, minutes: 15, sleep: true };
const inVault = () => vault.place === "vault";
/** Lunghezza minima, la stessa del motore. */
const SHORT = 12;

export const savedNote = () => (inVault() ? tr("Salvata nella cassaforte, cifrata con la tua password principale.") : tr("Salvata nel portachiavi del sistema, mai su file."));
export const staysNote = () => (inVault() ? tr("Resta nella cassaforte, su questo computer. Se la lasci vuota ti verrà chiesta.") : tr("Resta nel portachiavi del tuo computer. Se la lasci vuota ti verrà chiesta."));
export const rememberLabel = () => (inVault() ? tr("Ricorda nella cassaforte") : tr("Ricorda nel portachiavi"));

const adopt = (v: Vault | null) => {
  if (v) Object.assign(vault, v);
  dispatchEvent(new Event("vault"));
};
export const loadVault = async () => adopt(await invoke<Vault | null>("vault_state"));
/** Lo chiede al motore: il suo avviso può arrivare un attimo dopo l'errore. */
export const isLocked = () => loadVault().then(() => vault.locked, () => false);

// ---- blocco ----

let asking: Promise<boolean> | null = null;
/** Chiede la password principale finché è giusta. Una domanda sola, anche se la aspettano in tanti. */
export function unlock(): Promise<boolean> {
  asking ??= ask().finally(() => { asking = null; });
  return asking;
}

async function ask() {
  let wrong = "";
  for (;;) {
    const r = await dialog({
      title: tr("Sblocca la cassaforte"),
      message: wrong || tr("Serve una password salvata, oppure la chiave di versioni e cronologia."),
      ok: tr("Sblocca"), cancel: tr("Non ora"),
      fields: [{ name: "password", label: tr("Password principale"), type: "password", required: true }],
    });
    if (!r) {
      await invoke("vault_dismiss");
      return false;
    }
    try {
      await invoke("vault_unlock", { password: r.password });
      return true;
    } catch (e) {
      wrong = engine(e);
    }
  }
}

export const toggleLock = async () => { await (vault.locked ? unlock() : invoke("vault_lock")); };

let touched = 0;
/** Usare l'app rimanda il blocco; basta dirlo ogni tanto. */
export function touch(now = Date.now()) {
  if (!inVault() || vault.locked || now - touched < 10_000) return;
  touched = now;
  void invoke("vault_touch").catch(fail);
}

export function startVault() {
  void listen<Vault>("vault", (e) => adopt(e.payload));
  void listen("unlock", () => void unlock().catch(fail));
  for (const k of ["keydown", "pointerdown", "wheel"]) addEventListener(k, () => touch(), { capture: true, passive: true });
  return loadVault();
}

// ---- spostamento ----

/** Una password principale nuova, scritta due volte. */
async function newMaster(title: string, message: string, ok: string, old = false) {
  let wrong = "";
  for (;;) {
    const r = await dialog({
      title, message: wrong || message, ok,
      fields: [
        ...(old ? [{ name: "old", label: tr("Password principale di adesso"), type: "password" as const, required: true }] : []),
        { name: "one", label: tr("Password principale nuova"), type: "password", required: true, hint: tr("Almeno 12 caratteri. Quattro parole a caso si ricordano bene e sono difficili da indovinare.") },
        { name: "two", label: tr("Scrivila di nuovo"), type: "password", required: true },
      ],
    });
    if (!r) return null;
    if ([...r.one].length < SHORT) wrong = tr("È troppo corta: servono almeno 12 caratteri.");
    else if (r.one !== r.two) wrong = tr("Le due password sono diverse: scrivile di nuovo.");
    else return r;
  }
}

interface Moved { count: number; left: number; unread: number }
const told = (m: Moved, text: string) => toast([text,
  m.left && tr("Alcune copie non si sono potute togliere dal posto di prima."),
  m.unread && tr("Quelle che il portachiavi non ha fatto leggere sono rimaste lì."),
].filter(Boolean).join(" "));

async function toVault() {
  const r = await newMaster(tr("Sposta le password nella cassaforte"),
    tr("La cassaforte è un file su questo computer, cifrato con una password principale. Shellhen non la conserva: se la dimentichi, le password salvate non si possono recuperare."), tr("Sposta"));
  if (!r) return;
  const move = (skip: boolean) => invoke<Moved>("vault_move", { to: "vault", password: r.one, skip });
  const done = await move(false).catch(async (e) => {
    // Senza portachiavi, come su alcuni Linux, non c'è nulla da copiare; ma potrebbe essere solo chiuso.
    if (!String(e).startsWith("Portachiavi:")) throw e;
    const go = await confirm(tr("Il portachiavi non risponde"), `${engine(e)}\n\n${tr("Se questo computer non ne ha uno, puoi continuare. Se invece è solo chiuso, annulla e sbloccalo: altrimenti le password che contiene resterebbero lì, e le versioni dei file e la cronologia già salvate non si leggerebbero più.")}`, tr("Continua senza"));
    return go ? move(true) : null;
  });
  if (done) told(done, done.count === 1 ? tr("Spostata nella cassaforte: 1 voce.") : tr`Spostate nella cassaforte: ${done.count} voci.`);
}

async function toKeychain() {
  if (!(await confirm(tr("Riportare le password nel portachiavi?"), tr("Il portachiavi si apre insieme al tuo computer, senza password principale. La cassaforte viene eliminata solo dopo aver riletto ogni voce."), tr("Riporta"), false))) return;
  const done = await invoke<Moved>("vault_move", { to: "keychain", password: null, skip: false });
  told(done, done.count === 1 ? tr("Riportata nel portachiavi: 1 voce.") : tr`Riportate nel portachiavi: ${done.count} voci.`);
}

async function changeMaster() {
  let message = tr("Le password salvate restano le stesse. Le copie della cassaforte fatte prima si aprono ancora con quella vecchia.");
  for (;;) {
    const r = await newMaster(tr("Cambia la password principale"), message, tr("Cambia"), true);
    if (!r) return;
    try {
      await invoke("vault_password", { old: r.old, new: r.one });
      return toast(tr("Password principale cambiata"));
    } catch (e) {
      message = engine(e);
    }
  }
}

async function forgotten() {
  if (!(await confirm(tr("Ricominciare senza la cassaforte?"), tr("Le password salvate andranno scritte di nuovo, e le versioni dei file, la cronologia e i ritratti dei server già salvati non si leggeranno più. Il file della cassaforte viene messo da parte, non eliminato."), tr("Ricomincia")))) return;
  const name = await invoke<string>("vault_reset");
  toast(tr`Ora le password stanno nel portachiavi. La cassaforte di prima è in ${name}`);
}

// ---- impostazioni ----

type Row = (title: string, text: string, control: HTMLElement, wide?: boolean) => HTMLElement;
const button = (text: string, run: () => Promise<unknown>) => {
  const b = h("button", { type: "button", onclick: () => {
    b.disabled = true;
    // Un pulsante spento perde il fuoco: dopo lo riprende, se nessun altro l'ha preso.
    void run().catch(fail).finally(() => { b.disabled = false; if (b.isConnected && (document.activeElement ?? document.body) === document.body) b.focus(); });
  } }, text);
  return b;
};

/** Le righe della sezione. Quelle della cassaforte ci sono solo se è in uso. */
export function vaultRows(row: Row) {
  const where = h("small", { role: "status" });
  const move = button("", () => (inVault() ? toKeychain() : toVault()));
  const lock = button("", toggleLock);
  const change = button(tr("Cambia password principale…"), changeMaster);
  const again = button(tr("Ricomincia…"), async () => { await forgotten(); if (!again.isConnected) move.focus(); });
  const timing = (minutes: number, sleep: boolean) => invoke("vault_timing", { minutes, sleep }).catch((e) => { fail(e); paint(); });
  const wait = h("select", { onchange: () => void timing(+wait.value, vault.sleep) });
  const sleep = h("input", { type: "checkbox", className: "switch", role: "switch", onchange: () => void timing(vault.minutes, sleep.checked) });
  const managers = h("small", {});
  const first = row(tr("Dove stanno le password"), tr("Il portachiavi del sistema si apre insieme al computer. La cassaforte è un file di Shellhen con una password principale: serve dove il portachiavi non c'è, o se vuoi un blocco in più."), h("span", { className: "inline" }, where, move));
  const own = [
    row(tr("Cassaforte"), tr("Da bloccata le password salvate, le versioni dei file e la cronologia non si possono usare. Le connessioni già aperte continuano. S3, WebDAV e FTP chiedono di sbloccarla quando la password serve di nuovo."), h("span", { className: "inline" }, lock, change)),
    row(tr("Blocca se non uso Shellhen"), "", wait),
    row(tr("Blocca quando il computer si sospende"), tr("Su macOS prima della sospensione; su Windows e Linux al risveglio."), sleep),
  ];
  const lost = row(tr("Password principale dimenticata"), tr("Nessuno può recuperarla. Puoi ricominciare e scrivere di nuovo le password."), again);
  const last = row(tr("Gestori di password"), tr("Una connessione può prendere la password, e il codice a due fattori, dal gestore che usi già. Shellhen la chiede al suo programma quando serve e non la conserva. Si sceglie in Modifica, Accesso, oppure in un'identità."), managers);
  const box = document.createDocumentFragment();
  box.append(first, last);

  function paint() {
    where.textContent = !inVault() ? tr("Nel portachiavi del sistema") : vault.locked ? tr("Nella cassaforte, bloccata") : tr("Nella cassaforte, sbloccata");
    move.textContent = inVault() ? tr("Riporta nel portachiavi…") : tr("Sposta nella cassaforte…");
    lock.textContent = vault.locked ? tr("Sblocca…") : tr("Blocca ora");
    const times = [...new Set([5, 15, 60, 240, 0, vault.minutes])];
    if (wait.dataset.list !== times.join()) wait.replaceChildren(...times.map((n) => h("option", { value: String(n) }, !n ? tr("Mai") : n % 60 ? tr`Dopo ${n} minuti` : n === 60 ? tr("Dopo un'ora") : tr`Dopo ${n / 60} ore`)));
    wait.dataset.list = times.join();
    wait.value = String(vault.minutes);
    sleep.checked = vault.sleep;
    // Togliere e mettere le righe, non nasconderle: la ricerca nelle impostazioni le farebbe ricomparire.
    const show = (list: HTMLElement[], on: boolean) => { if (!on) list.forEach((r) => r.remove()); else if (!list[0].isConnected && last.parentNode) last.before(...list); };
    show(own, inVault());
    show([lost], inVault() && vault.locked);
  }
  void invoke<{ name: string; here: boolean }[] | null>("managers_list").then((all) => {
    const here = (all ?? []).filter((m) => m.here).map((m) => m.name);
    managers.textContent = here.length ? tr`Trovati: ${here.join(", ")}` : tr("Nessuno trovato su questo computer");
  }).catch(fail);
  paint();
  addEventListener("vault", paint);
  void loadVault().catch(fail);
  return { rows: [first, ...(inVault() ? own : []), ...(inVault() && vault.locked ? [lost] : []), last], dispose: () => removeEventListener("vault", paint) };
}

// ---- voce di un gestore ----

const blank = (): Reference => ({ manager: "", item: "", code: "" });

/** La scelta per una connessione o un'identità. `secret`: il campo della password, che non serve più. */
export function managerPicker(id: string, secret: HTMLInputElement) {
  let now = blank();
  let first = "";
  let names: Record<string, string> = {};
  const usual = secret.placeholder;
  const say = h("small", { className: "voice" });
  const pick = h("button", { type: "button", onclick: () => void choose().catch(fail) }, tr("Scegli…"));
  const el = h("div", { className: "field" }, h("span", {}, tr("Gestore di password")), h("div", { className: "picker" }, say, pick));
  function paint() {
    const parts = [now.item, now.code && tr`codice: ${now.code}`].filter(Boolean).join(", ");
    say.textContent = say.title = parts ? `${names[now.manager] ?? now.manager}: ${parts}` : tr("Nessuno: la password la scrivi tu");
    secret.disabled = !!now.item;
    secret.placeholder = now.item ? "" : usual;
    const note = secret.parentElement?.querySelector("small");
    if (note) note.textContent = now.item ? tr("La dà il gestore di password") : savedNote();
    if (now.item) secret.value = "";
  }
  async function choose() {
    const all = await invoke<{ id: string; name: string; here: boolean }[]>("managers_list");
    names = Object.fromEntries(all.map((m) => [m.id, m.name]));
    const uses = (v: Record<string, string>) => !!v.manager;
    let draft = now, wrong = "";
    for (;;) {
      const r = await dialog({
        title: tr("Prendi la password da un gestore"),
        message: wrong || tr("Shellhen la chiede al programma da riga di comando del gestore quando ti connetti, e non la conserva. Il gestore può chiederti di sbloccarlo."),
        ok: tr("Usa questa"),
        fields: [
          { name: "manager", label: tr("Gestore di password"), type: "select", value: draft.manager, options: [["", tr("Nessuno")], ...all.map((m): [string, string] => [m.id, m.here ? m.name : tr`${m.name} (non trovato)`])] },
          { name: "item", label: tr("Voce della password"), value: draft.item, placeholder: "op://Server/web/password", hint: tr("Per 1Password un indirizzo che comincia con op://, per gli altri il nome della voce."), when: uses },
          { name: "code", label: tr("Voce del codice a due fattori"), value: draft.code, placeholder: tr("Facoltativo"), hint: tr("Serve solo se il server chiede un codice. Per 1Password finisce con ?attribute=otp."), when: uses },
        ],
      });
      if (!r) return;
      draft = r.manager ? { manager: r.manager, item: r.item.trim(), code: r.code.trim() } : blank();
      if (!draft.item && !draft.code) draft = blank();
      // Lo ricontrolla il motore, ma a quel punto la finestra è già chiusa.
      const bad = [draft.item, draft.code].some((x) => x && (x.startsWith("-") || (draft.manager === "op" && !x.startsWith("op://"))));
      if (!bad) break;
      wrong = tr("Voce non valida: per 1Password comincia con op://, per gli altri non può cominciare con un trattino.");
    }
    now = draft;
    paint();
  }
  const loaded = !id ? Promise.resolve() : (async () => {
    const saved = await invoke<Reference | null>("reference_get", { id });
    if (!saved) return;
    now = saved;
    first = JSON.stringify(now);
    paint();
    const all = await invoke<{ id: string; name: string }[]>("managers_list");
    names = Object.fromEntries(all.map((m) => [m.id, m.name]));
    paint();
  })().catch(fail);
  first = JSON.stringify(now);
  paint();
  const dirty = () => JSON.stringify(now) !== first;
  return {
    el, loaded, dirty,
    /** La password la dà il gestore: il suo campo resta spento, anche dopo `show`. */
    given: () => !!now.item,
    /** Dopo aver salvato la connessione, che può avere un id nuovo. */
    async save(to: string) {
      if (!dirty()) return;
      const clean = await invoke<boolean>("reference_set", { id: to, reference: now.manager ? now : null });
      first = JSON.stringify(now);
      if (!clean) toast(tr("La password salvata prima non si è potuta togliere dal portachiavi."), true);
    },
  };
}

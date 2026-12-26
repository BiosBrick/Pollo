// Modifica sicura: il ritorno si programma sul server prima di cambiare qualcosa, e si
// annulla solo da una connessione nuova. Il progetto è in docs/modifica-sicura.md.
import { Channel, invoke } from "@tauri-apps/api/core";
import { sure } from "./admin";
import { explain, label, uid, type Session } from "./api";
import { engine, tr } from "./i18n";
import { risks } from "./risks";
import { diff, diffRows } from "./story";
import { otherConns } from "./terminal";
import { confirm, fail, h, helpButton, icon } from "./ui";

interface Text { text: string; mark: string; encoding: string }
export interface End { state: "kept" | "back" | "broken" | "unknown"; why: string; out: string }
export type What = "ssh" | "sudo" | "nginx" | "firewall" | "network";

/** Che cosa dire alla fine. `minutes`: quanto prima torna tutto da solo. */
export function ending(e: End, minutes: number): { good: boolean; title: string; text: string } {
  const why = e.why && `${engine(e.why)}.`;
  if (e.state === "kept") return { good: true, title: tr("Fatto: la modifica resta"), text: tr("Una connessione nuova è entrata e ha annullato il ritorno. Sul server non è rimasto nulla di temporaneo.") };
  if (e.state === "back") return { good: false, title: tr("È tornato tutto com'era"), text: why };
  if (e.state === "broken") return { good: false, title: tr("Il ripristino non è riuscito del tutto"), text: `${why} ${tr("Controlla il server prima di chiudere le connessioni aperte.")}` };
  return { good: false, title: tr("Non so com'è finita"), text: `${why} ${tr`Controlla il server. Se il ritorno è ancora programmato lì, entro ${minutes} minuti dall'inizio rimette tutto com'era.`}` };
}

/** Cosa manca per poter partire. */
export function missing(what: What, text: string, before: string, port: string): string | null {
  if (what === "firewall" || what === "network") return text.trim() ? null : tr("Scrivi almeno un comando");
  if (text === before) return tr("Non hai ancora cambiato nulla");
  return what === "ssh" && !(/^\d+$/.test(port) && +port > 0 && +port < 65536) ? tr("La porta va da 1 a 65535") : null;
}

export async function openSafe(s: Session, connId: string): Promise<void> {
  // Prima di far scrivere qualcosa: qui si può davvero tornare indietro?
  await invoke("safe_check", { connId });
  const KINDS: Record<What, string> = { ssh: tr("Accesso SSH"), firewall: "Firewall", network: tr("Rete"), sudo: "sudo", nginx: "nginx" };
  const what = h("select", { "aria-label": tr("Che cosa vuoi cambiare") }, ...Object.entries(KINDS).map(([v, t]) => h("option", { value: v }, t)));
  const path = h("select", { "aria-label": "File" });
  const text = h("textarea", { className: "grow", spellcheck: false, "aria-label": tr("Testo del file o comandi") });
  const port = h("input", { type: "number", min: "1", max: "65535", value: String(s.port), "aria-label": tr("Porta da provare") });
  const portRow = h("label", { className: "inline" }, tr("Porta da provare"), port);
  const time = h("select", { "aria-label": tr("Tempo per confermare") }, ...["2", "5", "10"].map((m) => h("option", { value: m }, tr`${m} minuti`)));
  const note = h("p", { className: "summary" });
  const status = h("p", { role: "status", className: "summary" });
  const steps = h("ol", { className: "safe-steps", tabIndex: -1 });
  const back = h("button", { type: "button", onclick: () => { edit(); text.focus(); } }, tr("Indietro"));
  const close = h("button", { type: "button", onclick: () => void leave() }, tr("Chiudi"));
  const next = h("button", { type: "button", className: "primary" });
  const body = h("div", { className: "safe-body grow" });
  const w = h("dialog", { className: "compare safe" }, h("h2", {}, tr("Modifica sicura")), body, status, h("menu", {}, back, close, next));
  let first: Text | null = null;
  let loaded = "";
  let turn = 0;
  let busy = false;
  const kind = () => what.value as What;
  const byFile = () => kind() !== "firewall" && kind() !== "network";
  const dirty = () => text.value !== (first?.text ?? "");
  const lose = async () => !dirty() || confirm(tr("Abbandonare la modifica?"), tr("Il testo che hai scritto va perso."), tr("Abbandona"));
  const leave = async () => { if (!busy && (await lose())) w.close(); };

  async function open(list: boolean) {
    const mine = ++turn;
    const [k, was] = [kind(), path.value];
    first = null;
    text.value = "";
    text.disabled = next.disabled = byFile();
    path.hidden = !byFile();
    portRow.hidden = k !== "ssh";
    status.textContent = byFile() ? tr("Lettura in corso…") : "";
    note.textContent = byFile()
      ? tr("Il file si controlla con il programma a cui serve, poi il servizio si ricarica.")
      : tr("Un comando per riga, eseguiti da amministratore dal primo all'ultimo. Al primo errore ci si ferma e torna tutto com'era.");
    text.placeholder = k === "firewall" ? "ufw allow 443/tcp" : k === "network" ? "ip route replace …" : "";
    loaded = k;
    if (!byFile()) return text.focus();
    try {
      if (list) {
        const names = await invoke<string[]>("safe_files", { connId, what: k });
        if (mine !== turn) return;
        path.replaceChildren(...names.map((n) => h("option", { value: n }, n)));
        if (!names.length) return void (status.textContent = tr("Su questo server non c'è nessun file di questo tipo."));
      } else path.value = was;
      const t = await invoke<Text>("admin_read_text", { connId, path: path.value });
      if (mine !== turn) return;
      first = t;
      // Il campo di testo tiene solo \n: il confronto e il salvataggio partono da lì.
      text.value = t.text;
      if (text.value !== t.text) return void (status.textContent = tr("Questo file ha righe in formato Windows: modificalo dal gestore file."));
      text.disabled = next.disabled = false;
      status.textContent = "";
    } catch (e) {
      if (mine === turn) status.textContent = explain(e);
    }
  }
  let shownPath = "";
  what.onchange = async () => {
    const to = what.value;
    what.value = loaded;
    if (!(await lose())) return;
    what.value = to;
    await open(true);
    shownPath = path.value;
  };
  path.onchange = async () => {
    const to = path.value;
    path.value = shownPath;
    if (!(await lose())) return;
    path.value = shownPath = to;
    await open(false);
  };

  /** Primo passo: scegliere e scrivere. */
  function edit() {
    body.replaceChildren(
      h("p", {}, tr("Prima si programma il ritorno sul server, poi si applica. Resta solo se una connessione nuova riesce a entrare; altrimenti torna tutto com'era, anche se l'app si chiude.")),
      h("div", { className: "actions" }, what, path, portRow, h("label", { className: "inline" }, tr("Se non confermo, torna dopo"), time)), note, text);
    back.hidden = true;
    close.hidden = next.hidden = false;
    next.textContent = tr("Rivedi");
    next.onclick = () => {
      const bad = missing(kind(), text.value, first?.text ?? "", port.value);
      if (bad) return void (status.textContent = bad);
      status.textContent = "";
      check();
    };
  }

  /** Secondo passo: vedere per intero che cosa cambia. */
  function check() {
    const lines = byFile() ? diff(first!.text.split("\n"), text.value.split("\n")) : null;
    const danger = byFile() ? [] : risks(text.value);
    body.replaceChildren(
      h("h3", {}, byFile() ? path.value : tr("Comandi da eseguire come amministratore")),
      h("div", { className: "lines", tabIndex: 0, role: "region", "aria-label": tr("Che cosa cambia") }, ...(lines ? diffRows(lines) : text.value.split("\n").map((l) => h("div", {}, l || " ")))),
      ...danger.map((d) => h("p", { className: "danger" }, icon("warn"), d)),
      h("p", { className: "summary" }, tr`Su ${label(s)}. Il ritorno scatta dopo ${time.value} minuti.`),
      h("p", { className: "summary" }, tr("Se il server si riavvia prima della conferma, il ritorno si perde: non riavviarlo.")));
    back.hidden = close.hidden = next.hidden = false;
    next.textContent = tr("Applica con il ritorno");
    next.onclick = () => void sure(s, tr("La modifica può interrompere il servizio per qualche istante. Continuare?")).then((ok) => { if (ok) return run(); }).catch(fail);
    next.focus();
  }

  async function run() {
    if (busy) return;
    busy = true;
    const runId = uid();
    const minutes = +time.value;
    const NAMES: Record<string, string> = { arm: tr("Copio lo stato di adesso e programmo il ritorno"), apply: tr("Applico la modifica"), prove: tr("Provo a entrare con una connessione nuova"), keep: tr("Annullo il ritorno"), back: tr("Rimetto tutto com'era") };
    const rows = new Map(Object.entries(NAMES).map(([k, t]) => [k, h("li", { hidden: k === "back" }, t)]));
    steps.replaceChildren(...rows.values());
    const clock = h("p", { className: "clock" });
    body.replaceChildren(steps, clock);
    back.hidden = close.hidden = next.hidden = true;
    // Il pulsante premuto non c'è più: la tastiera segue i passi.
    steps.focus();
    let until = 0;
    const timer = setInterval(() => {
      const left = Math.max(0, Math.round((until - Date.now()) / 1000));
      clock.textContent = until ? tr`Il server torna com'era da solo tra ${`${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`}` : "";
    }, 250);
    const onStep = new Channel<{ what: string; left: number | null }>();
    onStep.onmessage = (x) => {
      if (x.left !== null) until = Date.now() + x.left * 1000;
      let past = true;
      for (const [k, li] of rows) {
        if (k === x.what) { past = false; li.hidden = false; li.setAttribute("aria-current", "step"); }
        else { li.removeAttribute("aria-current"); if (past && x.what !== "back") li.className = "done"; }
      }
      if (status.textContent !== NAMES[x.what]) status.textContent = NAMES[x.what];
    };
    const change = byFile() ? { kind: "file", what: kind(), path: path.value, text: text.value, encoding: first!.encoding, base: first!.mark } : { kind: "commands", what: kind(), text: text.value };
    otherConns.add(runId);
    try {
      const e = await invoke<End>("safe_run", { connId, runId, session: kind() === "ssh" ? { ...s, port: +port.value } : s, change, seconds: minutes * 60, onStep });
      const said = ending(e, minutes);
      body.replaceChildren(h("div", {}, h("h3", { className: said.good ? "good" : "bad" }, said.title), h("p", {}, said.text), said.good && kind() === "ssh" && +port.value !== s.port && h("p", {}, tr`Ora si entra dalla porta ${port.value}: cambiala anche nella connessione salvata.`), e.out && h("pre", {}, e.out)));
      status.textContent = said.title;
      // Finita bene, non c'è più nulla da perdere chiudendo.
      if (said.good) { first = { text: text.value, mark: "", encoding: "" }; back.hidden = true; } else back.hidden = e.state !== "back";
    } catch (e) {
      body.replaceChildren(h("h3", { className: "bad" }, tr("Non ho applicato la modifica")), h("p", {}, explain(e)), helpButton(explain(e)) ?? "");
      status.textContent = "";
      back.hidden = false;
    } finally {
      clearInterval(timer);
      otherConns.delete(runId);
      dispatchEvent(new CustomEvent("conn-ended", { detail: runId }));
      busy = false;
      close.hidden = false;
      close.focus();
    }
  }

  w.oncancel = (e) => { e.preventDefault(); void leave(); };
  w.onclose = () => { turn++; w.remove(); };
  document.body.append(w);
  edit();
  w.showModal();
  await open(true);
  shownPath = path.value;
}

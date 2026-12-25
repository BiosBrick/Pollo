// Spiega un errore: il testo selezionato, oppure l'ultimo comando non riuscito.
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { ai, ask, unfit, useModel } from "./ai";
import { bytes } from "./api";
import { accept, clean, prompt, SCHEMA, type Explained, type Raw, type Trouble } from "./causes";
import { openSettings } from "./preferences";
import type { Step } from "./story";
import { outcome } from "./tape";
import type { Pane } from "./terminal";
import { fail, h, icon, iconButton, toast } from "./ui";
import { tr } from "./i18n";

/** Che cosa spiegare, in ordine: il comando scelto, la selezione, l'ultimo non riuscito, l'ultimo dato. */
function trouble(pane: Pane, step?: Step): Trouble | null {
  if (!step && pane.term.hasSelection()) return { cmd: "", out: pane.term.getSelection().split("\n") };
  const steps = pane.memory.steps;
  const s = step ?? [...steps].reverse().find((x) => x.code) ?? steps[steps.length - 1];
  const out = s && pane.memory.output(s);
  return s && out ? { cmd: s.exact ?? s.cmd, code: s.code, out } : null;
}

export function openExplain(pane: Pane, step?: Step) {
  if (document.querySelector("dialog[open]")) return;
  const found = trouble(pane, step);
  if (!found || !(found.cmd || found.out.some((l) => l.trim()))) return fail(tr("Seleziona prima nel terminale il testo dell'errore, poi scegli Spiega."));
  const t = clean(found);
  const body = h("div", { className: "answer" });
  let open = true;
  let busy = false;

  const danger = (w: string) => h("p", { className: "danger" }, icon("warn"), w);

  function show(x: Explained) {
    body.replaceChildren(
      h("section", {}, h("h3", {}, tr("Che cosa è successo")), h("p", {}, x.what || tr("Il modello non lo ha capito."))),
      x.causes.length ? h("section", {}, h("h3", {}, tr("Cause probabili")), h("ol", {}, ...x.causes.map((c) => h("li", {}, c)))) : "",
      h("section", {}, h("h3", {}, tr("Per guardare meglio")), ...x.hints.map((c) => h("article", {},
        h("div", { className: "code" }, h("pre", {}, c.cmd), iconButton("copy", tr("Copia il comando"), () => void writeText(c.cmd).then(() => toast(tr("Copiato")), fail))),
        c.why && h("p", {}, c.why), ...c.warnings.map(danger),
        h("button", { type: "button", onclick: () => { d.close(); void pane.put(c.cmd).catch(fail); } }, tr("Scrivi nel terminale")))),
      !x.hints.length && h("p", { className: "empty" }, tr("Nessun comando da proporre.")),
      x.dropped > 0 && h("p", {}, h("small", {}, x.dropped === 1 ? tr("Ho tolto un comando che non superava i controlli.") : tr`Ho tolto ${x.dropped} comandi che non superavano i controlli.`))),
      h("p", {}, h("small", {}, tr("Scritto dall'AI di questo computer: può sbagliare. I comandi vengono solo scritti: li esegui tu con Invio."))));
    body.focus({ preventScroll: true });
  }

  async function start() {
    if (busy) return;
    busy = true;
    const state = h("p", { role: "status" }, tr("Accendo il modello…"));
    body.replaceChildren(h("div", { className: "writing" }, state, h("small", {}, tr("Tutto avviene su questo computer."))));
    // «Riprova» non c'è più: la tastiera resta nella finestra.
    if (!d.contains(document.activeElement)) body.focus({ preventScroll: true });
    try {
      const raw = await useModel(() => ask<Raw>(...prompt(t), SCHEMA, () => { state.textContent = tr("Sto scrivendo la spiegazione…"); }));
      if (open) show(accept(raw, t));
    } catch (e) {
      if (!open) return;
      if (String(e) !== "Interrotto") fail(e);
      const again = h("button", { type: "button", className: "primary", onclick: () => void start() }, tr("Riprova"));
      const at = body.contains(document.activeElement);
      body.replaceChildren(again);
      if (at) again.focus();
    } finally {
      busy = false;
    }
  }

  const where = t.cmd ? h("code", {}, `$ ${t.cmd.slice(0, 600)}`) : "";
  const d: HTMLDialogElement = h("dialog", { className: "explain" },
    h("header", {}, h("h2", {}, tr("Spiega questo errore")), iconButton("close", tr("Chiudi"), () => d.close())),
    where, !!t.code && h("small", { className: "failed" }, outcome(t.code)),
    h("details", {}, h("summary", {}, tr("Testo mandato al modello, con i segreti riconosciuti già coperti")), h("pre", {}, t.out.join("\n") || tr("(nessun output)"))),
    body);
  body.tabIndex = -1;
  const back = document.activeElement as HTMLElement | null;
  d.onclose = () => {
    open = false;
    // Chiudendo si smette anche di occupare memoria.
    if (busy) void invoke("ai_stop").catch(fail);
    d.remove();
    if (back?.isConnected) back.focus();
  };
  document.body.append(d);
  d.showModal();
  if (ai.phase === "ready") return void start();
  body.replaceChildren(h("p", {}, ai.phase === "unsupported" ? unfit()
    : tr("Per le spiegazioni serve il modello AI. Si scarica una volta sola, gira su questo computer e poi funziona anche senza internet.")));
  if (ai.phase !== "unsupported") body.append(h("button", { type: "button", className: "primary with-icon", onclick: () => { d.close(); openSettings("ai"); } }, icon("spark"),
    ai.phase === "absent" ? tr`Scarica il modello AI (${bytes(ai.total)})` : tr("Il modello AI non è ancora pronto")));
}

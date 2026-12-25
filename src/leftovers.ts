// Pagina con i lavori rimasti aperti su un server: si riprendono o si chiudono.
import { explain, label, type Session } from "./api";
import { tr } from "./i18n";
import { endKept, listKept, type Kept } from "./keep";
import { ago } from "./sessions";
import { activate, openExtra, openTab, tabs, type Tab, type View } from "./terminal";
import { confirm, dialog, fail, h, icon, toast } from "./ui";

export const LEFTOVERS = "In esecuzione";
const SHELLS = /^-?(ba|z|da|k|c|tc|fi)?sh$|^(fish|nu|pwsh)$/;

/** Spiega perché un terminale non può continuare da solo. */
export const explainTmux = () => dialog({
  title: tr("Su questo server manca tmux"),
  message: tr("È il programma che tiene vivo il lavoro quando cade la linea. Il terminale funziona lo stesso, ma se la connessione si interrompe si ferma anche ciò che è in esecuzione.\n\nShellhen non installa nulla: se il server è tuo puoi installare il pacchetto \"tmux\", altrimenti chiedilo a chi lo gestisce. Vale dal prossimo terminale che apri."),
  ok: tr("Ho capito"),
});

function page(tab: Tab): View {
  const s = tab.session!;
  const list = h("div", { className: "keys" });
  let turn = 0;
  /** È caduta la linea: la connessione di prima non vale più. */
  let dropped = false;
  const view: View = { el: h("div", { className: "view page" }), live: false, focus: () => void refresh(), lost: () => { dropped = true; view.live = false; tab.changed(); } };
  const nothing = (title: string, text: string) =>
    h("div", { className: "nothing" }, h("span", { className: "badge", "data-tone": "green" }, icon("term")), h("strong", {}, title), h("p", {}, text));
  const button = (text: string, run: () => unknown, className = "") =>
    h("button", { type: "button", className, onclick: () => void (async () => run())().catch(fail) }, text);

  function resume(k: Kept) {
    const here = tabs.find((t) => t.panes.some((p) => p.live && p.keep === k.name));
    if (here) return activate(here);
    openTab(s, "", undefined, k.name);
  }

  async function end(k: Kept) {
    const what = SHELLS.test(k.command) ? tr("Il terminale è fermo al prompt.") : tr`Adesso sta eseguendo: ${k.command}`;
    if (!(await confirm(tr("Chiudere questo lavoro sul server?"), tr`${what} Chiudendolo si interrompe e non si può riprendere.`, tr("Chiudi sul server")))) return;
    await endKept(tab.connId, k.name);
    toast(tr("Chiuso sul server"));
    await refresh();
  }

  const card = (k: Kept) => {
    const idle = SHELLS.test(k.command);
    return h("div", { className: "card", "data-tone": idle ? "blue" : "green" },
      h("span", { className: "badge" }, icon("term")),
      h("div", { className: "grow" }, h("strong", {}, idle ? tr("Terminale fermo al prompt") : k.command),
        h("small", {}, [tr`Aperto ${ago(k.since * 1000)}`, k.attached && tr("in uso in un terminale")].filter(Boolean).join(", "))),
      button(tr("Riprendi"), () => resume(k), "primary"), button(tr("Chiudi sul server…"), () => end(k)));
  };

  async function refresh() {
    const mine = ++turn;
    if (!list.children.length) list.replaceChildren(h("p", { className: "empty" }, tr("Connessione in corso…")));
    try {
      // Lo chiede la persona, che può rispondere alle domande.
      tab.automatic = false;
      await tab.connect(dropped);
      dropped = false;
      const all = await listKept(tab.connId, s);
      if (mine !== turn) return;
      view.live = true;
      list.replaceChildren(...(!all
        ? [nothing(tr("Su questo server manca tmux"), tr("Senza, i terminali si fermano quando cade la linea.")), button(tr("Che cosa vuol dire?"), explainTmux)]
        : all.length ? all.map(card)
        : [nothing(tr("Nessun lavoro in sospeso"), tr("Qui compaiono i terminali che continuano sul server quando chiudi una scheda o cade la linea."))]));
    } catch (e) {
      if (mine !== turn) return;
      view.live = false;
      list.replaceChildren(h("p", { className: "empty" }, explain(e)));
    }
    tab.changed();
  }

  view.el.append(
    h("header", {}, h("div", { className: "grow" }, h("h2", {}, tr`Lavori aperti su ${label(s)}`), h("small", {}, tr("Continuano sul server anche a Shellhen chiuso."))), button(tr("Aggiorna"), refresh)),
    list);
  return view;
}

export const openLeftovers = (s: Session) => openExtra(s, LEFTOVERS, page);

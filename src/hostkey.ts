// La chiave di un server è cambiata: spiega cosa può essere successo e lascia
// decidere con calma. La scelta sicura è sempre quella più a portata di mano.
import type { Prompt } from "./api";
import { dialog, h, helpButton, icon } from "./ui";
import { engine, tr } from "./i18n";

export async function askKeyChange(ask: Prompt["ask"], signal: AbortSignal): Promise<boolean> {
  const { known, new: now, algorithm } = ask.change!;
  // Un desktop di Windows si riconosce dal certificato, che si rinnova da solo.
  const cert = algorithm === "x509";
  const [print, short] = now.split("\nSHA-1: ");
  const wants = await new Promise<boolean>((resolve) => {
    let replace = false;
    const no = h("button", { type: "submit", className: "primary" }, tr("Non connettere"));
    const yes = h("button", { type: "button", onclick: () => { replace = true; d.close(); } }, cert ? tr("Sostituisci il certificato…") : tr("Sostituisci la chiave…"));
    const d = h("dialog", { className: "keychange" },
      h("form", { method: "dialog" },
        h("h2", {}, icon("warn"), engine(ask.title)),
        h("p", {}, cert ? tr("Il certificato è la carta d'identità del server. Quello di oggi non è quello che conosci, quindi la connessione è ferma e non è stata inviata nessuna password.") : tr("La chiave è la carta d'identità del server. Quella di oggi non è quella che conosci, quindi la connessione è ferma e non è stata inviata nessuna password.")),
        h("dl", {},
          ...known.flatMap(([line, print]) => [h("dt", {}, cert ? tr("Impronta conosciuta") : tr`Impronta conosciuta (known_hosts, riga ${line})`), h("dd", {}, print)]),
          h("dt", {}, cert ? tr("Impronta di oggi") : tr`Impronta di oggi (${algorithm})`), h("dd", {}, print),
          short && h("dt", {}, tr("Impronta di oggi, SHA-1")), short && h("dd", {}, short)),
        h("h3", {}, tr("Cosa può essere successo")),
        h("ul", {},
          cert && h("li", {}, tr("Windows ha rinnovato il suo certificato: lo fa da solo, circa ogni sei mesi.")),
          h("li", {}, tr("Il server è stato reinstallato o sostituito.")),
          h("li", {}, tr("Questo indirizzo ora appartiene a un altro computer.")),
          h("li", {}, tr("Qualcuno si è messo in mezzo per leggere quello che scrivi."))),
        h("h3", {}, tr("Cosa controllare")),
        h("p", {}, cert ? tr("Chiedi a chi gestisce il server di leggerti l'impronta SHA-1 del certificato nuovo: su Windows è nei certificati del computer, in Desktop remoto. Usa il telefono o un altro mezzo, non questa connessione. Se nessuno sa nulla, non connetterti.") : tr("Chiedi a chi gestisce il server se la chiave è cambiata e fatti leggere l'impronta nuova. Usa il telefono o un altro mezzo, non questa connessione. Se nessuno sa nulla, non connetterti.")),
        h("menu", {}, helpButton(engine(ask.title)), yes, no)));
    const stop = () => d.close();
    signal.addEventListener("abort", stop);
    d.onclose = () => { signal.removeEventListener("abort", stop); d.remove(); resolve(replace && !signal.aborted); };
    document.body.append(d);
    d.showModal();
    no.focus();
  });
  if (!wants) return false;
  const sure = await dialog({
    title: cert ? tr("Sostituire il certificato conosciuto?") : tr("Sostituire la chiave conosciuta?"),
    message: `${tr("Da ora ti fiderai del server con questa impronta:")}\n${now}${cert ? "" : `\n\n${tr("Cambia solo la voce di questo server. Prima viene conservata una copia di known_hosts, nella stessa cartella.")}`}`,
    fields: [{ name: "ok", type: "checkbox", required: true, label: tr("Ho confrontato l'impronta con chi gestisce il server") }],
    ok: tr("Sostituisci e connetti"), cancel: tr("Non connettere"), danger: true, signal,
  });
  return sure !== null;
}

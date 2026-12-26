// Dagli errori alla loro pagina d'aiuto. L'elenco è in docs/guide/errori.json, con i testi italiani.
import errors from "../docs/guide/errori.json";
import { engine, tr } from "./i18n";

interface Known {
  page: string;
  /** Messaggi dell'app, come scritti nel codice; {0} è una parte variabile. */
  texts: string[];
  /** Pezzi di messaggi del sistema o del server, in inglese. */
  causes: string[];
}

let rules: [RegExp, string][] | undefined;
const pattern = (text: string) => text.replace(/[.*+?^$()|[\]\\{}]/g, "\\$&").replace(/\\\{\d\\\}|\0/g, "[\\s\\S]*?");

/** La pagina che spiega un messaggio già tradotto; vale la prima voce dell'elenco. */
export function helpFor(text: string): string | null {
  rules ??= (errors as Known[]).map(({ page, texts, causes }) => {
    // Il motore manda i messaggi già composti: un segno sta al posto dei valori.
    const shown = texts.flatMap((t) => [t, tr(t), engine(t.replace(/\{\d\}/g, "\0"))]);
    return [new RegExp([...new Set(shown), ...causes].map(pattern).join("|"), "i"), page];
  });
  return rules.find(([r]) => r.test(text))?.[1] ?? null;
}

/** Apre l'aiuto. Passa da un evento perché chi mostra gli errori non dipenda dalla pagina. */
export const askHelp = (page = "") => dispatchEvent(new CustomEvent("help", { detail: page }));

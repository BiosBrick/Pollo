// L'italiano è già nel codice: qui stanno solo le forme per una cosa sola,
// dove il testo è scritto al plurale. Le altre lingue partono da src/en.ts.
import type { Language } from "../translate";

export const NAME = "Italiano";
export const UI: Language["UI"] = {
  // Nel menu di macOS "Ripristina" è il contrario di "Annulla"; altrove riporta ai valori iniziali.
  "Ripristina azione": "Ripristina",
};
export const ENGINE: Language["ENGINE"] = {};
export const PLURALS: Language["PLURALS"] = {
  "{0} elementi": { one: "{0} elemento" },
  "{0} selezionati, {1}": { one: "{0} selezionato, {1}" },
  "{0} selezionate": { one: "{0} selezionata" },
  "Sposta {0} connessioni": { one: "Sposta {0} connessione" },
  " {0} elementi saltati (link o file speciali).": { one: " {0} elemento saltato (link o file speciale)." },
  "e altri {0}": { one: "e un altro" },
  "Ultimi {0} minuti": { one: "Ultimo minuto" },
  "Nessuna risposta da {0} secondi": { one: "Nessuna risposta da {0} secondo" },
  "{0} differenze": { one: "{0} differenza" },
  "{0} comandi da tenere su {1}": { one: "{0} comando da tenere su {1}" },
  "{0} comandi spiegati su {1}": { one: "{0} comando spiegato su {1}" },
  "{0} giorni e {1} h": { one: "{0} giorno e {1} h" },
  "\n\nAttenzione: {0} sono in produzione.": { one: "\n\nAttenzione: {0} è in produzione." },
  "Stai scrivendo in {0} terminali": { one: "Stai scrivendo in {0} terminale" },
  "{0} server finiti su {1}": { one: "{0} server finito su {1}" },
};

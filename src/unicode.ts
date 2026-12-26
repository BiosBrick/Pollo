// Larghezza dei caratteri. L'addon di xterm.js segue Unicode 11: qui si aggiungono
// le emoji uscite dopo e quelle fatte di più caratteri (bandiere, famiglie, colori della pelle).
import type { IUnicodeVersionProvider, Terminal } from "@xterm/xterm";
import { Unicode11Addon } from "@xterm/addon-unicode11";

export const VERSION = "shellhen";

// Che cos'è il carattere precedente, nei bit liberi che xterm.js conserva.
const EMOJI = 1;
const JOINER = 2;
/** Prima metà di una bandiera. */
const FLAG = 4;

const isEmoji = /^\p{Emoji}$/u;
/** Larghe anche da sole. L'elenco è quello del sistema, quindi sempre aggiornato. */
const isWide = /^\p{Emoji_Presentation}$/u;
/** Risposte pronte: sotto questo numero passano quasi tutti i testi. */
const LOW = 0x3300;
const low = new Uint8Array(LOW);
for (let c = 0x23; c < LOW; c++) if (isEmoji.test(String.fromCharCode(c))) low[c] = 1;

const pack = (kind: number, width: number, join: boolean) => (kind << 3) | (width << 1) | +join;

/** `base`: le larghezze di Unicode 11. */
export function widths(base: IUnicodeVersionProvider): IUnicodeVersionProvider {
  const wcwidth = (c: number) => {
    const w = base.wcwidth(c);
    return w === 1 && c >= 0x1f300 && c < 0x20000 && isWide.test(String.fromCodePoint(c)) ? 2 : w;
  };
  return {
    version: VERSION,
    wcwidth,
    charProperties(c, before) {
      const kind = before >> 3;
      const old = (before >> 1) & 3;
      if (c < 0x300) return pack(low[c] ? EMOJI : 0, base.wcwidth(c), false);
      if (c === 0x200d) return pack(kind & EMOJI ? EMOJI | JOINER : 0, old, old > 0);
      // Chiede la versione a colori: ❤ diventa ❤️, larga il doppio.
      if (c === 0xfe0f) return pack(kind & EMOJI, kind & EMOJI ? 2 : old, old > 0);
      if (c >= 0x1f1e6 && c <= 0x1f1ff) return kind & FLAG ? pack(0, 2, true) : pack(FLAG, 1, false);
      const skin = c >= 0x1f3fb && c <= 0x1f3ff;
      const emoji = c < LOW ? !!low[c] : c >= 0x1f000 && c < 0x20000 && isEmoji.test(String.fromCodePoint(c));
      if (emoji && old && (kind & JOINER || (skin && kind & EMOJI))) return pack(EMOJI, 2, true);
      const w = wcwidth(c);
      if (!w && old) return pack(kind & EMOJI, old, true);
      return pack(emoji ? EMOJI : 0, w, false);
    },
  };
}

export function useWidths(term: Terminal) {
  // L'addon registra la propria tabella in un terminale: qui la si prende per completarla.
  let base: IUnicodeVersionProvider | undefined;
  new Unicode11Addon().activate({ unicode: { register: (p: IUnicodeVersionProvider) => { base = p; } } } as unknown as Terminal);
  if (!base) return;
  term.unicode.register(widths(base));
  term.unicode.activeVersion = VERSION;
}

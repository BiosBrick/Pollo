// La tastiera di un desktop Windows. Il server conosce posizioni di tasti, non lettere:
// chi ha una tastiera italiana e un server americano scriverebbe "[" al posto di "è".
// Perciò i caratteri viaggiano come caratteri, e i tasti restano per comandi e scorciatoie.

export type Gesture =
  | { key: [code: number, down: boolean] } | { text: string } | { move: [x: number, y: number] } | { button: [button: number, down: boolean] }
  | { wheel: [vertical: number, horizontal: number] } | { locks: [scroll: boolean, num: boolean, caps: boolean] } | "release";

/** Numero di Windows, lingua. I nomi sono scritti nella propria lingua. */
export const LAYOUTS: [id: string, name: string, lang: string][] = [
  ["00000410", "Italiano", "it"], ["00000409", "English (US)", "en"], ["00000809", "English (UK)", "en-GB"], ["00000407", "Deutsch", "de"], ["00000807", "Deutsch (Schweiz)", "de-CH"],
  ["0000040c", "Français", "fr"], ["0000080c", "Français (Belgique)", "fr-BE"], ["0000100c", "Français (Suisse)", "fr-CH"], ["00001009", "Français (Canada)", "fr-CA"],
  ["0000040a", "Español", "es"], ["0000080a", "Español (LatAm)", "es-419"], ["00000816", "Português", "pt"], ["00000416", "Português (Brasil)", "pt-BR"],
  ["00000413", "Nederlands", "nl"], ["0000041d", "Svenska", "sv"], ["00000406", "Dansk", "da"], ["00000414", "Norsk", "nb"], ["0000040b", "Suomi", "fi"],
  ["00000415", "Polski", "pl"], ["00000405", "Čeština", "cs"], ["0000040e", "Magyar", "hu"], ["0000041f", "Türkçe", "tr"], ["00000419", "Русский", "ru"], ["00000411", "日本語", "ja"],
];

/** La disposizione da dichiarare quando la persona non ne ha scelta una. */
export function guess(lang: string): string {
  const by = (l: string) => LAYOUTS.find(([, , x]) => x.toLowerCase() === l)?.[0];
  return by(lang.toLowerCase()) ?? by(lang.toLowerCase().split("-")[0]) ?? "00000409";
}

/** Tasti nell'ordine dei loro numeri, dal primo: codici di Windows, uguali per ogni tastiera. */
const run = (first: number, names: string): [string, number][] => names.split(" ").map((n, i) => [n, first + i]);
const CODES = new Map<string, number>([
  ...run(0x01, "Escape Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0 Minus Equal Backspace Tab KeyQ KeyW KeyE KeyR KeyT KeyY KeyU KeyI KeyO KeyP BracketLeft BracketRight Enter ControlLeft"),
  ...run(0x1e, "KeyA KeyS KeyD KeyF KeyG KeyH KeyJ KeyK KeyL Semicolon Quote Backquote ShiftLeft Backslash KeyZ KeyX KeyC KeyV KeyB KeyN KeyM Comma Period Slash ShiftRight NumpadMultiply AltLeft Space"),
  ...run(0x3b, "F1 F2 F3 F4 F5 F6 F7 F8 F9 F10"),
  ...run(0x46, "ScrollLock Numpad7 Numpad8 Numpad9 NumpadSubtract Numpad4 Numpad5 Numpad6 NumpadAdd Numpad1 Numpad2 Numpad3 Numpad0 NumpadDecimal"),
  ...run(0x56, "IntlBackslash F11 F12"), ["NumpadEqual", 0x59], ...run(0x64, "F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23"), ["F24", 0x76],
  ["KanaMode", 0x70], ["IntlRo", 0x73], ["Convert", 0x79], ["NonConvert", 0x7b], ["IntlYen", 0x7d], ["NumpadComma", 0x7e],
  ["NumpadEnter", 0xe01c], ["ControlRight", 0xe01d], ["NumpadDivide", 0xe035], ["PrintScreen", 0xe037], ["AltRight", 0xe038],
  ...run(0xe047, "Home ArrowUp PageUp"), ["ArrowLeft", 0xe04b], ["ArrowRight", 0xe04d], ...run(0xe04f, "End ArrowDown PageDown Insert Delete"),
  ...run(0xe05b, "MetaLeft MetaRight ContextMenu"),
]);
const MODIFIERS = /^(Control|Shift|Alt|Meta)(Left|Right)$/;

/** Dove sta una lettera sulla tastiera dichiarata: per le scorciatoie conta la lettera, non il posto. */
function letter(key: string, layout: string): number | undefined {
  const k = key.toLowerCase();
  if (!/^[a-z]$/.test(k)) return undefined;
  const swap: Record<string, string> = /^0000(040c|080c)$/.test(layout) ? { a: "KeyQ", q: "KeyA", z: "KeyW", w: "KeyZ", m: "Semicolon" }
    : /^0000(0407|0807|100c|0405|040e)$/.test(layout) ? { y: "KeyZ", z: "KeyY" } : {};
  return CODES.get(swap[k] ?? `Key${k.toUpperCase()}`);
}

type Press = Pick<KeyboardEvent, "code" | "key" | "ctrlKey" | "altKey" | "metaKey" | "isComposing" | "keyCode" | "getModifierState">;

export class Keyboard {
  /** Tasti premuti sul server, con il numero mandato. */
  private held = new Map<string, number>();
  /** Alt premuto e non ancora mandato: se serve solo a scrivere "@" il server non deve vederlo, o aprirebbe i menu. */
  private alt = "";
  private locks = "";
  /** Vero se si può scrivere mandando caratteri. */
  private readonly text: boolean;

  /** `chosen`: la disposizione scelta dalla persona; vuota = si scrive con la tastiera di qui. */
  constructor(private readonly send: (g: Gesture) => void, chosen: string, private readonly layout: string, unicode: boolean, private readonly mac: boolean) {
    this.text = !chosen && unicode;
  }

  private press(code: string, n: number) {
    this.held.set(code, n);
    this.send({ key: [n, true] });
  }

  private lift(code: string) {
    const n = this.held.get(code);
    if (n === undefined) return;
    this.held.delete(code);
    this.send({ key: [n, false] });
  }

  /** Alt serve davvero: prima di un clic, o di un tasto che non scrive. */
  flush() {
    if (this.alt) this.press(this.alt, CODES.get(this.alt)!);
    this.alt = "";
  }

  /** Blocco numeri e maiuscole come sono qui. */
  sync(e: Pick<KeyboardEvent, "getModifierState">) {
    // I Mac non hanno il blocco numeri: il tastierino scrive sempre numeri. Con i caratteri, le maiuscole sono già fatte.
    const now: [boolean, boolean, boolean] = [e.getModifierState("ScrollLock"), this.mac || e.getModifierState("NumLock"), !this.text && e.getModifierState("CapsLock")];
    if (this.locks === now.join()) return;
    this.locks = now.join();
    this.send({ locks: now });
  }

  /** Falso: il tasto non è finito, come un accento o un ideogramma, e deve comporlo la pagina. */
  down(e: Press): boolean {
    const graph = e.getModifierState("AltGraph");
    if (this.text && (e.isComposing || e.keyCode === 229 || e.key === "Dead" || e.key === "Process")) return false;
    this.sync(e);
    if (/^(CapsLock|NumLock|ScrollLock)$/.test(e.code)) return true;
    const writes = [...e.key].length === 1;
    if (this.text && writes && e.key !== " " && !e.metaKey && (graph || (!e.ctrlKey && (!e.altKey || this.mac)))) {
      this.alt = "";
      // AltGr e Opzione hanno già fatto il loro lavoro scegliendo il carattere.
      if (graph || e.altKey) for (const c of ["ControlLeft", "ControlRight", "AltLeft", "AltRight"]) this.lift(c);
      this.send({ text: e.key });
      return true;
    }
    const n = (this.text && letter(e.key, this.layout)) || CODES.get(e.code);
    if (!n) return true;
    if (this.text && /^Alt/.test(e.code) && !this.held.has(e.code)) {
      this.alt = e.code;
      return true;
    }
    this.flush();
    this.press(e.code, n);
    return true;
  }

  up(e: Pick<KeyboardEvent, "code" | "getModifierState">) {
    this.sync(e);
    if (this.alt && this.alt === e.code) this.flush();
    this.lift(e.code);
    // Con ⌘ premuto macOS non dice quando si lasciano gli altri tasti.
    if (this.mac && e.code.startsWith("Meta")) for (const c of [...this.held.keys()]) if (!MODIFIERS.test(c)) this.lift(c);
  }

  /** Testo composto dalla pagina: accenti, ideogrammi, emoji. */
  type(text: string) {
    this.alt = "";
    if (this.text && text) this.send({ text });
  }

  /** La scheda ha perso il fuoco: nessun tasto resta premuto sul server. */
  release() {
    this.held.clear();
    this.alt = this.locks = "";
    this.send("release");
  }
}

/** Mette in fila i gesti senza far aspettare: mentre un invio è in corso, di molti movimenti conta l'ultimo. */
export class Sender {
  private list: Gesture[] = [];
  private busy = false;

  constructor(private readonly post: (list: Gesture[]) => Promise<unknown>) {}

  add(g: Gesture) {
    const last = this.list.at(-1);
    if (typeof g === "object" && "move" in g && typeof last === "object" && "move" in last) this.list.pop();
    this.list.push(g);
    if (!this.busy) void this.run();
  }

  private async run() {
    this.busy = true;
    while (this.list.length) await this.post(this.list.splice(0, 256)).catch(() => {});
    this.busy = false;
  }
}

/** Le zone cambiate dentro un messaggio del motore: vedi `batch` in rdp.rs. */
export function* zones(m: ArrayBuffer): Generator<{ x: number; y: number; w: number; h: number; pixels: Uint8ClampedArray<ArrayBuffer> }> {
  const v = new DataView(m);
  for (let i = 0, at = 3; i < v.getUint16(1, true); i++) {
    const [x, y, w, h] = [0, 2, 4, 6].map((o) => v.getUint16(at + o, true));
    yield { x, y, w, h, pixels: new Uint8ClampedArray(m, at + 8, w * h * 4) };
    at += 8 + w * h * 4;
  }
}

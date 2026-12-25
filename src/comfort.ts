// Abitudini del terminale: tasto Option, campanello e appunti scritti dal server.

/** Lato del tasto Option premuto adesso ("AltLeft", "AltRight"). */
const held = new Set<string>();
for (const type of ["keydown", "keyup"] as const) {
  addEventListener(type, (e) => {
    if (/^Alt(Left|Right)$/.test(e.code)) type === "keydown" ? held.add(e.code) : held.delete(e.code);
    else if (!e.altKey) held.clear();
  }, true);
}
// Passando a un'altra finestra il rilascio del tasto non arriva.
addEventListener("blur", () => held.clear());

export type OptionMeta = "no" | "left" | "right" | "both";
export const optionIsMeta = (mode: OptionMeta, now: Set<string> = held) =>
  mode === "both" || (mode === "left" && now.has("AltLeft")) || (mode === "right" && now.has("AltRight"));

/**
 * Testo che un programma del server chiede di copiare (OSC 52).
 * `null` per tutto il resto: soprattutto "?", con cui il server vorrebbe leggere i tuoi appunti.
 */
export function clipboardText(data: string): string | null {
  const m = /^[^;]*;([A-Za-z\d+/]+={0,2})$/.exec(data);
  if (!m || m[1].length > 1_400_000) return null;
  try {
    return new TextDecoder().decode(Uint8Array.from(atob(m[1]), (c) => c.charCodeAt(0))) || null;
  } catch {
    return null;
  }
}

let audio: AudioContext | null = null;
/** Un suono breve e basso, creato al momento. */
export function beep() {
  audio ??= new AudioContext();
  void audio.resume();
  const [tone, volume, now] = [audio.createOscillator(), audio.createGain(), audio.currentTime];
  tone.frequency.value = 660;
  volume.gain.setValueAtTime(0.12, now);
  volume.gain.exponentialRampToValueAtTime(0.001, now + 0.16);
  tone.connect(volume).connect(audio.destination);
  tone.start(now);
  tone.stop(now + 0.17);
}

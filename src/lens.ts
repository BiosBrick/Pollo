// Modi di guardare ciò che arriva dalla seriale: esadecimale e ora di ogni riga.

const two = (n: number, w = 2) => String(n).padStart(w, "0");
const clock = (t: Date) => `${two(t.getHours())}:${two(t.getMinutes())}:${two(t.getSeconds())}.${two(t.getMilliseconds(), 3)}`;
const dim = (s: string) => `\x1b[2m${s}\x1b[22m`;

export class Lens {
  hex = false;
  time = false;
  /** Byte della riga esadecimale non ancora piena. */
  private row: number[] = [];
  private at = "";
  /** Il prossimo byte apre una riga. */
  private fresh = true;

  get on() {
    return this.hex || this.time;
  }

  /** Da chiamare quando si ricomincia da una riga vuota. */
  reset() {
    this.row = [];
    this.fresh = true;
  }

  feed(data: Uint8Array, now: Date, cols: number): string | Uint8Array {
    if (this.hex) return this.dump(data, now, cols);
    if (!this.time) return data;
    // Si lavora sui byte: un carattere accentato può arrivare in due pezzi.
    const out: number[] = [];
    const stamp = [...new TextEncoder().encode(`${dim(clock(now))} `)];
    for (const b of data) {
      if (this.fresh) out.push(...stamp);
      this.fresh = b === 10;
      out.push(b);
    }
    return new Uint8Array(out);
  }

  private dump(data: Uint8Array, now: Date, cols: number) {
    // Nelle finestre strette otto byte per riga, così la riga non va a capo.
    const width = cols >= (this.time ? 78 : 65) ? 16 : 8;
    let out = "";
    for (const b of data) {
      if (!this.row.length) this.at = this.time ? `${dim(clock(now))} ` : "";
      this.row.push(b);
      if (this.row.length < width) continue;
      out += `${this.line(width)}\r\n`;
      this.row = [];
    }
    return this.row.length ? out + this.line(width) : out;
  }

  /** La riga si ridisegna da capo a ogni arrivo: sempre lo stesso posto. */
  private line(width: number) {
    const hex = this.row.map((b) => b.toString(16).padStart(2, "0")).join(" ").padEnd(width * 3);
    return `\r${this.at}${hex} ${this.row.map((b) => (b > 31 && b < 127 ? String.fromCharCode(b) : "·")).join("")}`;
  }
}

// Scelta di server per Flotta e log. Un'etichetta accesa vale per tutti quelli che
// ce l'hanno, anche per chi la riceve dopo: il gruppo è sempre aggiornato.
import type { Session } from "./api";

export class Picks {
  tags = new Set<string>();
  /** Scelti a mano, e tolti a mano da un'etichetta accesa. */
  private ids = new Set<string>();
  private out = new Set<string>();

  has(s: Session) {
    return this.ids.has(s.id) || (!this.out.has(s.id) && s.tags.some((t) => this.tags.has(t)));
  }

  set(list: Session[], on: boolean) {
    for (const s of list) {
      (on ? this.ids : this.out).add(s.id);
      (on ? this.out : this.ids).delete(s.id);
    }
  }

  /** Accendendo un'etichetta si prendono proprio tutti; spegnendola se ne vanno. */
  tag(name: string, all: Session[]) {
    const mine = all.filter((s) => s.tags.includes(name));
    if (this.tags.delete(name)) for (const s of mine) this.ids.delete(s.id);
    else {
      this.tags.add(name);
      for (const s of mine) this.out.delete(s.id);
    }
  }

  only(ids: Iterable<string>) {
    this.tags.clear();
    this.out.clear();
    this.ids = new Set(ids);
  }

  /** Quelli scelti nel catalogo di adesso; un'etichetta che non c'è più si dimentica. */
  from(all: Session[]) {
    for (const t of this.tags) if (!all.some((s) => s.tags.includes(t))) this.tags.delete(t);
    return all.filter((s) => this.has(s));
  }
}

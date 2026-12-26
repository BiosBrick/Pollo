// Desktop remoto di Windows dentro una scheda. Il motore parla con il server e manda
// solo le zone dello schermo che cambiano; qui si disegnano e si raccolgono i gesti.
import { Channel, invoke } from "@tauri-apps/api/core";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { address, isMac, uid } from "./api";
import { jumpOf } from "./defaults";
import { guess, Keyboard, Sender, zones, type Gesture } from "./rdp-keys";
import type { Tab, View } from "./terminal";
import { fail, h, toast } from "./ui";
import { engine, tr } from "./i18n";

type Message = ArrayBuffer | { size?: [number, number]; ready?: boolean; cursor?: string; clip?: string; note?: string; exit?: string };

/** `outside`: apre lo stesso desktop con il programma del sistema. */
export function rdpTab(tab: Tab, outside: () => Promise<void>): View {
  const s = tab.session!;
  const canvas = h("canvas", { width: 1, height: 1 });
  // Un campo di testo invisibile riceve i tasti: così accenti e ideogrammi si compongono come altrove.
  const input = h("textarea", { className: "rdp-keys", spellcheck: false, autocapitalize: "off", "aria-label": tr`Tastiera e mouse di ${address(s)}` });
  const screen = h("div", { className: "screen rdp" }, canvas, input);
  const paint = canvas.getContext("2d", { alpha: false })!;
  const status = h("span", { className: "grow", role: "status" }, "");
  const button = (text: string, run: () => unknown) =>
    h("button", { type: "button", onclick: () => void Promise.resolve(run()).catch(fail) }, text);
  let id = "";
  let disposed = false;

  const post = (action: unknown) => (id ? invoke("rdp_do", { id, action }) : Promise.resolve());
  const sender = new Sender((list) => post({ input: list }));
  const send = (g: Gesture) => { if (view.live) sender.add(g); };
  const layout = s.keyboard || guess(navigator.language);
  let keys = new Keyboard(send, s.keyboard, layout, true, isMac);

  const give = button(tr("Invia appunti"), async () => { await post({ give: await readText() }); input.focus(); });
  const take = button(tr("Copia dal server"), async () => { await post("take"); input.focus(); });
  const cad = button(tr("Ctrl+Alt+Canc"), () => {
    for (const down of [true, false]) for (const k of [0x1d, 0x38, 0xe053]) send({ key: [k, down] });
    input.focus();
  });
  const again = button(tr("Riconnetti"), () => connect());
  const other = button(tr("Apri con il programma del sistema"), () => outside());
  const el = h("div", { className: "view" }, h("header", { className: "tall" }, status, give, take, cad, other, again), screen);

  const set = (live: boolean, text: string, over = !live) => {
    view.live = live;
    status.textContent = text;
    for (const b of [give, take, cad]) b.hidden = !live;
    again.hidden = other.hidden = !over;
    screen.classList.toggle("off", !live);
    tab.changed();
  };

  const size = (): [number, number] => [Math.round(screen.clientWidth), Math.round(screen.clientHeight)];

  function receive(m: Message) {
    if (m instanceof ArrayBuffer) {
      // Il motore ne manda altri solo dopo questa conferma: vale anche per ciò che non si riesce a disegnare.
      try {
        if (new Uint8Array(m, 0, 1)[0] === 1) for (const z of zones(m)) paint.putImageData(new ImageData(z.pixels, z.w, z.h), z.x, z.y);
        else pointer(m);
      } finally { void post("shown"); }
      return;
    }
    if (m.size) [canvas.width, canvas.height] = m.size;
    if (m.ready !== undefined) {
      keys = new Keyboard(send, s.keyboard, layout, m.ready, isMac);
      set(true, tr`Connesso a ${address(s)}`);
      // La scheda può avere cambiato misura mentre si entrava.
      resized();
      // Chi intanto scrive altrove non perde il fuoco.
      if (el.checkVisibility() && (document.activeElement === document.body || el.contains(document.activeElement))) input.focus();
    }
    if (m.cursor) { canvas.style.cursor = m.cursor; void post("shown"); }
    if (m.clip !== undefined) void writeText(m.clip).then(() => toast(tr("Copiato")), fail);
    if (m.note) toast(engine(m.note));
    if (m.exit !== undefined) {
      close();
      set(false, engine(m.exit));
    }
  }

  /** La freccia la disegna il sistema: resta svelta anche con una linea lenta. */
  function pointer(m: ArrayBuffer) {
    const v = new DataView(m);
    const [w, height, x, y] = [1, 3, 5, 7].map((o) => v.getUint16(o, true));
    // I browser rifiutano frecce più grandi.
    if (!w || !height || w > 128 || height > 128) return void (canvas.style.cursor = "default");
    const c = h("canvas", { width: w, height });
    c.getContext("2d")!.putImageData(new ImageData(new Uint8ClampedArray(m, 9, w * height * 4), w, height), 0, 0);
    canvas.style.cursor = `url(${c.toDataURL()}) ${Math.min(x, w - 1)} ${Math.min(y, height - 1)}, default`;
  }

  function close() {
    if (id) void invoke("rdp_close", { id });
    id = "";
  }

  async function connect() {
    close();
    set(false, tr("Connessione in corso…"), false);
    const mine = (id = uid());
    try {
      await tab.connect(tab.connected && !!jumpOf(s));
      if (disposed || id !== mine) return;
      const ch = new Channel<Message>();
      ch.onmessage = (m) => { if (id === mine) receive(m); };
      const [w, height] = size();
      await invoke("rdp_connect", { connId: tab.connId, id: mine, session: s, size: [w || 1280, height || 800], layout: parseInt(layout, 16), onOutput: ch });
      // Chiusa mentre si apriva.
      if (id !== mine) void invoke("rdp_close", { id: mine });
    } catch (e) {
      if (disposed || id !== mine) return;
      close();
      set(false, engine(e));
    }
  }

  // ---- tastiera ----
  input.onkeydown = (e) => {
    if (keys.down(e)) e.preventDefault();
  };
  input.onkeyup = (e) => { keys.up(e); e.preventDefault(); };
  const composed = () => { keys.type(input.value); input.value = ""; };
  input.oninput = (e) => { if (!(e as InputEvent).isComposing) composed(); };
  input.addEventListener("compositionend", composed);
  // Gli appunti passano solo dai pulsanti.
  input.onpaste = (e) => e.preventDefault();
  input.onblur = () => { input.value = ""; keys.release(); };

  // ---- mouse ----
  const at = (e: MouseEvent): Gesture => {
    const r = canvas.getBoundingClientRect();
    const on = (v: number, from: number, long: number, dots: number) => Math.max(0, Math.min(dots - 1, Math.floor(((v - from) * dots) / long)));
    return { move: [on(e.clientX, r.left, r.width, canvas.width), on(e.clientY, r.top, r.height, canvas.height)] };
  };
  canvas.onpointermove = (e) => send(at(e));
  canvas.onpointerdown = (e) => { input.focus(); canvas.setPointerCapture(e.pointerId); };
  // Con un secondo pulsante il browser non manda un altro pointerdown.
  canvas.onmousedown = (e) => { e.preventDefault(); keys.flush(); send(at(e)); send({ button: [e.button, true] }); };
  canvas.onmouseup = (e) => { e.preventDefault(); send(at(e)); send({ button: [e.button, false] }); };
  canvas.oncontextmenu = (e) => e.preventDefault();
  let [rollY, rollX] = [0, 0];
  canvas.addEventListener("wheel", (e) => {
    e.preventDefault();
    // Uno scatto di rotella vale 120 per Windows, e qui 100 punti o 3 righe.
    const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? 120 : 1.2;
    rollY -= e.deltaY * unit;
    rollX += e.deltaX * unit;
    const cut = (v: number) => Math.max(-240, Math.min(240, Math.trunc(v)));
    const [y, x] = [cut(rollY), cut(rollX)];
    if (!y && !x) return;
    [rollY, rollX] = [rollY - Math.trunc(rollY), rollX - Math.trunc(rollX)];
    send({ wheel: [y, x] });
  }, { passive: false });

  function resized() {
    const [w, height] = size();
    if (view.live && w && height) void post({ size: [w, height] });
  }
  const watch = new ResizeObserver(resized);
  watch.observe(screen);

  const view: View = {
    el,
    live: false,
    start: () => void connect(),
    focus: () => input.focus(),
    dispose: () => { disposed = true; watch.disconnect(); close(); },
  };
  set(false, "", false);
  return view;
}

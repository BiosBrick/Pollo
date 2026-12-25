// Posizione della finestra: all'avvio torna dov'era, o su uno schermo visibile se quello non c'è più.
import { availableMonitors, getCurrentWindow } from "@tauri-apps/api/window";
import { LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize } from "@tauri-apps/api/dpi";
import { isMac } from "./api";

export interface Rect { x: number; y: number; w: number; h: number }

/** Dove mettere la finestra; `null` se non c'è uno schermo o i numeri non sono validi. */
export function place(saved: Rect, screens: Rect[]): Rect | null {
  if (![saved?.x, saved?.y, saved?.w, saved?.h].every(Number.isFinite) || !screens.length) return null;
  // Conta la barra del titolo: se ne resta fuori un pezzo troppo piccolo non si può più trascinare.
  const seen = (s: Rect) => Math.min(saved.x + saved.w, s.x + s.w) - Math.max(saved.x, s.x) >= 120 && saved.y >= s.y - 1 && saved.y <= s.y + s.h - 60;
  const home = screens.find(seen);
  const s = home ?? screens[0];
  const [w, h] = [Math.min(saved.w, s.w), Math.min(saved.h, s.h)];
  return home ? { x: saved.x, y: saved.y, w, h } : { x: Math.round(s.x + (s.w - w) / 2), y: Math.round(s.y + (s.h - h) / 2), w, h };
}

/** Su Mac le misure sono in punti, uguali per tutti gli schermi; altrove in pixel. */
const unit = (scale: number) => (isMac ? scale : 1);

export async function restoreWindow() {
  const win = getCurrentWindow();
  try {
    const saved = JSON.parse(localStorage.windowPlace ?? "null");
    const at = saved && place(saved, (await availableMonitors()).map(({ position: p, size: z, scaleFactor }) => {
      const k = unit(scaleFactor);
      return { x: p.x / k, y: p.y / k, w: z.width / k, h: z.height / k };
    }));
    if (at) {
      await win.setPosition(isMac ? new LogicalPosition(at.x, at.y) : new PhysicalPosition(at.x, at.y));
      await win.setSize(isMac ? new LogicalSize(at.w, at.h) : new PhysicalSize(at.w, at.h));
      if (saved.max) await win.maximize();
    }
  } catch (e) {
    // Una finestra al posto sbagliato non deve impedire di lavorare.
    console.warn(e);
  }
  let timer = 0;
  const note = async () => {
    // A tutto schermo o ridotta a icona la posizione non è quella scelta dalla persona.
    if (await win.isFullscreen() || await win.isMinimized()) return;
    if (await win.isMaximized()) {
      const old = JSON.parse(localStorage.windowPlace ?? "null");
      if (old) localStorage.windowPlace = JSON.stringify({ ...old, max: true });
      return;
    }
    const [p, z, scale] = await Promise.all([win.outerPosition(), win.innerSize(), win.scaleFactor()]);
    const k = unit(scale);
    localStorage.windowPlace = JSON.stringify({ x: p.x / k, y: p.y / k, w: z.width / k, h: z.height / k });
  };
  const soon = () => { clearTimeout(timer); timer = window.setTimeout(() => void note().catch(console.warn), 400); };
  await win.onMoved(soon);
  await win.onResized(soon);
}

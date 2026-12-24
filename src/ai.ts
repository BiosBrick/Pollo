// AI sul computer: stato del modello, scaricamento e domande.
import { Channel, invoke } from "@tauri-apps/api/core";
import { fail } from "./ui";

export interface AiStatus {
  phase: "unsupported" | "absent" | "paused" | "loading" | "checking" | "ready";
  have: number;
  total: number;
}

export let ai: AiStatus = { phase: "unsupported", have: 0, total: 0 };
/** Byte al secondo, misurati sugli ultimi secondi. */
export let speed = 0;
let past: [number, number][] = [];
let timer = 0;

/** Rilegge lo stato e avvisa chi lo mostra; finché c'è un lavoro si ripete. */
export async function refreshAi() {
  clearTimeout(timer);
  ai = await invoke<AiStatus>("ai_status");
  const busy = ai.phase === "loading" || ai.phase === "checking";
  past = ai.phase === "loading" ? [...past, [Date.now(), ai.have] as [number, number]].slice(-12) : [];
  const [a, b] = [past[0], past[past.length - 1]];
  speed = a && b && b[0] > a[0] ? ((b[1] - a[1]) / (b[0] - a[0])) * 1000 : 0;
  dispatchEvent(new Event("ai"));
  if (busy) timer = window.setTimeout(() => void refreshAi().catch(fail), 700);
}

export async function downloadModel() {
  const job = invoke("ai_download");
  setTimeout(() => void refreshAi().catch(fail), 60);
  try {
    await job;
  } finally {
    await refreshAi();
  }
}

export const pauseModel = () => invoke("ai_pause");

export async function deleteModel() {
  await invoke("ai_delete");
  await refreshAi();
}

/** Una domanda con risposta nella forma indicata da `schema`. */
export async function ask<T>(system: string, user: string, schema: object, onText: (all: string) => void = () => {}): Promise<T> {
  const ch = new Channel<string>();
  let all = "";
  ch.onmessage = (t) => onText((all += t));
  const text = await invoke<string>("ai_ask", {
    onText: ch,
    body: {
      stream: true,
      messages: [{ role: "system", content: system }, { role: "user", content: user }],
      temperature: 0.3,
      max_tokens: 5000,
      chat_template_kwargs: { enable_thinking: false },
      response_format: { type: "json_schema", json_schema: { name: "guida", strict: true, schema } },
    },
  });
  return JSON.parse(text) as T;
}

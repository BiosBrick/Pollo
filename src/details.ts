// Come è protetta una connessione aperta, salto per salto.
import { h, icon } from "./ui";
import { locale, tr } from "./i18n";

/** Un certificato: vedi `Signed` in cert.rs. */
interface Signed { id: string; authority: string; names: string[]; until: number | null }

/** Dal motore: vedi `Info` in ssh.rs. */
export interface ConnInfo {
  host: string;
  port: number;
  server: string;
  kex: string;
  cipher: string;
  mac: string;
  hostKey: string;
  fingerprint: string;
  quantum: boolean;
  legacy: boolean;
  weak: string[];
  access: { kind: "none" | "agent" | "key" | "password" | "interactive"; name: string; fingerprint: string; certificate: Signed | null };
  /** Quello del server, se lo firma un'autorità di known_hosts. */
  certificate: Signed | null;
}

/** Come si è entrati, in parole semplici. */
export function access({ kind, name, certificate }: ConnInfo["access"]): string {
  if (kind === "agent") return certificate ? tr`Certificato dell'agent: ${name}` : tr`Chiave dell'agent: ${name}`;
  if (kind === "key") return certificate ? tr`Certificato della chiave ${name}` : tr`Chiave ${name}`;
  return { none: tr("Senza password né chiave"), password: "Password", interactive: tr("Domande del server, come il codice a tempo") }[kind];
}

/** Chi l'ha firmato e fino a quando vale. */
export function signed({ id, authority, names, until }: Signed): string {
  return [
    id && tr`Nome: ${id}`, tr`Firmato da: ${authority}`, names.length && tr`Vale per: ${names.join(", ")}`,
    until === null ? tr("Non scade") : tr`Scade: ${new Date(until * 1000).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" })}`,
  ].filter(Boolean).join("\n");
}

export function openDetails(title: string, hops: ConnInfo[]) {
  const row = (name: string, value: Node | string) => (value ? [h("dt", {}, name), h("dd", {}, value)] : []);
  const d = h("dialog", { className: "keychange conn-details" },
    h("form", { method: "dialog" },
      h("h2", {}, title),
      ...hops.map((i) => h("section", {},
        hops.length > 1 && h("h3", {}, `${i.host}:${i.port}`),
        i.weak.length > 0 && h("p", { className: "weak" }, icon("warn"), tr`Usa metodi deboli: ${i.weak.join(", ")}. Non passarci password o dati importanti su reti che non controlli.`),
        i.legacy && !i.weak.length && h("p", {}, tr("La compatibilità con i dispositivi vecchi è accesa ma non serve: puoi spegnerla.")),
        h("dl", {},
          ...row(tr("Accesso"), access(i.access)),
          ...row(tr("Impronta della tua chiave"), i.access.fingerprint),
          ...row(tr("Il tuo certificato"), i.access.certificate ? signed(i.access.certificate) : ""),
          ...row(tr("Programma del server"), i.server.replace(/^SSH-2\.0-/, "")),
          ...row(tr("Chiave del server"), `${i.hostKey}, ${i.fingerprint}`),
          ...row(tr("Certificato del server"), i.certificate ? signed(i.certificate) : ""),
          ...row(tr("Scambio di chiavi"), i.kex),
          ...row(tr("Cifratura"), i.cipher),
          ...row(tr("Controllo d'integrità"), i.mac),
          ...row(tr("Futuri computer quantistici"), i.quantum
            ? tr("Protetta: chi registra oggi il traffico non potrà leggerlo domani.")
            : tr("Non protetta: chi registra oggi il traffico potrebbe leggerlo tra molti anni. Serve un server più recente."))))),
      h("menu", {}, h("button", { type: "submit", className: "primary" }, tr("Chiudi")))));
  d.onclose = () => d.remove();
  document.body.append(d);
  d.showModal();
}

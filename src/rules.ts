// Le regole del controllo di un server: che cosa non va, perché conta e che cosa si può fare.
//
// Per aggiungerne una: scegli i dati da un comando di `src-tauri/src/checkup.rs`, aggiungi un
// elemento a RULES e la sua prova in `scripts/prove-controllo.mjs`. Una regola legge e basta:
// non parla con il server, e ciò che non riesce a sapere lo dice con `gap`.
import { quote } from "./folder";
import { locale, tr } from "./i18n";

/** Un comando dato al server e ciò che ha risposto. */
export interface Answer {
  id: string;
  state: "ok" | "missing" | "denied" | "manual" | "failed";
  data: any;
}

export interface Finding {
  /** Da sistemare, da tenere d'occhio, da sapere. */
  level: "bad" | "warn" | "info";
  /** Che cosa succede. */
  title: string;
  why: string;
  /** Un comando per guardare meglio. */
  look: string;
  /** Come si sistema; il comando c'è quando ne basta uno. */
  fix: string;
  run?: string;
}

/** Ciò che non si è potuto controllare; `hand`: il comando per guardare a mano. */
export interface Gap { what: string; why: string; hand?: string }

type Gaps = (why: string, hand?: string) => void;

export interface Rule {
  /** Il comando da cui arrivano i dati. */
  probe: string;
  title: () => string;
  check(data: any, gap: Gaps, now: number): Finding[];
}

/** Un nome arrivato dal server, da mettere in un comando. */
const arg = (x: string) => (/^[\w@.:/+-]+$/.test(x) && !x.startsWith("-") ? x : quote(x));
const some = (all: string[], n = 6) => all.slice(0, n).join(", ") + (all.length > n ? "…" : "");
const everyone = (a: string) => /^(\*|0\.0\.0\.0|\[?::\]?)$/.test(a);

export interface Disk { mount: string; percent: number }
const disks: Rule = {
  probe: "disks", title: () => tr("Spazio sui dischi"),
  check: (all: Disk[]) => all.filter((d) => d.percent >= 90).map((d) => ({
    level: d.percent >= 95 ? "bad" : "warn",
    title: tr`Il disco ${d.mount} è pieno al ${d.percent}%`,
    why: tr("Quando un disco si riempie i programmi non riescono più a salvare: siti e database si fermano, e a volte non si riesce nemmeno a entrare."),
    look: `sudo du -xh --max-depth=1 ${arg(d.mount)} | sort -h | tail`,
    fix: tr("Guarda quali cartelle occupano di più e togli ciò che non serve: vecchi log, copie, pacchetti scaricati. Se serve tutto, il disco va ingrandito."),
  })),
};

export interface Services { manager: string; items: { name: string; state: string }[] }
const services: Rule = {
  probe: "services", title: () => tr("Servizi non riusciti"),
  check({ manager, items }: Services, gap) {
    if (manager === "launchd") gap(tr("Su macOS non si capisce quali servizi dovrebbero essere accesi."), "launchctl list");
    else if (manager === "sysv") gap(tr("Questo sistema non distingue un servizio non riuscito da uno spento apposta."), "service --status-all");
    return items.filter((s) => s.state === "failed" && manager !== "launchd").map(({ name }) => {
      const n = arg(name.replace(/\.service$/, ""));
      const [look, run] = manager === "systemd" ? [`systemctl status ${n} --no-pager -l`, `sudo systemctl restart ${n}`]
        : manager === "openrc" ? [`rc-service ${n} status`, `sudo rc-service ${n} restart`] : [`service ${n} status`, `sudo service ${n} restart`];
      return {
        level: "bad", title: tr`Il servizio ${name.replace(/\.service$/, "")} non è riuscito`,
        why: tr("Doveva essere acceso, oppure finire il suo lavoro, e si è fermato con un errore. Ciò che dipende da lui può non funzionare."),
        look, fix: tr("Leggi prima il motivo, poi riavvialo. Se si ferma di nuovo la causa è ancora lì: di solito è nella sua configurazione."), run,
      };
    });
  },
};

const updates: Rule = {
  probe: "updates", title: () => tr("Aggiornamenti in attesa"),
  check(lines: string[], gap) {
    const kind = lines[0];
    if (!["@apt", "@apk", "@pacman"].includes(kind)) throw kind;
    const list = lines.filter((l) => !l.startsWith("@") && !/^(Installed|WARNING)/.test(l));
    const apt = kind === "@apt";
    const names = list.map((l) => l.split(/\s+/)[apt ? 1 : 0]);
    // "Debian-Security:12/stable-security", "Ubuntu:24.04/noble-security"
    const safe = apt ? names.filter((_, i) => /-security\b/i.test(list[i])) : [];
    const refresh = apt ? "sudo apt update" : kind === "@apk" ? "sudo apk update" : "sudo pacman -Sy";
    if (lines.includes("@old")) gap(tr("L'elenco degli aggiornamenti sul server ha più di due settimane: quelli usciti dopo non si vedono."), refresh);
    else if (!apt) gap(tr("Si guarda l'elenco già presente sul server, che non dice quali aggiornamenti riguardano la sicurezza."), kind === "@pacman" ? "checkupdates" : refresh);
    const upgrade = apt ? "sudo apt update && sudo apt upgrade" : kind === "@apk" ? "sudo apk upgrade" : "sudo pacman -Syu";
    const look = apt ? "apt list --upgradable" : kind === "@apk" ? "apk version -l '<'" : "pacman -Qu";
    const fix = tr("Installali in un momento tranquillo, dopo una copia dei dati importanti: alcuni servizi possono riavviarsi.");
    const rest = names.length - safe.length;
    return [
      ...(safe.length ? [{ level: "bad" as const, title: tr`Aggiornamenti di sicurezza da installare: ${safe.length}`, why: `${tr("Chiudono falle già note, che chiunque può provare a usare contro questo server.")} ${some([...new Set(safe)])}`, look, fix, run: upgrade }] : []),
      ...(rest ? [{ level: "info" as const, title: tr`Altri aggiornamenti in attesa: ${rest}`, why: tr("Correggono difetti. Più si aspetta, più aggiornare diventa un passo grande."), look, fix, run: upgrade }] : []),
    ];
  },
};

const restart: Rule = {
  probe: "restart", title: () => tr("Riavvio necessario"),
  check(lines: string[]) {
    const get = (k: string) => lines.find((l) => l.startsWith(`${k} `))?.slice(k.length + 1);
    const [running, installed] = [get("running"), get("installed")];
    if (!running) throw lines;
    const newer = !!installed && installed !== running;
    if (!newer && !lines.includes("required") && !lines.includes("gone")) return [];
    return [{
      level: "warn", title: tr("Il server va riavviato"),
      why: newer ? tr`Il sistema aggiornato è già installato (${installed!}), ma sta ancora girando quello vecchio (${running!}): fino al riavvio le correzioni non valgono.`
        : tr("Un aggiornamento già installato ha effetto solo dopo un riavvio: fino ad allora le correzioni non valgono."),
      look: lines.includes("required") ? "cat /var/run/reboot-required.pkgs" : "uname -r; ls /lib/modules",
      fix: tr("Scegli un momento in cui nessuno usa il server e avvisa chi lo usa. Prima controlla di poterci rientrare in altro modo, per esempio dal pannello del fornitore."), run: "sudo reboot",
    }];
  },
};

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/** "Mar  1 12:00:00 2027 GMT", come lo scrive openssl. */
const expiry = (text: string) => {
  const m = /^(\w{3})\s+(\d+)\s+(\d+):(\d+):(\d+)\s+(\d{4})/.exec(text);
  return m && MONTHS.includes(m[1]) ? Date.UTC(+m[6], MONTHS.indexOf(m[1]), +m[2], +m[3], +m[4], +m[5]) : null;
};
const certs: Rule = {
  probe: "certs", title: () => tr("Certificati in scadenza"),
  check(lines: string[], gap, now) {
    const out: Finding[] = [];
    if (!lines.length) gap(tr("Non ho trovato certificati nelle cartelle di Let's Encrypt né nella configurazione di nginx e Apache. Altri programmi possono averne di propri."));
    for (const [kind, path, date] of lines.map((l) => l.split("\t"))) {
      const at = kind === "cert" ? expiry(date) : null;
      if (at === null) {
        gap(tr`${path} non si può leggere.`, `sudo openssl x509 -noout -enddate -in ${arg(path)}`);
        continue;
      }
      const days = Math.floor((at - now) / 86_400_000);
      if (days > 21) continue;
      const day = new Date(at).toLocaleDateString(locale, { dateStyle: "long" });
      const auto = path.startsWith("/etc/letsencrypt/");
      out.push({
        level: days <= 7 ? "bad" : "warn", title: at < now ? tr`Un certificato è scaduto il ${day}` : tr`Un certificato scade il ${day}`,
        why: `${tr("Dopo la scadenza chi apre il sito vede un avviso di pericolo, e le app smettono di collegarsi.")} ${path}`,
        look: `sudo openssl x509 -noout -subject -enddate -in ${arg(path)}`,
        fix: auto ? tr("Di solito si rinnova da solo: se è così vicino alla scadenza il rinnovo automatico non sta funzionando. Lancialo a mano e leggi l'errore.")
          : tr("Chiedi un certificato nuovo a chi lo ha rilasciato, sostituisci il file e ricarica il server web."),
        run: auto ? "sudo certbot renew" : undefined,
      });
    }
    return out;
  },
};

/** Programmi che di solito non devono rispondere a internet. `true`: molti non chiedono nemmeno una password. */
const PRIVATE: Record<number, [string, boolean]> = {
  23: ["Telnet", true], 111: ["rpcbind", false], 139: ["Samba", false], 445: ["Samba", false], 873: ["rsync", false], 1433: ["SQL Server", false], 2049: ["NFS", true],
  2375: ["Docker", true], 2379: ["etcd", true], 3306: ["MySQL", false], 5432: ["PostgreSQL", false], 5900: ["VNC", false], 5984: ["CouchDB", false], 6379: ["Redis", true],
  9200: ["Elasticsearch", true], 10250: ["Kubernetes", false], 11211: ["Memcached", true], 27017: ["MongoDB", true],
};
const USUAL = new Set([22, 80, 443]);
export interface Port { port: number; address: string; process: string }
const ports: Rule = {
  probe: "ports", title: () => tr("Porte aperte a tutti"),
  check(all: Port[], gap) {
    if (!all.length) gap(tr("Il server non ha mostrato nessuna porta, nemmeno quella di SSH: la risposta non è affidabile."), "sudo ss -ltnp");
    gap(tr("Un firewall può già chiudere queste porte, e da qui non si vede. Le porte UDP non sono comprese."), "sudo ss -lunp");
    // La stessa porta compare una volta per IPv4 e una per IPv6.
    const open = [...new Map(all.filter((p) => everyone(p.address)).map((p) => [p.port, p])).values()].sort((a, b) => a.port - b.port);
    const rest = open.filter((p) => !Object.hasOwn(PRIVATE, p.port) && !USUAL.has(p.port));
    const close = tr("Se lo usa solo questo server, nella sua configurazione fallo ascoltare su 127.0.0.1. Se serve ad altri, lascia passare solo i loro indirizzi con il firewall. Per usarlo dal tuo computer basta un tunnel.");
    return [
      ...open.filter((p) => Object.hasOwn(PRIVATE, p.port)).map((p): Finding => {
        const [name, bare] = PRIVATE[p.port];
        return {
          level: bare ? "bad" : "warn", title: tr`${name} risponde a tutta la rete, sulla porta ${p.port}`,
          why: bare ? tr("Spesso non chiede nemmeno una password: chi raggiunge questa porta può leggere o cambiare tutto.") : tr("Chi raggiunge questa porta può provare password all'infinito o sfruttare una falla del programma."),
          look: `sudo ss -ltnp 'sport = :${p.port}'`, fix: close,
        };
      }),
      ...(rest.length ? [{ level: "info" as const, title: tr`Altre porte aperte a tutta la rete: ${some(rest.map((p) => (p.process ? `${p.port} (${p.process})` : String(p.port))), 12)}`,
        why: tr("Possono essere giuste, come un sito o un gioco. Ogni porta aperta è però una porta in più da tenere aggiornata: controlla di riconoscerle tutte."), look: "sudo ss -ltnp", fix: close }] : []),
    ];
  },
};

/** I valori che contano: vince il primo, e ciò che segue `Match` vale solo per alcuni. */
export function sshdValues(lines: string[]): { values: Record<string, string>; other: string[] } {
  if (lines[0] !== "@live" && lines[0] !== "@file") throw lines;
  const files = new Map<string, string[]>();
  let now: string[] = [];
  for (const l of lines.slice(1)) {
    if (l.startsWith("@")) files.set(l.slice(1), (now = []));
    else now.push(l.trim());
  }
  const values: Record<string, string> = {};
  const other: string[] = [];
  const read = (list: string[], deep: boolean) => {
    for (const l of list) {
      const m = /^(\w+)[\s=]+"?(.*?)"?\s*(#.*)?$/.exec(l);
      if (!m) continue;
      const [key, value] = [m[1].toLowerCase(), m[2]];
      if (key === "match") return;
      if (key !== "include") values[key] ??= value.toLowerCase();
      else if (!deep && /^(\/etc\/ssh\/)?sshd_config\.d\/\*\.conf$/.test(value)) [...files].filter(([f]) => f.includes("/sshd_config.d/")).sort(([a], [b]) => (a < b ? -1 : 1)).forEach(([, x]) => read(x, true));
      else other.push(value);
    }
  };
  if (lines[0] === "@live") read(lines.slice(1), true);
  else read(files.get("/etc/ssh/sshd_config") ?? [], false);
  return { values, other };
}
const root: Rule = {
  probe: "sshd", title: () => tr("Accesso con password come root"),
  check(lines: string[], gap) {
    const look = "sudo sshd -T | grep -iE '^(permitrootlogin|passwordauthentication|kbdinteractiveauthentication)'";
    const { values: v, other } = sshdValues(lines);
    if (other.length) gap(tr`La configurazione di SSH richiama altri file, che non ho letto: ${some(other)}`, look);
    const typed = (v.passwordauthentication ?? "yes") === "yes" || (v.kbdinteractiveauthentication ?? v.challengeresponseauthentication ?? "yes") === "yes";
    if (v.permitrootlogin !== "yes" || !typed) return [];
    return [{
      level: "bad", title: tr("Si può entrare come root con una password"),
      why: tr("Root può fare tutto, e il suo nome lo conoscono tutti: ai programmi che provano password senza sosta manca solo quella."), look,
      fix: tr("Controlla prima di riuscire a entrare con una chiave. Poi, nel file, scrivi PermitRootLogin prohibit-password e ricarica SSH, tenendo aperto questo terminale finché non hai riprovato da un altro."),
      run: "sudoedit /etc/ssh/sshd_config",
    }];
  },
};

export const RULES: Rule[] = [disks, services, updates, restart, certs, ports, root];

export interface Report { findings: Finding[]; gaps: Gap[]; fine: string[] }

/** Applica le regole; una che non capisce i dati lancia un errore, e lo si dice. Una risposta mancante o strana diventa una voce tra le cose non controllate, mai un "tutto bene". */
export function examine(answers: Answer[], now = Date.now(), rules = RULES): Report {
  const findings: Finding[] = [];
  const gaps: Gap[] = [];
  const fine: string[] = [];
  const reasons: Record<string, () => string> = {
    missing: () => tr("Su questo server manca il programma che lo dice."), denied: () => tr("Serve l'amministratore."),
    manual: () => tr("Su questo sistema anche solo chiederlo scrive qualcosa sul server: puoi farlo tu."), failed: () => tr("Il server non ha risposto come previsto."),
  };
  for (const r of rules) {
    const a = answers.find((x) => x.id === r.probe);
    const what = r.title();
    if (a?.state !== "ok") {
      const hand = a?.state === "manual" && r.probe === "updates" ? "sudo dnf check-update || sudo zypper list-patches" : undefined;
      gaps.push({ what, why: (reasons[a?.state ?? "failed"] ?? reasons.failed)(), hand });
      continue;
    }
    try {
      const mine: Gap[] = [];
      const found = r.check(a.data, (why, hand) => mine.push({ what, why, hand }), now);
      findings.push(...found);
      gaps.push(...mine);
      if (!found.length && !mine.length) fine.push(what);
    } catch {
      gaps.push({ what, why: reasons.failed() });
    }
  }
  const order = ["bad", "warn", "info"];
  return { findings: findings.sort((a, b) => order.indexOf(a.level) - order.indexOf(b.level)), gaps, fine };
}

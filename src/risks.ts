// Comandi da non copiare alla cieca. Regole fisse: su questo il modello non decide.
import { tr } from "./i18n";

const RISKS: [RegExp, () => string][] = [
  [/\brm\s+(-\w*\s+)*-\w*[rRf]|\brm\s+-|\bfind\b.*-delete\b|\bshred\b/, () => tr("Cancella file senza passare dal cestino.")],
  [/\b(docker|podman)\b.*\b(prune|rm|rmi|down\s+.*-(v|-volumes))\b/, () => tr("Elimina elementi di Docker: controlla prima che non servano.")],
  [/\b(DROP|TRUNCATE)\b|\bDELETE\s+FROM\b|\bdropdb\b|\bpg_restore\b.*(--clean|\s-c\b)/i, () => tr("Cancella dati del database: fai prima una copia.")],
  [/\b(mkfs(\.\w+)?|fdisk|parted|wipefs|sgdisk)\b|\bdd\b.*\bof=/, () => tr("Può cancellare un intero disco: controlla bene il nome.")],
  [/\b(reboot|shutdown|poweroff|halt)\b/, () => tr("Riavvia o spegne il server.")],
  [/\b(ufw|iptables|nft|firewall-cmd)\b/, () => tr("Cambia le regole del firewall: può aprire accessi da internet o chiuderti fuori.")],
  [/\bchmod\b.*\b0?777\b/, () => tr("Dà a tutti il permesso di modificare i file.")],
  [/\b(systemctl|service)\b.*\b(stop|disable|mask)\b/, () => tr("Ferma un servizio che qualcuno potrebbe stare usando.")],
  [/\bjournalctl\b.*--vacuum/, () => tr("Elimina i registri più vecchi.")],
  [/\bgit\b.*(\bpush\b.*(--force|\s-f\b)|\breset\b.*--hard|\bclean\b.*-\w*f)/, () => tr("Può far perdere modifiche non salvate altrove.")],
  [/\b(userdel|deluser|passwd|usermod)\b/, () => tr("Modifica gli utenti del server.")],
  [/\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(ba|z|da)?sh\b/, () => tr("Esegue un programma scaricato da internet: controlla da dove viene.")],
  [/‹(segreto|secret)›/, () => tr("Qui c'era una password: scrivi quella giusta al posto di ‹segreto›.")],
];
/** Come lo legge la shell: una `\` a fine riga unisce la riga alla prossima. Due di fila sono una barra scritta. */
const joined = (cmd: string) => cmd.replace(/(\\\\)|\\\r?\n/g, (_, two) => two ?? "");
/** Si guarda anche il testo com'è scritto, perché in un commento la barra non unisce, e senza virgolette, che non cambiano una parola. */
export function risks(cmd: string) {
  const one = joined(cmd);
  const ways = [cmd, one, one.replace(/["'\\]/g, "")];
  return RISKS.filter(([r]) => ways.some((w) => r.test(w))).map(([, t]) => t());
}

/** Testo che il terminale non può scambiare per tasti o ordini; `null` se ne contiene. */
export function asLine(text: string): string | null {
  const t = text.replace(/\r\n/g, "\n").replace(/\t/g, " ").trim();
  // Anche i segni invisibili e quelli che invertono la lettura: si vedrebbe un comando diverso.
  return !t || /[\x00-\x09\x0b-\x1f\x7f-\x9f\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/.test(t) ? null : t;
}

const words = (list: string) => new Set(list.split(" "));
/** Programmi che guardano e basta, qualunque cosa si chieda loro. */
const READ = words("ls cat head tail grep egrep zgrep df du free uptime ps netstat id whoami pwd which type stat wc cut tr uname lsblk findmnt getent groups last w traceroute nproc readlink realpath md5sum sha256sum namei lscpu true test");
/** Programmi che sanno anche cambiare qualcosa, o mandare fuori ciò che leggono: valgono solo queste richieste. Le opzioni lunghe si possono abbreviare. */
const SOME: Record<string, RegExp> = {
  systemctl: /^(?!.*(^| )(-\w*H|--ho))(--\S+ )*(status|show|cat|is-active|is-enabled|is-failed|list-\S+)( |$)|^--failed( --no-pager)?$/,
  journalctl: /^(?!.*--(va|rot|fl|syn|rel|sm|se|up|cursor-))/,
  docker: /^((ps|logs|inspect|images|info|version|stats|top|port|compose (ps|logs|ls))( |$)|compose config(?!.* (-\w*o|--o))( |$))/,
  podman: /^(ps|logs|inspect|images|info|version|stats|top|port)( |$)/,
  dmesg: /^(?!.*(^| )(-\w*[cCDEn]|--(cl|rea|con)))/,
  sort: /^(?!.*(^| )(-\S*o|--(o|comp)))/,
  // Il secondo file lo sovrascrive: qui nessun file.
  uniq: /^((-[cdiuDz]+|-[fsw] ?\d+|--[a-z-]+(=\S*)?)( |$))*$/,
  ss: /^(?!.*(^| )(-\w*[KD]|--(k|d)))/,
  // Solo nomi: un file, l'ingresso o un server scelto porterebbero fuori dei dati.
  dig: /^((\+\w+(=\w+)?|-[xt46]|\w[\w.:-]*)( |$))+$/, host: /^(-([av46]|t \w+) )*\w[\w.:-]*$/, nslookup: /^(-(type|query|q)=\w+ )*\w[\w.:-]*$/,
  file: /^(?!.*(^| )(-\w*C|--c))/, lsof: /^(?!.*(^| )-\w*D)/, ping: /^(?!.*(^| )(-\w*[fl]|--(f|pre)))/,
  ip: /^(-\S+ )*(a|addr|address|r|route|l|link|n|neigh)( show.*| list.*)?$/,
  nginx: /^-[tTvV]( -q)?$/, apachectl: /^(configtest|-t|-S)$/, apache2ctl: /^(configtest|-t|-S)$/, sshd: /^-[tT]$/,
  dpkg: /^-[lLSs]( [^- ]\S*)*$/, rpm: /^-q[a-oq-z]*( (--(last|changelog)|(?!\S*:\/\/)[^- ]\S*))*$/,
  apt: /^(list|policy|show|search)( (--(installed|upgradable|all-versions)|[^- ]\S*))*$/, "apt-cache": /^(policy|show|search)( [^- ]\S*)*$/,
  git: /^(status|log|diff|show|remote -v|branch -vv?)$/, crontab: /^-l$/, date: /^(\+\S*)?$/, hostname: /^(-[fiIs])?$/,
  curl: /^((-[sSvIk]+|--max-time \d+) )*(https?:\/\/)?(localhost|127\.0\.0\.1|\[::1\])(:\d+)?(\/[\w./-]*)?$/,
};

/**
 * I comandi di una riga, divisi in parole come fa la shell. `null` se ce n'è uno nascosto, una
 * redirezione o qualcosa che qui non si sa leggere. Uno spazio tra virgolette diventa `_`.
 */
function commands(cmd: string): string[][] | null {
  const all: string[][] = [[]];
  let word: string | null = null;
  const end = () => { if (word !== null) all[all.length - 1].push(word || "_"); word = null; };
  for (let i = 0; i < cmd.length;) {
    const rest = cmd.slice(i);
    const said = /^'([^']*)'|^"([^"]*)"/.exec(rest);
    let m: RegExpExecArray | null;
    if (said) {
      // Tra apici semplici è solo testo; tra virgolette doppie la shell può ancora eseguire.
      if (/[`\\]|\$[({[]|![^\s=]/.test(said[2] ?? "")) return null;
      word = (word ?? "") + (said[1] ?? said[2]).replace(/\s/g, "_");
      i += said[0].length;
    } else if ((m = /^(2>&1|[12&]?>[ \t]*\/dev\/null)(?=\s|$|[|;&])/.exec(rest))) { end(); i += m[0].length; }
    else if ((m = /^(\|\|?|&&|;)/.exec(rest))) { end(); all.push([]); i += m[0].length; }
    else if (/^[\n\r`<>\\&'"(){}]|^\$[[{('"]|^![^\s=]/.test(rest)) return null;
    else { if (/^\s/.test(rest)) end(); else word = (word ?? "") + cmd[i]; i++; }
  }
  end();
  return all;
}

/** Guarda soltanto? Nel dubbio no: serve a decidere quanto avvisare, non a dare un permesso. */
export function readOnly(cmd: string): boolean {
  return !!commands(cmd)?.every((all) => {
    const [name, ...rest] = all[0] === "sudo" ? all.slice(all[1] === "-n" ? 2 : 1) : all;
    return !!name && (READ.has(name) || (Object.hasOwn(SOME, name) && SOME[name].test(rest.join(" "))));
  });
}

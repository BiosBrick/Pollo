// Comandi che non si possono ripetere da soli: aprono un editor o un'altra shell, fanno
// domande o non finiscono mai. Si guarda soltanto il testo: è un elenco, non un'analisi.
import { tr } from "./i18n";

/** Il comando diviso dove la shell ne comincia un altro, senza guardare dentro le virgolette. */
function pieces(cmd: string): { words: string[]; piped: boolean }[] {
  const out: { words: string[]; piped: boolean }[] = [];
  let [words, word, quote, piped]: [string[], string | null, string, boolean] = [[], null, "", false];
  const flush = (next: boolean) => {
    if (word !== null) words.push(word);
    if (words.length) out.push({ words, piped });
    [words, word, piped] = [[], null, next];
  };
  // Il testo dentro un heredoc non è un comando.
  const text = cmd.replace(/\\\n/g, " ").replace(/<<-?[ \t]*(["']?)([A-Za-z_]\w*)\1([^\n]*)\n[\s\S]*?\n[ \t]*\2(?=\n|$)/g, "< testo $3");
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quote) {
      if (c === quote) quote = "";
      else if (c === "\\" && quote === '"') word += text[++i] ?? "";
      else word += c;
    } else if (c === "'" || c === '"') [quote, word] = [c, word ?? ""];
    else if (c === "\\") word = (word ?? "") + (text[++i] ?? "");
    else if (c === "#" && word === null) while (i + 1 < text.length && text[i + 1] !== "\n") i++;
    else if (/[;&|\n()`]/.test(c) && !(c === "&" && /[<>]/.test(text[i - 1] ?? "")) && !(c === "&" && text[i + 1] === ">")) flush(c === "|" && text[i - 1] !== "|" && text[i + 1] !== "|");
    else if (/\s/.test(c)) { if (word !== null) words.push(word); word = null; }
    else word = (word ?? "") + c;
  }
  flush(false);
  return out;
}

/** Toglie ciò che sta davanti al comando vero: variabili, `sudo`, `env`, `time` e simili. */
function bare(words: string[]): string[] {
  let w = words;
  for (;;) {
    if (/^\w+=/.test(w[0] ?? "") || /^(env|nohup|time|exec|command|builtin|then|do|else|if|while|until|!|\{)$/.test(w[0] ?? "")) w = w.slice(1);
    else if (/^(sudo|doas)$/.test(w[0] ?? "")) {
      let i = 1;
      while (w[i]?.startsWith("-") && !/^-(\w*[ise]\w*|-login|-shell|-edit)$/.test(w[i])) i += /^-[ugphCDRT]$/.test(w[i]) ? 2 : 1;
      if (!w[i] || w[i].startsWith("-")) return w;
      w = w.slice(i);
    } else return w;
  }
}

const EDITOR = () => tr("Apre un editor: qui nessuno può scrivere. Sostituiscilo con un comando che scrive il file, oppure invia il file dalla Flotta e salta questo passo.");
const SCREEN = () => tr("Occupa tutto lo schermo e aspetta i tuoi tasti: usa la versione che stampa e finisce, oppure salta questo passo.");
const SHELL = () => tr("Apre un'altra shell o un altro programma in cui scrivere: i passi dopo non verrebbero eseguiti lì. Scrivi il comando intero in un passo solo.");
const ENDLESS = () => tr("Non finisce da solo: continua finché non lo fermi. Limitalo, oppure salta questo passo.");
const asks = (add: string) => tr`Fa delle domande. Per ripeterlo da solo aggiungi ${add}, se è quello che vuoi.`;
const ASKS = () => tr("Fa delle domande a cui qui non si può rispondere: fallo a mano nel terminale, poi salta questo passo.");

/** Perché un comando non si può eseguire alla cieca; `null` se non c'è nulla da dire. */
export function trouble(cmd: string): string | null {
  for (const { words, piped } of pieces(cmd)) {
    const w = bare(words);
    const name = (w[0] ?? "").replace(/^.*\//, "");
    const rest = w.slice(1);
    const args = rest.filter((a) => !a.startsWith("-"));
    /** Un'opzione, anche dentro un gruppo come `-qy`. */
    const has = (...flags: string[]) => rest.some((a) => flags.some((f) => a === f || a.startsWith(`${f}=`) || (/^-\w$/.test(f) && /^-[A-Za-z0-9]+$/.test(a) && a.includes(f[1]))));
    /** Senza gruppi: in `-psegreto` le lettere dopo la prima sono il valore. */
    const is = (...flags: string[]) => rest.some((a) => flags.some((f) => a === f || a.startsWith(f.startsWith("--") ? `${f}=` : f)));
    const fed = piped || rest.some((a) => a.startsWith("<"));
    const [sub, sub2] = args;
    if (/^(vi|vim|nvim|view|nano|pico|emacs|joe|mcedit|micro|ne|ed|sudoedit|vipw|vigr)$/.test(name)) return EDITOR();
    if (name === "sudo" || name === "doas") return has("-e", "--edit") ? EDITOR() : SHELL();
    if (name === "visudo" && !has("-c", "--check")) return EDITOR();
    if (name === "crontab" && has("-e")) return EDITOR();
    if (name === "systemctl" && sub === "edit" && !has("--stdin")) return EDITOR();
    if (/^(kubectl|virsh|oc)$/.test(name) && sub === "edit") return EDITOR();
    if (name === "git" && ((sub === "commit" && !has("-m", "-F", "-C", "--message", "--file", "--no-edit")) || (sub === "rebase" && has("-i", "--interactive")) || (sub === "add" && has("-p", "-i", "--patch")))) return EDITOR();
    if (/^(htop|btop|atop|less|more|most|man|tmux|screen|mc|ncdu|nmtui|aptitude|watch|iftop|nethogs|raspi-config)$/.test(name) && !(name === "aptitude" && sub)) return name === "tmux" && has("-d") ? null : SCREEN();
    if (name === "top" && !has("-b", "-l")) return SCREEN();
    if (/^(tail|journalctl|dmesg)$/.test(name) && has("-f", "-F", "--follow", "-w")) return ENDLESS();
    if (/^(docker|podman|kubectl)$/.test(name) && rest.includes("logs") && has("-f", "--follow")) return ENDLESS();
    if (name === "ping" && !has("-c")) return ENDLESS();
    if (/^(docker|podman|kubectl)$/.test(name) && rest.some((a) => /^(exec|run|attach)$/.test(a)) && rest.some((a) => /^-(it|ti|t)$|^--tty$/.test(a))) return SHELL();
    if (/^(docker|podman|kubectl)$/.test(name) && rest.includes("compose") === false && rest.includes("prune") && !has("-f", "--force")) return asks("-f");
    if (/^(docker|podman|gh|npm|az|gcloud|aws)$/.test(name) && (sub === "login" || (sub === "auth" && sub2 === "login") || sub === "configure") && !has("--password-stdin", "--with-token") && !(has("-p") && has("-u"))) return ASKS();
    if (name === "su" && !has("-c", "--command")) return SHELL();
    if (/^(bash|sh|zsh|fish|dash|ksh)$/.test(name) && !args.length && !has("-c") && !fed) return SHELL();
    if (/^(python3?|node|irb|ipython3?|php|lua|bc|ftp|sftp|telnet)$/.test(name) && !fed && (/^(ftp|sftp|telnet)$/.test(name) ? !has("-b") : !rest.length || (name === "php" && has("-a")))) return SHELL();
    if (/^(mysql|mariadb|psql|sqlite3|redis-cli|mongosh?)$/.test(name) && !fed && !is("-e", "--execute", "-c", "--command", "-f", "--file", "--eval", "-l", "--list", "--version", "-V") && !(/^(redis-cli|sqlite3)$/.test(name) && args.length > (name === "sqlite3" ? 1 : 0))) return SHELL();
    if (name === "ssh" && !has("-V", "-N") && !rest.includes("-f")) {
      // Le opzioni con un valore a parte non sono né il server né il comando.
      const list = rest.filter((a, i) => !a.startsWith("-") && !/^-[bcDEeFIiJLlmOopQRSWw]$/.test(rest[i - 1] ?? ""));
      if (list.length < 2 && !fed) return SHELL();
    }
    if (/^(exit|logout)$/.test(name)) return tr("Chiude la shell in cui lavorano gli altri passi: di solito si può togliere.");
    if (/^(apt|apt-get|aptitude|dnf|yum|dnf5)$/.test(name) && /^((dist-|full-|local)?(install|upgrade|update|remove|purge|reinstall|autoremove|erase|downgrade)|groupinstall|build-dep)$/.test(sub ?? "") && !(/^(apt|apt-get|aptitude)$/.test(name) && sub === "update") && !has("-y", "--yes", "--assume-yes", "--assumeyes", "-s", "--dry-run", "--download-only")) return asks("-y");
    if (name === "zypper" && !has("-n", "--non-interactive") && /^(in|install|up|update|rm|remove|dup|patch)$/.test(sub ?? "") && !has("-y")) return asks("-n");
    if (name === "pacman" && rest.some((a) => /^-(S[yu]*|R[a-z]*|U)$/.test(a)) && !has("--noconfirm")) return asks("--noconfirm");
    if (name === "add-apt-repository" && !has("-y", "--yes")) return asks("-y");
    if (name === "ufw" && /^(enable|reset|delete)$/.test(sub ?? "") && !has("--force") && !piped) return asks("--force");
    if (name === "certbot" && !has("-n", "--non-interactive", "--noninteractive") && !/^(renew|certificates)$/.test(sub ?? "")) return asks("--non-interactive");
    if (name === "npm" && sub === "init" && !has("-y", "--yes")) return asks("-y");
    if (/^(rm|cp|mv)$/.test(name) && has("-i", "--interactive")) return asks("-f");
    if (name === "dpkg-reconfigure" && !has("-f", "--frontend")) return asks("-f noninteractive");
    if (name === "passwd" && !has("--stdin", "-l", "-u", "-d", "-e", "-S", "--lock", "--unlock", "--status", "--delete", "--expire") && !fed) return ASKS();
    if (name === "adduser" && !has("--disabled-password", "--system", "-D", "--disabled-login") && args.length < 2) return ASKS();
    if (name === "ssh-keygen" && !has("-N", "-l", "-R", "-F", "-y", "-A", "-e", "-i")) return ASKS();
    if (name === "openssl" && sub === "req" && has("-new", "-x509") && !has("-subj", "-config", "-batch")) return asks("-subj");
    if (name === "ssh-copy-id") return ASKS();
    if (/^(mysql_secure_installation|mariadb-secure-installation|fdisk|cfdisk|gdisk|tasksel|do-release-upgrade|smbpasswd|htpasswd|chsh|chfn|kpasswd)$/.test(name)
      && !(name === "fdisk" && has("-l", "--list")) && !(name === "htpasswd" && has("-b", "-i")) && !(name === "smbpasswd" && has("-s")) && !(name === "chsh" && has("-s")) && !fed) return ASKS();
    if (name === "parted" && !has("-s", "--script", "-l")) return asks("-s");
    if (/^(read|select)$/.test(name) && !fed) return ASKS();
  }
  return null;
}

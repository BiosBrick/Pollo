// La cartella in cui si trova la shell. Alcune la annunciano da sole (OSC 7); alle altre
// si può aggiungere una funzione che vale solo per la sessione aperta.
// Un percorso arriva dal server: serve solo ad aprire una cartella, mai a eseguire qualcosa.

/** Numero della nostra sequenza, accanto a quello delle registrazioni. */
export const CWD = 7134;

/** Percorso assoluto e senza caratteri di controllo, che nel terminale varrebbero come tasti. */
export const safePath = (p: string) => p.startsWith("/") && p.length <= 4096 && !/[\x00-\x1f\x7f-\x9f]/.test(p);

/** "file://host/percorso" → host e percorso; `null` se non è valido. */
export function announced(data: string): { host: string; path: string } | null {
  const m = /^(file|kitty-shell-cwd):\/\/([^/]*)(\/[\s\S]*)$/.exec(data);
  if (!m) return null;
  let path = m[3];
  // Alcune shell lo mandano così com'è, senza codificarlo: allora un "%" vale "%".
  if (m[1] === "file") try { path = decodeURIComponent(path); } catch { /* resta com'è */ }
  const host = m[2].toLowerCase();
  return safePath(path) ? { host: host === "localhost" ? "" : host, path } : null;
}

/** Tra virgolette per bash, zsh, fish e sh: in fish la barra rovesciata conta anche lì dentro, quindi ne resta fuori. */
export const quote = (p: string) => `'${p.replace(/['\\]/g, (c) => `'\\${c}'`)}'`;

/**
 * Riga che a ogni prompt fa dire alla shell la cartella. bash e zsh eseguono la seconda
 * parte, fish la prima. Un nome con caratteri di controllo si tace: risulta sconosciuta.
 */
export const cwdScript = (rows: number) =>
  ` test -n "$FISH_VERSION" && eval 'function __shd --on-event fish_prompt; if string match -qr "[[:cntrl:]]" -- "$PWD"; printf "\\033]${CWD};\\007"; else; printf "\\033]${CWD};%s\\007" "$PWD"; end; end' || ` +
  `eval '__shd(){ __shr=$?; case "$PWD" in *[[:cntrl:]]*) printf "\\033]${CWD};\\007";; *) printf "\\033]${CWD};%s\\007" "$PWD";; esac; return $__shr; }; ` +
  `if [ -n "$ZSH_VERSION" ]; then eval "precmd_functions=(__shd \\\${precmd_functions:#__shd})"; ` +
  `elif [ -n "$BASH_VERSION" ]; then case "$PROMPT_COMMAND" in *__shd*) ;; *) PROMPT_COMMAND="__shd\${PROMPT_COMMAND:+;$PROMPT_COMMAND}";; esac; ` +
  `__shc=$(HISTTIMEFORMAT= history 1); case "$__shc" in *__shd*) __shc=\${__shc#"\${__shc%%[0-9]*}"}; history -d \${__shc%%[!0-9]*};; esac; fi'; printf '\\033[${rows}A\\r\\033[J'`;

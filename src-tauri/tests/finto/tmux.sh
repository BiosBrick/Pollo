#!/bin/sh
# Sostituto di tmux per le prove, dove tmux non c'è: capisce solo i comandi di
# src/keep.rs e li affida a GNU screen, che stacca e riattacca davvero.
export SCREENRC=/dev/null
echo "$*" >> "$SCREENDIR.log"
while :; do case $1 in -u) shift;; -L | -f) shift 2;; *) break;; esac; done
is() { screen -ls | grep -q "\.$1[[:space:]]"; }
# Copia la sessione $1 in $2, e intanto dice che screen risponde: mentre un terminale si
# stacca perde i comandi e lascia appeso chi si collega.
copy() {
  rm -f "$2"
  until [ -e "$2" ]; do
    is "$1" || exit 1
    screen -S "$1" -p 0 -X hardcopy -h "$2"; sleep 0.05
  done
}
# Come tmux fino alla 3.2: ciò che è stato scritto prima che sia pronto va perso.
deaf() { sleep 0.3; perl -MPOSIX -e 'tcflush(0, TCIFLUSH)'; }
case $1 in
has-session) is "$3";;
display-message) echo 1;;
capture-pane)
  for n in "$@"; do :; done
  # Eseguito il secondo comando, il file del primo è completo.
  copy "${n%:}" "$SCREENDIR.copy"; copy "${n%:}" "$SCREENDIR.here"; cat "$SCREENDIR.copy";;
attach-session)
  # Prima si stacca chi c'è, poi si aspetta che screen risponda di nuovo.
  until screen -ls | grep -q "\.$4[[:space:]].*(Detached)"; do
    is "$4" || exit 1
    screen -S "$4" -d > /dev/null 2>&1; sleep 0.05
  done
  copy "$4" "$SCREENDIR.here"; deaf; exec screen -r "$4";;
start-server)
  while [ "$1" != new-session ]; do shift; done
  deaf
  if [ -n "$4" ]; then exec screen -S "$3" sh -c "$4"; else exec screen -S "$3"; fi;;
list-sessions) screen -ls | sed -n 's/^[[:space:]]*[0-9]*\.\([^[:space:]]*\).*(\(.\).*/\1 1760000000 \2 prova/p' | sed 's/ D prova/ 0 prova/;s/ A prova/ 1 prova/';;
kill-session) screen -S "$3" -X quit;;
*) echo "comando sconosciuto: $1" >&2; exit 1;;
esac

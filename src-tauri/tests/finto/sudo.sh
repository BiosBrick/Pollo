#!/bin/sh
# Un sudo finto: controlla la password e lascia leggere "chiuso" solo a chi passa da qui.
# Si annota tutto ciò che un altro utente del server potrebbe vedere.
d=${0%/*}
{ printf '%s\n' "$*"; env; ps -axww -o command | grep -F -e @pronto -e "$d"; } >>"$d/visto" 2>/dev/null
quiet=
while :; do case $1 in -n) quiet=1;; -S) ;; *) break;; esac; shift; done
if [ ! -e "$d/libero" ]; then
[ -z "$quiet" ] || { echo 'sudo: a password is required' >&2; exit 1; }
if [ -e "$d/tty" ] && [ ! -t 0 ]; then echo 'sudo: sorry, you must have a tty to run sudo' >&2; exit 1; fi
printf 'Da un grande potere derivano grandi responsabilità.\n\n[sudo] password for prova: ' >&2
i=1
until IFS= read -r p && [ "$p" = "$(cat "$d/giusta")" ]; do
[ $i -lt 3 ] || { echo 'sudo: 3 incorrect password attempts' >&2; exit 1; }
i=$((i + 1)); printf '\nSorry, try again.\n[sudo] password for prova: ' >&2
done
fi
[ ! -e "$d/vietato" ] || { echo "Sorry, user prova is not allowed to execute '$*' as root." >&2; exit 1; }
chmod 700 "$d/chiuso"
"$@"
c=$?
chmod 000 "$d/chiuso"
exit $c

#!/bin/sh
# Un doas finto: come quello vero vuole la password solo da un terminale.
d=${0%/*}
{ printf '%s\n' "$*"; env; ps -axww -o command | grep -F -e @pronto -e "$d"; } >>"$d/visto" 2>/dev/null
[ "$1" != -n ] || { echo 'doas: Authentication required' >&2; exit 1; }
(: </dev/tty) 2>/dev/null || { echo 'doas: a tty is required' >&2; exit 1; }
exec 3<>/dev/tty
stty -echo <&3
printf '\rdoas (prova@finto) password: ' >&3
IFS= read -r p <&3
stty echo <&3
printf '\n' >&3
exec 3>&-
[ "$p" = "$(cat "$d/giusta")" ] || { echo 'doas: Authentication failed' >&2; exit 1; }
chmod 700 "$d/chiuso"
"$@"
c=$?
chmod 000 "$d/chiuso"
exit $c

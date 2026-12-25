#!/bin/sh
# Il server di prova cancella solo dentro la sua cartella temporanea, qualunque cosa gli si chieda.
d=${0%/*}
for a do
case $a in
-*) ;;
*/../*|*/..|../*|..) exit 9;;
"$d"/?*) ;;
/*) exit 9;;
*) case $(pwd -P) in "$d"/?*) ;; *) exit 9;; esac;;
esac
done
exec /bin/rm "$@"

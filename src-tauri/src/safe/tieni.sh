trap '' HUP INT TERM PIPE
exec 2>/dev/null
[ -e "$P" ] || say @tornato
[ "$(cat "$D/esito")" = 0 ] || say @esito
# Chi sposta questo file per primo decide: noi, oppure il ritorno.
mv "$P" "$D/tengo" || say @tornato
# Se la risposta si perde, l'app legge da qui com'è finita.
: >"$D-tenuto.$id"
systemctl stop $U.timer
rm -rf "$D"
say @fatto

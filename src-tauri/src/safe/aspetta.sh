# Com'è finita la modifica, se è finita.
n=0
while [ ! -e "$D/esito" ] && [ -e "$P" ] && [ $n -lt $max ]; do sleep 1; n=$((n+1)); done
[ -e "$D/esito" ] || { [ -e "$P" ] || say @tornato; say @attesa; }
printf '@esito\n%s\n' "$(cat "$D/esito")"
head -c 20000 "$D/uscita"
exit 0

# Eseguito da systemd: la linea può cadere proprio per ciò che si sta cambiando.
umask 077
{ apply; echo $? >"$D/finito"; } >"$D/uscita" 2>&1 </dev/null
mv "$D/finito" "$D/esito"

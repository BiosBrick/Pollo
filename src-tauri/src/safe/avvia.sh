trap '' HUP INT TERM PIPE
[ -e "$P" ] || say @tornato
m=$(systemd-run --quiet --collect --unit=shellhen-modifica /bin/sh "$D/applica" 2>&1) || say @avvio "$m"

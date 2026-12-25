trap '' HUP INT TERM PIPE
umask 077
exec 2>/dev/null
end() { rm -rf "$D"; say "$@"; }
[ ! -e "$D" ] && mkdir "$D" || say @occupato
# I segni che nessuna app è tornata a leggere.
find "$R/run" ! -name . -name 'shellhen-ritorno-t*.*' -type f -mmin +60 -exec rm -f {} +
l=
while IFS= read -r l; do [ "$l" != . ] || break; printf %b "$l"; done >"$D/nuovo"
[ "$l" = . ] && [ "$(($(wc -c <"$D/nuovo")))" = "$b" ] || end @interrotto
exec </dev/null
printf '%s\n' "$back" >"$D/ritorno" && printf '%s\n' "$go" >"$D/applica" || end @copia
m=$(check 2>&1) || end @prova "$m"
keep || end @copia
: >"$P"
m=$(systemd-run --quiet --collect --unit=$U --on-active=$secs --timer-property=AccuracySec=1s /bin/sh "$D/ritorno" 2>&1) && on $U.timer || {
systemctl stop $U.timer
end @programma "$m"
}
say @pronto

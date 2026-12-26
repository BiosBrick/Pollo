# Un file solo: $f; $what dice di quale programma è.
# Il servizio che sta lavorando adesso. Uno spento resta spento: nginx si corregge e basta, ma
# senza un servizio SSH riconosciuto la prova non direbbe nulla.
unit() {
case $what in
ssh) for u in ssh.socket sshd.service ssh.service; do ! on $u || { echo $u; return 0; }; done; return 1;;
nginx) ! on nginx.service || echo nginx.service;;
esac
}
# Si copia ciò che la persona ha letto: se intanto è diventato altro, o un link verso altro, ci si ferma.
keep() {
readlink -f "$f" >"$D/vero" && [ -s "$D/vero" ] && cp -p "$f" "$D/vecchio" || return 1
x=$(sha256sum <"$D/vecchio" || shasum -a 256 <"$D/vecchio"); x=${x%% *}
if [ ${#x} = 64 ]; then [ "$x" = "$h" ] || end @cambiato; else same "$f" "$D/vecchio" || return 1; fi
unit >"$D/unita" || end @spento
! on ssh.service || : >"$D/acceso"
}
# sshd vuole il proprio percorso completo.
check() {
case $what in
ssh) [ "$f" != "$R/etc/ssh/sshd_config" ] || "$(command -v sshd)" -t -f "$D/nuovo";;
sudo) visudo -c -f "$D/nuovo";;
esac
}
whole() {
case $what in
ssh) "$(command -v sshd)" -t;;
sudo) visudo -c;;
nginx) nginx -t;;
esac
}
start() {
u=$(cat "$D/unita")
case $u in
'') ;;
ssh.socket)
# Con ssh.socket la porta la apre systemd, che legge sshd_config solo ricaricandosi.
systemctl daemon-reload
if [ -e "$D/acceso" ]; then systemctl restart ssh.socket; systemctl restart ssh.service
else systemctl restart ssh.socket; fi;;
*) systemctl reload-or-restart $u;;
esac
}
apply() { whole && start; }
put() {
[ -e "$D/toccato" ] || ! same "$f" "$D/vecchio" || return 0
: >"$D/toccato"
restore && same "$f" "$D/vecchio" && start
}
# La cartella può essere di un altro utente, che al posto del file può mettere un link: si scrive
# da una cartella chiusa, come in put.rs, e solo nel file vero di allora.
restore() (
r=$(cat "$D/vero"); n=.shellhen-$id
if room "${r%/*}" $n; then t=../${r##*/}; [ "${q%/}/${r##*/}" = "$r" ] || { cd /; rmdir "${r%/*}/$n"; exit 1; }
else cd /; rmdir "${r%/*}/$n"; t=$r; room /var/tmp $n || { cd /; rmdir /var/tmp/$n; exit 1; }; fi
if [ -e "$t" ] || [ -L "$t" ]; then : >part && hold "$t" && cat "$D/vecchio" >"$f"
else cp -p "$D/vecchio" part && { ln -n part "$t" || { mine "${t%/*}/." && cp -p "$D/vecchio" "$t"; }; }; fi
c=$?
rm -f part l; cd ..; rmdir $n
exit $c
)

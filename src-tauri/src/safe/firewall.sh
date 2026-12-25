FILES="etc/ufw etc/default/ufw etc/firewalld etc/iptables etc/nftables etc/nftables.conf etc/sysconfig/iptables etc/sysconfig/ip6tables etc/sysconfig/nftables.conf"
UNITS="firewalld ufw nftables iptables ip6tables netfilter-persistent"
check() { :; }
units() { for u in $UNITS; do echo "$u $(systemctl is-active $u) $(systemctl is-enabled $u)"; done; }
# Le interfacce le assegna NetworkManager mentre lavora: non sono una regola in più.
zones() { firewall-cmd "$@" --list-all-zones | sed 's/ (.*)$//; /^ *interfaces:/d; s/ *$//' | sort; }
# Le tabelle di nftables che gestisce iptables le salva iptables; quelle di firewalld le rifà lui.
other() {
case $1 in ip) o=iptables;; ip6) o=ip6tables;; *) o=;; esac
[ "$2" = firewalld ] || { [ -n "$o" ] && [ -e "$3/$o" ] && grep -q "^\*$2\$" "$3/$o"; }
}
rules() {
mkdir -p "$1" || return 1
for c in iptables ip6tables; do
! has $c-save || $c-save >"$1/$c" || return 1
done
has nft || return 0
nft list tables >"$1/tables" || return 1
: >"$1/nft"
while read -r _ fam name; do
other "$fam" "$name" "$1" || nft list table "$fam" "$name" >>"$1/nft" || return 1
done <"$1/tables"
}
# Senza commenti e contatori, che cambiano sempre.
plain() { sed '/^#/d; s/\[[0-9]*:[0-9]*\]//; s/packets [0-9]* bytes [0-9]*//' "$1"; }
alike() { [ "$(plain "$1")" = "$(plain "$2")" ]; }
keep() {
if on firewalld; then
[ "$(zones)" = "$(zones --permanent)" ] || end @provvisorie
fi
copy && units >"$D/servizi" && rules "$D/regole"
}
apply() { (umask 022; exec /bin/sh -e "$D/nuovo"); }
put() {
bad=
paste || bad=1
while read -r u act en; do
now=$(systemctl is-enabled $u)
[ "$now" = "$en" ] || case $en in
enabled) systemctl unmask $u; systemctl enable $u;;
disabled) systemctl unmask $u; systemctl disable $u;;
masked) systemctl mask $u;;
esac
if [ "$act" = active ]; then on $u || systemctl start $u || bad=1
elif on $u; then systemctl stop $u || bad=1; fi
done <"$D/servizi"
if on firewalld; then firewall-cmd --panic-off; firewall-cmd --reload || bad=1; fi
rm -rf "$D/adesso"
rules "$D/adesso" || bad=1
for c in iptables ip6tables; do
a=$D/regole/$c; b=$D/adesso/$c
[ -e "$a" ] && [ -e "$b" ] || continue
alike "$a" "$b" && continue
# Una tabella che prima non c'era si svuota e torna ad accettare tutto.
for t in $(sed -n 's/^\*//p' "$b"); do
grep -q "^\*$t\$" "$a" || { echo "*$t"; $c-save -t "$t" | sed -n 's/^:\([A-Z]*\) [A-Z][A-Z]* .*/:\1 ACCEPT [0:0]/p'; echo COMMIT; } | $c-restore || bad=1
done
! grep -q '^\*' "$a" || $c-restore <"$a" || bad=1
done
a=$D/regole; b=$D/adesso
if [ -e "$a/nft" ] && [ -e "$b/nft" ] && ! alike "$a/nft" "$b/nft"; then
# Tutto in un colpo solo: o le regole di prima o nessun cambiamento.
while read -r _ fam name; do
other "$fam" "$name" "$b" || other "$fam" "$name" "$a" || echo "delete table $fam $name"
done <"$b/tables" >"$D/torna.nft"
cat "$a/nft" >>"$D/torna.nft"
nft -f "$D/torna.nft" || bad=1
fi
[ -z "$bad" ]
}

FILES="etc/netplan etc/network etc/NetworkManager/system-connections etc/systemd/network etc/sysconfig/network-scripts etc/sysconfig/network"
check() { :; }
addrs() { ip -$1 -o addr show scope global | sed -n '/ temporary /d; s/^[0-9]*: *\([^ ]*\) *inet6* \([^ ]*\( peer [^ ]*\)*\).*/\2 dev \1/p'; }
# Le rotte "proto kernel" nascono con gli indirizzi.
routes() { ip -$1 route show | sed '/ proto kernel/d; s/ expires [0-9a-z]*//; s/ linkdown//; s/ dead//; s/ *$//'; }
state() {
mkdir -p "$1" || return 1
ip -o link show up | sed 's/^[0-9]*: \([^:@]*\).*/\1/' >"$1/link"
for v in 4 6; do addrs $v >"$1/addr$v"; routes $v >"$1/route$v"; done
! on NetworkManager || nmcli -t -f UUID connection show --active | sort >"$1/nm"
[ -s "$1/link" ]
}
keep() { copy && state "$D/stato"; }
apply() { (umask 022; exec /bin/sh -e "$D/nuovo"); }
# Righe che ci sono in $1 e non in $2.
only() { grep -Fxv -f "$2" "$1"; }
put() {
bad=
paste || bad=1
rm -rf "$D/adesso"
state "$D/adesso"
[ -z "$moved" ] && [ -z "$bad" ] && [ "$(cd "$D/stato" && cat *)" = "$(cd "$D/adesso" && cat *)" ] && return 0
a=$D/stato
if has netplan && [ -n "$(ls "$R/etc/netplan")" ]; then netplan apply
elif on NetworkManager; then
nmcli connection reload
[ ! -e "$a/nm" ] || while read -r u; do nmcli connection up uuid "$u"; done <"$a/nm"
elif on systemd-networkd; then systemctl restart systemd-networkd
elif [ -n "$moved" ]; then systemctl restart networking; fi </dev/null
while read -r l; do ip link set dev "$l" up; done <"$a/link"
for v in 4 6; do
while read -r l; do ip -$v addr replace $l; done <"$a/addr$v"
# Due giri: una rotta può passare da un'altra che viene dopo.
for _ in 1 2; do while read -r l; do ip -$v route replace $l; done <"$a/route$v"; done
addrs $v >"$D/a"; routes $v >"$D/r"
only "$D/r" "$a/route$v" | while read -r l; do ip -$v route del $l; done
only "$D/a" "$a/addr$v" | while read -r l; do ip -$v addr del $l; done
done
addrs 4 >"$D/a"; routes 4 >"$D/r"
[ -z "$bad" ] && [ -z "$(only "$a/addr4" "$D/a")$(only "$a/route4" "$D/r")" ]
}

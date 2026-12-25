# R: radice del sistema, vuota sul serio. In /run nulla sopravvive a un riavvio.
D=$R/run/shellhen-ritorno
U=shellhen-ritorno
# Finché c'è, nessuno ha deciso; è di questa modifica soltanto.
P=$D/pronto.$id
has() { command -v "$1" >/dev/null 2>&1; }
say() { printf '%s\n' "$@"; exit 0; }
on() { systemctl is-active --quiet "$1"; }
# Il contenuto di un file, o di tutti quelli di una cartella.
tree() {
if [ -d "$1" ]; then (cd "$1" && {
find . -type f -exec cksum {} + | sort
find . -type l -exec sh -c 'for x do printf "%s " "$x"; readlink "$x"; done' sh {} + | sort
})
else cksum <"$1"; fi
}
same() { [ "$(tree "$1")" = "$(tree "$2")" ]; }
# Il primo link tra i $FILES che porta altrove: tornerebbe il link, non il contenuto. Vanno bene i
# file dei pacchetti e gli script che i pacchetti collegano in /etc/network.
astray() {
for p in $FILES; do find "$R/$p" -type l; done | while IFS= read -r x; do
case $x in "$R"/etc/network/if-*.d/*) continue;; esac
t=$(readlink -f "$x") || t=
case $t in /dev/null|"$R"/run/*|"$R"/usr/*|"$R"/lib/*|"$R"/sbin/*) continue;; esac
for p in $FILES; do case $t in "$R/$p"|"$R/$p"/*) continue 2;; esac; done
printf '%s\n' "${x#"$R"}"
break
done
}
# Per firewall e rete: una copia di tutti i file di $FILES.
copy() {
x=$(astray); [ -z "$x" ] || end @link "$x"
for p in $FILES; do
[ -e "$R/$p" ] || [ -L "$R/$p" ] || continue
mkdir -p "$D/file/${p%/*}" && cp -a "$R/$p" "$D/file/$p" || return 1
done
}
# Rimette i file; quelli di prima se ne vanno solo quando la copia intera è lì accanto.
paste() {
moved=
for p in $FILES; do
a=$D/file/$p; b=$R/$p
if [ -e "$a" ] || [ -L "$a" ]; then
if [ -L "$a" ] || [ -L "$b" ]; then [ "$(readlink "$a")" = "$(readlink "$b")" ] && continue
else [ -e "$b" ] && same "$a" "$b" && continue; fi
moved=1
rm -rf "$b.shellhen"
cp -a "$a" "$b.shellhen" || { rm -rf "$b.shellhen"; return 1; }
rm -rf "$b" && mv "$b.shellhen" "$b" || return 1
elif [ -e "$b" ] || [ -L "$b" ]; then
moved=1
rm -rf "$b" || return 1
fi
done
}

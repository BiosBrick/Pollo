# Com'è finita lo dice un segno: la cartella che manca, da sola, non distingue nulla.
seen() {
for x in guasto tenuto tornato; do [ ! -e "$D-$x.$id" ] || say @$x; done
}
seen
[ ! -e "$D" ] || say @attesa
# Può essere finito tra uno sguardo e l'altro.
seen
say @nulla

# Modifica sicura

Progetto breve per la issue 23: SSH, firewall, rete, sudo e nginx, con il ritorno automatico.

## Il giro

| Passo | Dove | Che cosa succede |
| --- | --- | --- |
| Copia | server | Lo stato di adesso va in `/run/shellhen-ritorno`, leggibile solo da root |
| Prova | server | `sshd -t` o `visudo -c` sul testo nuovo, prima di toccare qualcosa |
| Ritorno | server | `systemd-run --on-active` programma il ripristino |
| Modifica | server | Si scrive il file, si prova la configurazione intera (`sshd -t`, `visudo -c`, `nginx -t`) e si ricarica il servizio; oppure si eseguono i comandi mostrati |
| Ingresso | computer | Una connessione **nuova**, dal primo jump host in poi, aperta solo quando il server dice che la modifica è finita e riuscita. Se la linea cade prima, l'app rientra per aspettare la fine, poi apre un'altra connessione per la prova |
| Conferma | server | Dalla connessione nuova, come amministratore, si annulla il ritorno |

Un pezzo di configurazione, come un file di `sshd_config.d` o di nginx, non si può provare da solo: si prova appena scritto, con il ritorno già programmato e prima di ricaricare il servizio.

Se qualcosa va storto l'app chiede subito il ritorno; se non può, lo fa il server allo scadere del tempo. Conferma e ritorno si contendono lo stesso file con `mv`: vince uno solo.

Chi vince lascia un segno, `/run/shellhen-ritorno-tenuto.*` oppure `-tornato.*`. L'app dice com'è finita solo da lì, anche se una risposta si perde; senza nessun segno, per esempio dopo un riavvio, dice che non lo sa.

## Perché regge

- Ritorno e modifica sono servizi di systemd, non figli della connessione: continuano se cade la linea, si chiude l'app o si spegne questo computer.
- Finito il lavoro la cartella si elimina, insieme al segno se l'app è riuscita a leggerlo, e i servizi temporanei spariscono da soli. Se il ripristino non riesce la copia resta in `/run/shellhen-ritorno-guasto.*`, e l'app lo dice.
- Una modifica alla volta per server.

## Che cosa torna com'era

- **File**: il contenuto; proprietario e permessi non cambiano. Poi si ricarica il servizio che era acceso; uno spento resta spento.
  Il ritorno scrive nel file di partenza, da una cartella chiusa: se al suo posto trova un link non lo segue, e dice dov'è la copia.
- **Firewall**: i file di ufw, firewalld, nftables e iptables, i loro servizi accesi o spenti, e le regole attive di iptables e nftables. Se firewalld ha regole provvisorie, che un ricaricamento perderebbe, la modifica non parte.
- **Rete**: i file di netplan, NetworkManager, systemd-networkd, ifupdown e network-scripts, poi interfacce accese, indirizzi e rotte della tabella principale.

## Limiti

- Se un file di firewall o di rete è un link verso un file che la copia non comprende, la modifica non parte. Fanno eccezione i file dei pacchetti, `/dev/null` e gli script di `/etc/network/if-*.d`.
- Per SSH serve un servizio acceso tra `ssh.socket`, `sshd` e `ssh`: senza, la prova non direbbe nulla.
- Funziona su Debian, Ubuntu e famiglia Red Hat, con systemd. Altrove l'app dice che non può proteggere.
- Se il **server** si riavvia prima della conferma, il ritorno si perde insieme a `/run`.
- Non tornano da soli: gli ipset, le regole di `ip rule`, le tabelle di rotte secondarie, i pacchetti installati e ciò che un comando cambia fuori dalle aree elencate.
- Se cambia l'indirizzo del server la connessione nuova non lo trova, e tutto torna com'era. Per una porta SSH diversa si indica quella da provare.

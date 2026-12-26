# Usare il catalogo della squadra

Una persona tiene l'elenco dei server in un posto comune, e ognuno lo legge da lì. Ognuno entra con il proprio accesso.

## Collegare un catalogo

1. Apri **Impostazioni**, poi **Copie di sicurezza**. Accanto a **Catalogo della squadra** premi **Apri…**.
2. Scrivi un nome e scegli **Da dove** arriva: un file, un file in un repository Git, un indirizzo https o ciò che scrive un comando.
3. Premi **Salva e controlla**. Vedi che cosa si aggiunge, cambia o viene tolto.
4. Premi **Aggiorna il catalogo**. Le connessioni compaiono in una cartella con il nome del catalogo.
5. Clic destro sul nome della cartella, poi **Valori della cartella…**: lì scegli la tua identità, una volta per tutte.

## Che cosa si può leggere

- Un elenco CSV con una riga di titoli, per esempio `nome,indirizzo,porta,utente,cartella`.
- Un inventario Ansible in formato INI. Per gli altri inventari scegli **Ciò che scrive un comando** e scrivi `ansible-inventory --list`.
- Un file `ssh_config`, un file di Shellhen o di un altro programma.
- Un elenco JSON con `name`, `host`, `port` e `user` per ogni server. Anche un comando del tuo fornitore può scriverlo.

## Che cosa resta tuo

- Identità, password, chiavi, preferiti e tunnel.
- Utente, ambiente, note ed etichette che hai cambiato tu.
- Una connessione tolta dal catalogo che ha qualcosa di tuo, o che serve da jump host a un'altra o a una cartella: resta, e diventa tua. Se di tuo c'è solo la password salvata si toglie con lei, e prima di aggiornare lo vedi.

## Che cosa non si prende mai

Un catalogo non può avviare programmi, usare le tue chiavi o abbassare i controlli. Comandi, variabili, tunnel, chiavi, inoltro dell'agent e finestre grafiche si lasciano fuori, e lo vedi prima di aggiornare. Una connessione S3, WebDAV o FTP del catalogo usa sempre TLS: quella in chiaro la scegli solo tu. Se un server cambia indirizzo, la password salvata e l'identità non passano a quello nuovo.

## Gli aggiornamenti

- Niente cambia senza il tuo sì. Con **Controlla a ogni avvio** ricevi solo un avviso.
- Un comando parte soltanto quando premi **Controlla**.
- Se la sorgente non risponde, è vuota o ha righe che non si leggono, le connessioni che hai restano.
- Git usa gli accessi già pronti su questo computer. Se chiede una password, il controllo si ferma con un errore: prova prima con il programma git.

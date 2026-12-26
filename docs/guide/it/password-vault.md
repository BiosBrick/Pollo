# Scegliere dove stanno le password

Di solito le password salvate stanno nel portachiavi del sistema. Puoi spostarle in una cassaforte con una password principale, oppure prenderle dal gestore di password che usi già.

## Usare la cassaforte

La cassaforte è un file cifrato su questo computer. Serve dove il portachiavi non c'è, o se vuoi un blocco in più.

1. Apri Impostazioni e cerca **Dove stanno le password**.
2. Premi **Sposta nella cassaforte…** e scegli una password principale di almeno 12 caratteri.
3. Shellhen copia ogni voce, la rilegge e solo dopo la toglie dal portachiavi.

> Nessuno può recuperare la password principale. Se la dimentichi, le password salvate vanno scritte di nuovo, e versioni dei file e cronologia già salvate non si leggono più.

Per tornare indietro premi **Riporta nel portachiavi…**.

## Quando si blocca

- Dopo 15 minuti senza usare Shellhen. Il tempo si cambia in **Blocca se non uso Shellhen**.
- Quando il computer si sospende: su macOS prima, su Windows e Linux al risveglio.
- Quando premi **Blocca ora** e quando chiudi l'app.

Se una connessione ha bisogno di una password, compare la domanda per sbloccarla. Con **Non ora** puoi scrivere la password a mano. Le connessioni già aperte continuano, ma S3, WebDAV e FTP hanno bisogno della password anche dopo: una copia in corso può fermarsi e aspettare lo sblocco. I tunnel e le riconnessioni automatiche invece non chiedono nulla e si fermano. I comandi di un agente AI aspettano lo sblocco: con **Non ora** non partono.

Lo sblocco con Touch ID o Windows Hello non c'è ancora.

## Usare un gestore di password

Funziona con 1Password, gopass, pass e con Bitwarden tramite `rbw`. Serve il loro programma da riga di comando, già installato e collegato al tuo account.

1. Apri **Modifica** su una connessione, poi **Accesso**. Oppure apri un'identità.
2. In **Gestore di password** premi **Scegli…**.
3. Scrivi la **Voce della password**. Per 1Password è un indirizzo come `op://Server/web/password`.
4. Se il server chiede un codice, scrivi anche la **Voce del codice a due fattori**.

Shellhen chiede la password al gestore ogni volta che si connette, e non la salva. La chiede anche quando un agente AI deve eseguire un comando, per coprirla nelle risposte. **Esporta tutto** non comprende queste scelte: su un altro computer vanno rifatte.

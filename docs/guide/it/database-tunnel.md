# Aprire un database del server

Di solito un database risponde solo dall'interno del server. Un tunnel lo porta sul tuo computer dentro la connessione SSH, senza aprirlo a internet.

![La finestra per creare un tunnel, con PostgreSQL già scelto](database-tunnel.webp)

## Aprire il tunnel

1. Salva prima una connessione SSH al server.
2. Nella barra a sinistra scegli **Tunnel**, poi **Tutti i tunnel**.
3. Premi **Nuovo tunnel…**. Se hai più server, scegli quale e premi **Continua**.
4. Lascia **Verso il server** e premi il nome del database, per esempio PostgreSQL. Se la porta è diversa, scrivila.
5. Lascia vuota **Porta in ascolto**: ne viene scelta una libera.
6. Premi **Avvia**.

## Collegare il tuo programma

1. Accanto al tunnel premi **Copia indirizzo**: è qualcosa come `127.0.0.1:54321`.
2. Nel programma per i database scrivi `127.0.0.1` come server e l'altro numero come porta.
3. Usa il nome utente e la password del database, non quelli del server.

Il tunnel resta aperto finché Shellhen è in funzione. Con **Con l'app** si riapre da solo a ogni avvio.

> Finché il tunnel è aperto, lo può usare ogni programma di questo computer. Quando hai finito premi **Ferma**.

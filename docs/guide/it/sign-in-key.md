# Entrare con una chiave

Una chiave sostituisce la password del server. Sono due file: quello privato resta sul tuo computer, quello pubblico va sul server.

![La pagina delle chiavi SSH, con una chiave pronta da installare](sign-in-key.webp)

## Creare la chiave

1. In alto a destra premi il simbolo della chiave, **Chiavi SSH**.
2. Premi **Nuova chiave…** e lascia il nome proposto.
3. Scegli una passphrase: protegge la chiave se qualcuno copia il file. Poi premi **Crea**.

## Metterla sul server

1. Entra nel server come hai sempre fatto, con un terminale.
2. Torna in **Chiavi SSH** e premi **Installa su un server…**.
3. Scegli il server e premi **Installa**.
4. Chiudi la scheda e riapri la connessione: ora Shellhen prova la chiave prima della password.

## Se hai già una chiave

1. Clic destro sulla connessione, poi **Modifica…**.
2. In **Accesso** scegli **File di chiave** e indica il file. Vanno bene anche i `.ppk` di PuTTY.
3. Premi **Salva**.

> Non mandare mai a nessuno il file privato. Se un fornitore chiede una chiave, vuole quella pubblica: la copi con **Copia pubblica**.

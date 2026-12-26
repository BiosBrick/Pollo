# Aprire il desktop di un PC Windows

Lo schermo del PC si apre in una scheda, con la tastiera, il mouse e le scorciatoie. Funziona con il Desktop remoto di Windows (RDP).

## Preparare il PC

1. Sul PC attiva "Desktop remoto" nelle impostazioni di sistema. Serve un'edizione Pro, Enterprise o Server.
2. Segna il nome o l'indirizzo del PC e l'utente con cui entri.

## Aprirlo

1. Crea una connessione di tipo RDP con l'indirizzo e il nome utente. Per un utente di dominio scrivi `DOMINIO\utente`.
2. La prima volta Shellhen mostra il certificato del PC. Se puoi, confronta l'impronta SHA-1 con quella che si legge sul PC, poi premi **Mi fido, connetti**.
3. Scrivi la password. Con **Ricorda nel portachiavi** non verrà più chiesta.

Se cambi la misura della finestra, lo schermo del PC si adatta quando il server lo permette; altrimenti si rimpicciolisce.

## Copiare e incollare

Gli appunti non sono condivisi da soli. **Invia appunti** mette sul PC il testo che hai copiato qui, e poi lo incolli lì. **Copia dal server** porta qui il testo copiato sul PC.

## Se qualcosa non va

- Un tasto scrive un carattere sbagliato: in **Modifica**, **Avanzate**, **Tastiera** scegli la stessa disposizione impostata sul PC.
- Il PC si raggiunge solo attraverso un altro server: in **Avanzate** scegli quel server in **Passa da (jump host)**.
- Serve l'audio del PC, che nella scheda non c'è: in **Avanzate**, alla voce **Dove si apre**, scegli **Programma del sistema**. Si apre il client di Windows, Windows App sul Mac o FreeRDP su Linux.

> Il certificato di Windows si rinnova da solo circa ogni sei mesi, e allora Shellhen si ferma e chiede. Se nessuno sa del cambio, non connetterti.

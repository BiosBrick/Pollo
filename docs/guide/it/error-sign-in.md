# Accesso negato

Il server risponde, ma non accetta il nome utente, la password o la chiave.

## Che cosa fare

1. Clic destro sulla connessione, poi **Modifica…**. In **Connessione** controlla **Nome utente**: sui server a noleggio spesso è `root`, `ubuntu` o `debian`.
2. In **Accesso** scrivi di nuovo la password. Quella di SSH può essere diversa da quella del pannello del fornitore.
3. Se entri con una chiave, controlla che la parte pubblica sia sul server, per lo stesso utente: vedi [Entrare con una chiave](sign-in-key.md).
4. Se il server accetta solo le chiavi, la password non basterà mai. Chiedi a chi lo gestisce di aggiungere la tua.

## Per capire di più

Clic destro sulla connessione, poi **Connetti mostrando ogni passo**: il terminale dice quali chiavi ha provato e quali metodi accetta il server.

> Quelle righe contengono indirizzi e nomi utente. Toglili prima di mandarle a qualcuno.

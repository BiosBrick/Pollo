# Far lavorare un agente AI

Un agente AI chiede un comando, tu lo leggi e decidi. Password, chiavi e indirizzo restano in Shellhen. Per ora funziona su macOS e Linux.

## Collegare l'agente

1. Dalla pagina delle connessioni premi **Agenti AI**.
2. Accendi la connessione che serve e scegli il **Nome per l'agente**: è l'unica cosa che vedrà di quel server. In produzione c'è una conferma in più.
3. Apri **Collegare un agente** e copia il testo nella configurazione dei server MCP del programma che usi.
4. Riavvia quel programma, se lo chiede. Quando l'agente usa Shellhen, il suo nome compare nella pagina.

## Rispondere

1. Leggi il comando per intero, con gli avvisi sotto.
2. Premi **Rifiuta** oppure **Esegui una volta**.
3. Per i comandi che guardano soltanto puoi premere **Sì, e permetti le letture**: per un'ora, su quella connessione, quell'elenco parte senza chiedere. In produzione si chiede sempre.
4. Se la cassaforte è bloccata, compare la domanda per sbloccarla: con **Non ora** il comando non parte.
5. Nell'elenco sotto apri un comando per leggere **Ciò che ha ricevuto l'agente**.

**Ferma tutto** interrompe i comandi, scollega gli agenti e spegne le connessioni. Chiudere la scheda fa lo stesso. I comandi restano in una registrazione, da cui puoi fare una guida.

> Un server può contenere frasi scritte per ingannare l'agente. Approva solo i comandi che capisci e che ti aspetti.

## Che cosa può leggere l'agente

- La risposta di ogni comando approvato, fino a 32 KB. Se usa un servizio su internet, può mandarla lì.
- L'indirizzo, l'utente e le password della connessione, gli indirizzi IP e i segreti riconosciuti sono coperti. Qualcosa può sfuggire: non approvare la lettura di file con password.

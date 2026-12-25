# Ripetere una guida su altri server

Progetto breve per la issue 24, scritto prima del codice.

## Regole

1. Si eseguono solo i comandi registrati, o quelli che la persona corregge a mano. Il modello AI non sceglie, non aggiunge e non riordina nulla.
2. Prima di ogni esecuzione il comando si vede per intero, con i valori del server a cui è diretto. Solo le password restano coperte, e si vede dove vanno.
3. Un passo è riuscito se finisce con lo stesso codice della registrazione (0 per le guide vecchie). Il testo non basta a fermarsi, perché date e misure cambiano sempre: le due risposte si vedono vicine, e nel resoconto è segnato se un controllo risponde in modo diverso dal primo server.

## Il giro

1. **Preparare.** Dalla guida si scelgono i server, si tolgono o correggono passi, si trasformano nomi e indirizzi in variabili.
2. **Primo server, un passo alla volta.** Ogni passo parte con un clic. Accanto: che cosa era atteso e che cosa è arrivato.
3. **Se finisce in modo diverso** ci si ferma: riprova, cambia, salta, rinuncia. Una correzione fatta qui vale anche per gli altri server. Un passo saltato qui non lo ha provato nessuno: sugli altri si chiede.
4. **Gli altri** partono solo se il primo è arrivato in fondo, dopo aver visto l'elenco esatto dei comandi di ognuno. Si usano le ondate della Flotta, quattro server alla volta. Chi si ferma chiede, gli altri della stessa ondata continuano; l'ondata dopo aspetta.
5. **Resoconto** per ogni server, da esportare.

In produzione si chiede a ogni passo; un comando rischioso (`risks` in `risks.ts`, le stesse regole di guide, controllo dei server e Spiega) chiede su ogni server.

## Variabili

Si scrivono `‹nome›`, come il `‹segreto›` che le registrazioni mettono al posto delle password. Non `{{nome}}`: è anche la sintassi di `docker --format`. `‹server›` e `‹utente›` si riempiono da soli; le altre hanno un valore per tutti o uno per server.

Il valore è sempre testo, mai un pezzo di comando: si protegge secondo il punto in cui cade (fuori da virgolette, tra apici, tra virgolette, dentro un heredoc). Dove non è certo, come in un conto `$(( ))` o in un `case` dentro `"$( )"`, un valore con spazi o simboli non si inserisce: il passo si corregge a mano. Le password si scrivono al momento e non si salvano; restano in memoria finché l'app è aperta, per coprirle se ricompaiono.

## Sul server

Una shell sola per tutta la guida (`replay.rs`), così `cd` e `export` valgono anche nei passi dopo. I comandi le arrivano sullo standard input, non come argomenti. Ha un terminale muto, perché `sudo` possa chiedere la password: la domanda si riconosce da un segno casuale, diverso a ogni passo (`SUDO_PROMPT`), e la risposta passa dalla stessa finestra della modalità amministratore. I programmi leggono da `/dev/null`. Se la shell si chiude, prima di riprendere si dice che cartella e variabili sono perse: il passo non parte da solo in un posto sbagliato.

Le versioni di `sudo` che scrivono una domanda propria, e `doas`, si riconoscono solo dal testo, che chiunque può imitare: lì la password ricordata non parte da sola e si chiede ogni volta. Ciò che resta nel terminale senza essere letto si scarta prima del comando seguente.

Interrompere un passo, il tempo scaduto e una password annullata chiudono la shell: le righe rimaste del passo non partono, e quello dopo avvisa che cartella e variabili sono perse.

Chiudendo la scheda il passo in corso si ferma, come con Ctrl+C e poi con un segnale, e solo dopo si chiude la connessione. Uscire dalla modalità amministratore vale anche qui: la password si chiede di nuovo.

## Passi che non si possono ripetere da soli

Editor, programmi a schermo intero, shell aperte dentro la shell, comandi che fanno domande o non finiscono mai: `interactive.ts` li riconosce dal testo e spiega che cosa fare (per esempio aggiungere `-y`). Non partono senza un clic su quel passo. È un elenco: un programma sconosciuto che aspetta una risposta si nota mentre lavora, e si può interrompere.

## Script

La stessa preparazione si esporta come script bash: chiede le variabili, si ferma ai comandi rischiosi, lascia come commento i passi interattivi e controlla il codice di ognuno.

# Dove stanno i segreti

Progetto breve per la issue 12: portachiavi, cassaforte cifrata o gestore di password. **Deve ancora leggerlo una persona esperta di sicurezza**: va fatto prima della prima versione che lo contiene.

## Una porta sola

Tutto passa da `secrets.rs`: password, passphrase, password dei proxy, la chiave che cifra versioni, cronologia e ritratti (`past.rs`) e la passphrase del file comune ai propri computer (`devices.rs`). Il posto è uno per tutti, scritto in `secrets.json`: portachiavi (come prima) o cassaforte. Non sta nelle impostazioni, così un file importato non lo cambia.

## La cassaforte

`vault.json`, formato 1, in `vault.rs`:

| Parte | Scelta |
| --- | --- |
| Chiave | Argon2id, 64 MiB, 3 passate, 4 corsie, sale nuovo a ogni password (seconda raccomandazione della RFC 9106) |
| Cifratura | AES-256-GCM su tutto l'elenco, nomi compresi, con un numero casuale nuovo a ogni scrittura |
| Autenticati, in chiaro | Versione, algoritmo, costi e sale |
| Scrittura | File temporaneo nella stessa cartella, sincronizzato, poi rinominato. Un blocco tra processi evita due scritture insieme |
| Password principale | Almeno 12 caratteri. Non si conserva e non si recupera |

Una versione che non si conosce, o costi fuori dai limiti, fermano la lettura con un messaggio. Le librerie sono quelle di RustCrypto (`argon2`, `aes-gcm`, `zeroize`).

## Da un posto all'altro

1. Si leggono tutte le voci. Se una non si legge ci si ferma, e non è cambiato nulla.
2. Si scrivono nel posto nuovo e si rileggono, confrontandole.
3. Si cambia la scelta in `secrets.json`.
4. Solo ora si tolgono da quello vecchio. Una che non si toglie resta in un elenco, e si riprova all'avvio e a ogni sblocco. Ciò che è in quell'elenco non vale più: tornando al portachiavi, per chi legge non c'è.

Tornando al portachiavi, le voci entrano in quell'elenco prima di essere copiate: se ci si ferma a metà vale la cassaforte, e una copia rimasta di là non riporta ciò che intanto si è eliminato.

Interrotto in un punto qualsiasi, vale ancora il posto di prima o già quello nuovo, mai uno a metà. Se `secrets.json` si perde e la cassaforte c'è, vale la cassaforte.

Dove il portachiavi non c'è si può continuare senza leggerlo, ma solo dopo una domanda che dice che cosa si perde. Una voce non letta vale di nuovo tornando al portachiavi, se intanto non è stata cambiata o eliminata.

## A quale server appartiene

Una password è del posto per cui è stata salvata: indirizzo, jump host e proxy (`places` in `identity.rs`). Chi porta altrove una connessione la toglie prima di scrivere; chi si collega con dati di prima, come una scheda che si riconnette, non riceve quella di adesso e non salva la sua (`own_secrets` in `lib.rs`).

## Quando si blocca

- Dopo un tempo senza usare l'app: 15 minuti, o quanto sceglie la persona.
- Alla sospensione: su macOS prima, con l'avviso del sistema; su Windows e Linux al risveglio, quando l'orologio ha fatto un salto.
- A mano, e chiudendo l'app: sbloccata vale solo per quel processo.

Da sbloccata resta in memoria la chiave, non le password: il file si decifra a ogni lettura. Fanno eccezione S3, WebDAV e FTP, che hanno bisogno della password a ogni richiesta o collegamento: la tengono finché sono aperti (`Held` in `ssh.rs`). Bloccando si cancellano anche quelle, insieme alla chiave, le password scritte a mano per le riconnessioni, quelle di amministratore, la cronologia aperta e le connessioni eliminate che si potevano ancora annullare.

Chi ha bisogno di un segreto e la trova bloccata fa comparire una domanda sola, e aspetta (`unlock.rs`). "Non ora" fa andare avanti senza: la password si può scrivere a mano. Tunnel e riconnessioni automatiche non chiedono nulla e non aspettano. Le connessioni già aperte continuano; S3, WebDAV e FTP rileggono la password appena serve, quindi fanno la stessa domanda, e chi rinuncia chiude la connessione.

Le connessioni accese per un agente AI tengono in memoria le loro password, anche quelle di un gestore, perché vanno riconosciute e coperte nelle risposte (`guests.rs`). Bloccando si dimenticano, e nessun comando parte senza lo sblocco: né una lettura già permessa, né su una connessione già aperta. Un comando già partito finisce, e la sua risposta si copre lo stesso.

I segreti si leggono solo quando il server li chiede: con ssh-agent o una chiave senza passphrase non si sblocca niente. S3, WebDAV e FTP la vogliono sempre, se la connessione ha un utente.

## I gestori di password

Elenco chiuso in `managers.rs`: 1Password (`op`), gopass, pass, Bitwarden con `rbw`. Shellhen avvia il programma del gestore con argomenti fissi, senza shell, mentre si connette; ciò che risponde non viene salvato né tenuto per la volta dopo. Fanno eccezione le connessioni accese per un agente AI, qui sotto. Vale anche per il codice a due fattori, una volta sola per accesso.

`references.json` dice quale voce usare per quale connessione. Non è un segreto, ma non si esporta e non si importa: un file ricevuto non può scegliere una voce di questo computer.

Restano fuori i gestori che vorrebbero la propria password principale o una chiave di sessione da Shellhen, come `bw` e KeePassXC.

## Limiti

- Mancano Touch ID e Windows Hello: si sblocca solo con la password principale.
- Su Windows e Linux la chiave resta in memoria durante la sospensione.
- Ciò che si scrive in una finestra passa dalla pagina, che non può cancellare la propria memoria; lo stesso vale per le copie fatte dalle librerie di rete durante l'accesso. Si accorcia il tempo, non si promette zero.
- Un lavoro già partito, come una copia che conserva le versioni, finisce con la chiave che ha. Lo stesso vale per una richiesta S3 o WebDAV già partita.
- Un programma che gira con lo stesso utente può leggere ciò che si usa mentre è sbloccata.
- I comandi dei gestori seguono la loro documentazione pubblica e sono provati con programmi finti, non ancora con quelli veri.

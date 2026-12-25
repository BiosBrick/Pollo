# Che cosa è protetto, e che cosa no

Questa pagina dice da che cosa Shellhen cerca di proteggerti, dove sono i confini e che cosa resta fuori. Ogni affermazione descrive il codice di questa versione.

> Shellhen è un programma beta. Nessuno al di fuori del progetto ne ha ancora verificato la sicurezza.

## Che cosa si protegge

- Le password, le passphrase e le chiavi private.
- Ciò che scrivi e ricevi dai server.
- I file di questo computer e quelli dei server.
- L'elenco dei tuoi server.

## Da chi

- Da chi controlla la rete e finge di essere il tuo server.
- Da chi legge i file di Shellhen, per esempio in una copia di sicurezza.
- Da un server che manda dati fatti apposta per ingannare il programma.
- Da chi ti manda un file da importare o un collegamento.

## I segreti

- Password e passphrase si salvano quando le scrivi in una connessione o scegli di ricordarle: nel portachiavi del sistema oppure, se la scegli, nella cassaforte.
- La cassaforte è un file cifrato e autenticato (AES-256-GCM), con una chiave ricavata dalla tua password principale (Argon2id). La password principale non si conserva. Da sbloccata restano in memoria la chiave, le password delle connessioni S3, WebDAV e FTP aperte, che le usano di continuo, e quelle delle connessioni accese per un agente AI, da coprire nelle risposte. Quando si blocca si cancellano; una richiesta già partita finisce con ciò che ha.
- La cassaforte si blocca dopo un tempo che scegli e quando il computer si sospende: su Windows e Linux solo al risveglio, quindi durante la sospensione la chiave resta in memoria.
- Se usi un gestore di password, Shellhen gli chiede il segreto mentre si connette e non lo salva. Lo chiede anche per una connessione accesa per un agente AI, e lo tiene in memoria finché resta accesa o la cassaforte si blocca. Quale voce usare è scritto in un file leggibile, che non si esporta e non si importa.
- Cassaforte e gestori sono nuovi: una persona esperta non li ha ancora controllati.
- La parte del programma che disegna le finestre non ha un comando per rileggere i segreti di SSH, RDP, S3, WebDAV e FTP. Fa eccezione la password di VNC, che le serve per collegarsi.
- Le connessioni, le identità, le ricette e le impostazioni sono file leggibili, senza password. Su macOS e Linux li legge solo il tuo utente.
- Le versioni precedenti dei file dei server, la cronologia dei comandi e i dati per confrontare i server sono cifrati, con la chiave insieme alle password salvate.
- La password di amministratore arriva al server solo quando la chiede, mai dentro un comando, e resta al massimo in memoria.
- Uscendo dalla modalità amministratore quella password si dimentica in tutte le connessioni aperte verso lo stesso server salvato, anche nel controllo e nelle guide.
- Una password che scrivi per ripetere una guida non viene salvata, ma sul server fa parte del comando, come quando l'hai registrato.
- Le chiavi esistenti non vengono mai sovrascritte. Una chiave creata senza passphrase non è cifrata.

## Il confine con i server

- L'impronta di ogni server si controlla con `known_hosts`, lo stesso file di OpenSSH. Se è cambiata la connessione si ferma prima dell'accesso, e una riconnessione automatica non può accettarla.
- Con S3, WebDAV e FTP il certificato si controlla con le autorità di cui si fida questo computer. Se un server FTP non offre TLS la password non parte, a meno che tu non abbia scelto la connessione in chiaro. Il tuo sì a una connessione in chiaro vale per quel server raggiunto in quel modo: con un altro jump host o proxy Shellhen lo chiede di nuovo.
- Un Desktop remoto si riconosce dal suo certificato: la prima volta lo confermi tu, poi viene ricordato in un elenco di Shellhen. Se cambia, la connessione si ferma prima di mandare la password.
- In una scheda di Desktop remoto gli appunti passano solo quando premi un pulsante, un testo alla volta. Cartelle, stampanti e microfono di questo computer non sono mai condivisi.
- I metodi di cifratura vecchi sono spenti. Li accendi tu, per una connessione alla volta.
- Con un dispositivo di sicurezza la parte segreta resta nel dispositivo. Il server riceve una firma solo dopo il tuo tocco, se la chiave lo chiede, e il PIN non passa mai da Shellhen.
- Il server non può usare le tue chiavi con ssh-agent né aprire finestre grafiche qui, se non accendi queste funzioni.
- I tunnel che apri qui rispondono solo a questo computer, ma a tutti i suoi programmi.
- Un programma del server può scrivere nei tuoi appunti solo se accendi la funzione e lo permetti a quel server. Leggerli non può mai.
- Dal terminale si aprono solo indirizzi web, con un tuo clic.

## I comandi che partono da Shellhen

- Il controllo dei server usa sempre gli stessi comandi, che leggono soltanto e che puoi vedere prima. I rimedi vengono scritti nel terminale: l'Invio resta a te.
- Anche un comando ripreso dalla cronologia viene solo scritto.
- Una guida si ripete solo sui server che scegli. Sul primo ogni passo aspetta un tuo clic; sugli altri si chiede per i passi rischiosi riconosciuti, per quelli finiti in modo diverso e per ogni passo in produzione.
- La modifica sicura mostra prima che cosa cambia, poi la applica come amministratore. Il ritorno è programmato sul server: scatta anche se l'app si chiude, ma si perde se il server si riavvia prima della conferma.
- Durante una modifica sicura la copia di prima sta sul server, dove la legge solo root. Alla fine viene eliminata; resta solo se il ripristino non riesce, e Shellhen dice dove.

## Il confine tra finestre e motore

- La finestra non carica pagine o programmi da internet. Reti, file, portachiavi e cassaforte li usa solo il motore.
- La finestra può chiedere al motore solo i comandi di un elenco chiuso. Un controllo automatico si ferma se l'elenco contiene un comando o un permesso che non serve.
- Quei comandi bastano a fare ciò che fai tu: aprire terminali, eseguire comandi sui server, leggere cartelle, copiare file. Chi prendesse il controllo della finestra avrebbe gli stessi poteri.

## File importati e collegamenti

- Le password nei file di altri programmi non vengono lette.
- Una connessione che arriva da un file non prende le identità di questo computer. Se importi tutto, le tiene solo dove le usavi già per lo stesso server. Se il file porta una tua connessione su un altro server, o la fa passare da un altro jump host o proxy, la sua password salvata viene tolta.
- Un file importato non accende i metodi vecchi, gli appunti condivisi o un programma esterno per i Desktop remoti. L'inoltro dell'agent e le finestre X11 si vedono nell'elenco prima di importare una connessione; **Importa tutto** non li accende e non toglie una tua connessione dalla produzione.
- La password salvata vale per il server, e per la strada, con cui l'hai salvata. Se `~/.ssh/config` porta altrove una connessione collegata, o torni a una versione precedente con un altro indirizzo, viene tolta. Una scheda aperta prima del cambio non riceve quella nuova.
- Una connessione S3, WebDAV o FTP importata usa sempre TLS: quella in chiaro la puoi scegliere solo tu.
- Un file importato non accende la cronologia dei comandi o i registri automatici, non spegne le versioni dei file e non cambia per quanto tempo si conservano. Vale anche per ciò che hai scelto per una sola connessione. Non dà a un server il permesso di scrivere negli appunti e non toglie la conferma prima di incollare.
- Un tunnel importato non parte da solo con l'app: si apre quando usi la sua connessione.
- Un comando per il proxy, che gira su questo computer, parte solo dopo che l'hai letto per intero e approvato.
- Una ricetta importata si esegue solo dopo averla letta.
- Il file con gli stessi dati per più computer è cifrato con la tua passphrase, che resta con le password salvate. Le password e le chiavi segrete ci entrano solo se lo scegli, e quale voce usare di un gestore di password non ci entra mai. Ciò che arriva da un altro computer e può eseguire comandi, spostare un server, cambiare la strada per raggiungerlo, collegarsi in chiaro, condividere gli appunti o abbassare un controllo aspetta il tuo sì.
- Dal catalogo della squadra si prende solo dove sono i server. Comandi, chiavi, tunnel, inoltro dell'agent, metodi vecchi, appunti condivisi e connessioni in chiaro si ignorano, e ogni aggiornamento si mostra prima.
- Se scegli un comando come sorgente del catalogo, parte su questo computer solo dopo la tua conferma e quando controlli tu.
- I collegamenti `ssh://` e `sftp://` sono spenti. Se li accendi possono portare solo un indirizzo, e Shellhen chiede sempre prima di connettersi.

## Il modello AI

- È facoltativo, gira su questo computer, non apre porte di rete e si ferma quando l'app si chiude, anche di colpo.
- Si scarica quando lo chiedi, da un indirizzo fisso, e il file viene confrontato con un'impronta scritta nel programma.
- Legge i comandi e le risposte dei server, quindi una risposta può influenzare le spiegazioni. I comandi della guida sono sempre quelli registrati.
- Quando spiega un errore riceve il testo con i segreti riconosciuti già coperti, e può proporre comandi. Regole fisse ne scartano alcuni e avvisano su quelli che possono cambiare qualcosa. Nessuno parte da solo: vengono scritti nel terminale se lo chiedi, e l'Invio resta a te.

## Gli agenti AI

- È spento finché non accendi una connessione, una alla volta, e torna spento quando chiudi la scheda o l'app. Per la produzione c'è una conferma in più.
- Non apre porte di rete: il programma dell'agente parla con Shellhen attraverso un canale di questo computer, riservato al tuo utente.
- L'agente vede il nome che scegli, mai password o chiavi, e gli errori che riceve sono frasi fisse.
- Ogni comando si legge per intero e aspetta il tuo sì. Puoi permettere per un'ora un elenco fisso di comandi che guardano soltanto, confrontati carattere per carattere; in produzione si chiede sempre.
- Se la cassaforte è bloccata nessun comando di un agente parte finché non la sblocchi. Uno già partito finisce.
- Nelle risposte sono coperti l'indirizzo, l'utente e le password della connessione, gli indirizzi IP e i segreti riconosciuti. Altro può sfuggire, come il nome della macchina o un dominio.
- Una risposta può contenere ordini scritti per l'agente. Gli arriva segnata come testo non fidato, ma non è una garanzia: per questo la decisione resta a te.
- Ciò che l'agente legge può uscire da questo computer, se usa un servizio su internet.

## Le notizie sulle versioni nuove

- Shellhen chiede una volta se le vuoi. Senza il tuo sì non parte nessuna richiesta.
- Con il tuo sì, al massimo una volta al giorno chiede a GitHub qual è l'ultima versione. La richiesta dice solo "Shellhen": non la tua versione, il tuo sistema, né altro di te o dei tuoi server. Come ogni sito, GitHub vede l'indirizzo della tua rete e l'ora.
- Mostra che cosa cambia e l'indirizzo della pagina. Non scarica e non installa niente.
- Un file importato non può accenderle.

## Che cosa resta su questo computer

- Le registrazioni e i registri automatici sono testo leggibile. I segreti riconosciuti sono coperti, ma qualcuno può sfuggire.
- I risultati della Flotta che salvi sono testo leggibile, con le risposte dei server così come sono arrivate.
- La cronologia dei comandi è spenta finché non la accendi. I segreti riconosciuti sono coperti prima di salvare, ma qualcuno può sfuggire: un comando scritto con uno spazio davanti non viene conservato. I file del server, come la cronologia della shell, non vengono letti.
- Il controllo di un server conserva utenti, porte, servizi, pacchetti, lavori programmati e impronte dei file di configurazione, non il loro contenuto.
- Un file aperto con il tuo editor, o trascinato fuori da Shellhen, lascia per un po' una copia leggibile in una cartella temporanea.
- Il registro degli errori non contiene indirizzi, utenti, password o comandi, e non parte mai da solo.

## Che cosa resta fuori

- Un computer già compromesso: un programma che gira con il tuo utente può fare ciò che fai tu.
- Un server compromesso: vede tutto quello che ci fai, comprese le password che scrivi lì.
- FTP, WebDAV e S3 quando scegli di usarli senza TLS: Shellhen avvisa e chiede, poi tutto viaggia leggibile. Con S3 la chiave segreta non viene inviata.
- Un certificato non valido che accetti tu: Shellhen ricorda quello, e chiede di nuovo se cambia.
- Telnet, che non è cifrato. Anche VNC dipende dai propri metodi, se non passa da un server SSH.
- I programmi esterni: il client del sistema per il Desktop remoto, il server X, l'agent SSH, il tuo editor.
- I comandi che esegui, quelli che approvi per un agente, le ricette che approvi e le guide che ripeti. Gli avvisi sui comandi rischiosi seguono un elenco: un comando senza avviso può fare danni lo stesso.
- I pacchetti non sono firmati con un certificato di Apple o Microsoft.

## Come si controlla

- A ogni modifica: prove automatiche, dati casuali per i lettori di file e risposte, ricerca di vulnerabilità note nelle dipendenze.
- Ogni settimana gli stessi controlli su dati casuali e dipendenze, più a lungo.
- Una verifica fatta da persone esterne è prevista prima della versione 1.0. Non è ancora stata fatta: quando ci saranno, i risultati saranno pubblicati qui.

Hai trovato un problema? Non scriverlo in una segnalazione pubblica: usa la [scheda Security](https://github.com/BiosBrick/Shellhen/security/advisories/new).

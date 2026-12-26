# Dati condivisi

Progetto breve per le issue 14 (i propri computer) e 13 (la squadra). Nessuno dei due usa un server del progetto.

## Gli stessi dati sui propri computer

Un solo file, `shellhen.age`, in una cartella scelta (sincronizzata, di rete, su una chiavetta) o su un proprio server via SFTP. È cifrato qui con [age](https://age-encryption.org/v1) e una passphrase, con il crate `age`.

Dentro c'è il JSON di **Esporta tutto**, con connessioni, identità, ricette e valori delle cartelle, più due parti: `passwords`, solo se scelto, e `sync`, che serve a unire.

### Unire senza perdere nulla

Ogni computer ha un nome casuale e un contatore. Ogni gruppo di campi di una voce porta il segno di chi l'ha cambiato per ultimo, per esempio `a1b2c3d4:12`; `seen` dice fino a che punto ogni computer è già stato visto. Le tre versioni sono quella di qui, quella del file e l'ultima unione, conservata in `devices.json`.

| Qui | Nel file | Risultato |
| --- | --- | --- |
| cambiata | il file non l'ha vista, e il suo segno qui è già noto | vale quella di qui |
| manca | il suo segno qui è già noto | eliminata qui: si elimina |
| manca | segno mai visto | nuova: si aggiunge |
| cambiata | cambiata, nessuno ha visto l'altra | conflitto: si chiede |
| eliminata | cambiata, nessuno ha visto l'altra | conflitto: si chiede |

Non serve sapere quale file ha sostituito quale. Se un servizio di sincronizzazione tiene la copia di un solo computer, l'altro si accorge che il file non ha visto le sue modifiche e le rimette.

Cambiano insieme, perché mescolarli darebbe qualcosa che nessuno ha scritto: indirizzo, porta, protocollo, protezione, cartella di partenza e regione; utente, chiave e identità; jump host e proxy.

### Che cosa chiede un sì

Le modifiche normali passano da sole se il file è in una cartella. Si fermano e si mostrano: i conflitti, le eliminazioni, i comandi che partono connettendosi, l'inoltro dell'agent, X11, i metodi vecchi, una connessione S3, WebDAV o FTP in chiaro, gli appunti condivisi con un Desktop remoto e il suo programma esterno, un'identità di qui su un server nuovo, un cambio di indirizzo o di strada (jump host e proxy, anche quelli della cartella), l'uscita dalla produzione. Con un cambio di indirizzo o di strada la password salvata si toglie.

Se una password di qui non era ancora stata confrontata con il file, per esempio perché **Anche le password** si accende dopo, e nel file ce n'è un'altra, si chiede quale vale.

Non passano mai: l'avvio automatico dei tunnel (se un tunnel cambia altrove, qui smette di avviarsi da solo), le connessioni che seguono `~/.ssh/config`, quelle della squadra, le preferenze di questo computer. Una ricetta arrivata si rilegge prima di usarla.

I segreti passano da `secrets.rs`, compresa la passphrase del file. Con la cassaforte bloccata il giro automatico aspetta in silenzio; quello chiesto dalla persona fa comparire la domanda. La voce di un gestore di password (`references.json`) non entra nel file, e una password del file non ne prende il posto.

### Ordine delle scritture

Prima i dati di qui, poi `devices.json`, per ultimo il file comune, solo se nel frattempo non è cambiato. Interrotto in qualunque punto, il giro dopo riprende senza perdere nulla.

## Il catalogo della squadra

Una sorgente in sola lettura: un file, un file in un repository Git, un indirizzo https, un inventario Ansible in uno di questi posti, o ciò che scrive un comando scelto dalla persona. I formati sono quelli dell'importazione, più l'inventario Ansible (INI, oppure il JSON di `ansible-inventory --list`).

- Ciò che arriva si mostra e aspetta un sì. Tra controllo e sì i dati non si rileggono: vale ciò che si è visto.
- Le connessioni stanno nel catalogo, dentro una cartella della sorgente, con `team` uguale al suo id. Sorgente irraggiungibile, vuota o con righe illeggibili: nessuna viene tolta.
- Dalla sorgente si prendono solo nome, cartella, protocollo, indirizzo, porta, utente, jump host, proxy di rete, cartella di partenza e regione di S3, WebDAV e FTP, ambiente, etichette e note. Il resto si ignora: comandi, variabili, agent, X11, tunnel, metodi vecchi, connessioni in chiaro, appunti condivisi, programma esterno del Desktop remoto, chiavi e identità.
- Utente, ambiente, etichette e note cambiati qui restano come li ha voluti la persona. `team.json` conserva l'ultima versione della sorgente per riconoscerli.
- Una connessione che sparisce dalla sorgente resta, e diventa della persona, se qui è diversa dall'ultima versione della sorgente o se serve da jump host a un'altra connessione o a una cartella. Altrimenti si toglie, con la sua password salvata.
- Un jump host vale solo se è nella stessa sorgente. Altrimenti la connessione si ferma, invece di diventare diretta.
- Se cambia l'indirizzo, o la strada per arrivarci, password salvata e identità non passano al server nuovo. Vale anche per una tua connessione che passa da un jump host della squadra.

`git` si usa senza copiare i file sul disco: si scarica l'ultimo commit in una cartella temporanea e se ne legge un file solo. Niente moduli, hook o filtri. Il comando parte solo quando la persona chiede di controllare.

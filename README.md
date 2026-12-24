# PolloSsh

Client SSH/SFTP per Windows, macOS e Linux. Motore in Rust (`russh`), interfaccia Tauri con `xterm.js`.

## Funzioni

- **Terminali** SSH e locali, a schede e con pannelli divisi. I pannelli di una scheda condividono la stessa connessione, quindi non si ripete l'accesso.
- **Accesso** con ssh-agent (anche Pageant), chiavi, password e codici a due fattori; jump host anche in catena.
- **File** via SFTP: trascina file e cartelle da e verso il Finder o Esplora file, anche sopra una sottocartella, scarica intere cartelle, modifica i file di testo sul posto, permessi, rinomina, elimina.
- **Tunnel** locali, remoti e SOCKS5, riaperti a ogni connessione. In ascolto solo su `localhost`.
- **Scrittura in più terminali** insieme, con avviso sempre visibile.
- **Carico, memoria e disco** del server nella barra di stato (server Linux).
- **Import** da `~/.ssh/config`, ed esportazione delle sessioni senza password.
- **Catalogo delle connessioni**: cartelle e sottocartelle, etichette, ambiente (Sviluppo, Test, Produzione), preferiti, note, recenti, filtri e modifiche su più voci insieme. Verifica quali server rispondono.
- **Guida** che crea una connessione con poche domande in parole semplici.
- **Gestore file a due pannelli**: questo computer a sinistra, il server a destra.
- **Il tuo editor**: apri un file del server con il programma che preferisci; ogni salvataggio torna sul server, con avviso se nel frattempo è cambiato.
- **Sincronizzazione di cartelle** nei due sensi: prima mostra le differenze, poi copia solo ciò che scegli. Non elimina mai nulla.
- **Riconnessione automatica** quando cade la linea.
- **Link nel terminale** (⌘/Ctrl+clic): un `localhost:3000` scritto dal server si apre attraverso un tunnel.
- **Impostazioni**: colori, carattere, cursore, copia alla selezione, editor.
- **Cruscotto del server** (Linux): CPU, memoria, rete, dischi, processi, servizi systemd e container Docker, con log e riavvio, e cartelle che occupano più spazio.
- **Porte del server**: apri nel browser un servizio remoto con un clic, attraverso SSH.
- **Produzione protetta**: conferma prima di incollare più righe, scrivere in più terminali o eliminare file.
- **Palette comandi** (⌘K): ogni azione, sessione e ricetta dalla tastiera.
- **Flotta**: un comando su più server insieme; le risposte uguali vengono raggruppate, così le anomalie saltano all'occhio.
- **Ricette**: comandi riutilizzabili con variabili `{{nome}}`.
- **Chiavi SSH**: creazione Ed25519 e installazione su un server.
- **Desktop remoti**: VNC nell'app; RDP con il client del sistema (Windows App, Connessione Desktop remoto, FreeRDP). Entrambi anche attraverso un jump host.
- **Telnet e porta seriale**.
- **X11 forwarding** verso il server grafico del computer (XQuartz su macOS, un server X su Windows) e inoltro di ssh-agent, entrambi spenti finché non li attivi.
- **Registrazione** del terminale nel formato aperto asciicast.
- **Avviso** quando un'operazione lunga smette di scrivere, e riapertura delle schede precedenti.

## Sicurezza

- Le chiavi dei server sono verificate con `~/.ssh/known_hosts`, lo stesso file di OpenSSH. Se una chiave cambia, la connessione viene rifiutata.
- Password e passphrase stanno solo nel portachiavi del sistema. Le sessioni sono in `PolloSsh/sessions.json`, nella cartella di configurazione dell'utente, senza segreti.

## Scorciatoie

| Azione | macOS | Windows e Linux |
| --- | --- | --- |
| Terminale locale | ⌘T | Ctrl+Shift+T |
| Chiudi pannello | ⌘W | Ctrl+Shift+W |
| Dividi a destra / in basso | ⌘D / ⌘⇧D | Ctrl+Shift+D / E |
| Cerca nel terminale | ⌘F | Ctrl+Shift+F |
| Palette comandi | ⌘K | Ctrl+Shift+K |
| Impostazioni | ⌘, | Ctrl+Shift+I |
| Le tue connessioni | ⌘O | Ctrl+Shift+O |
| Copia / incolla | ⌘C / ⌘V | Ctrl+Shift+C / V |
| Vai alla scheda 1-9 | ⌘1-9 | Ctrl+Shift+1-9 |
| Menu dell'elemento scelto | ⇧F10 | Maiusc+F10 |
| Dimensione testo | ⌘+ / ⌘- / ⌘0 | Ctrl+Shift+= / - / 0 |

## Sviluppo

Servono Rust, Node 20+ e i [prerequisiti di Tauri](https://tauri.app/start/prerequisites/). Su Linux anche `libdbus-1-dev`.

```sh
npm install
npm run tauri dev      # avvio in sviluppo
npm run tauri build    # pacchetti per il sistema corrente
cd src-tauri && cargo test   # su macOS e Linux usa un vero sshd temporaneo
```

I pacchetti si creano sul rispettivo sistema: la CI produce Windows e Linux a ogni push, e anche macOS per i tag `v*` o con avvio manuale. Non sono firmati.

## Licenze e marchi

Le regole sono in [LEGALE.md](LEGALE.md). Dopo aver cambiato le dipendenze esegui `npm run licenze`: si ferma se trova una licenza non ammessa e aggiorna `LICENZE-TERZE-PARTI.txt`.

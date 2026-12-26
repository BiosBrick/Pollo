<div align="center">

<h1><img src="docs/copertina.png" width="100%" alt="Shellhen: terminale, file e controllo dei tuoi server in una sola finestra"></h1>

[![Build](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml) ![Versione 0.1.3](https://img.shields.io/badge/versione-0.1.3-ffd23f?labelColor=17212b) ![Rust](https://img.shields.io/badge/Rust-e5484d?logo=rust&logoColor=white) ![Tauri 2](https://img.shields.io/badge/Tauri_2-2f3e4d?logo=tauri&logoColor=ffd23f) ![TypeScript](https://img.shields.io/badge/TypeScript-3178c6?logo=typescript&logoColor=white) [![Licenza: Apache 2.0](https://img.shields.io/badge/licenza-Apache_2.0-2f3e4d)](LICENSE)

[English](README.md) &nbsp;|&nbsp; **Italiano**

**[Funzioni](#funzioni)** &nbsp;·&nbsp; **[Installazione](#installazione)** &nbsp;·&nbsp; **[Primi passi](#primi-passi)** &nbsp;·&nbsp; **[Scorciatoie](#scorciatoie)** &nbsp;·&nbsp; **[Sicurezza](#sicurezza)** &nbsp;·&nbsp; **[Sviluppo](#sviluppo)**

</div>

<br>

Shellhen riunisce quello che di solito richiede più programmi: terminale SSH, gestore di file, cruscotto dei server e desktop remoti. È pensato per chi sviluppa, per chi amministra server e per chi deve solo caricare un file senza imparare i comandi.

<a href="https://github.com/BiosBrick/Shellhen/raw/main/docs/video.mp4"><img src="docs/video.webp" width="100%" alt="Dimostrazione: i comandi registrati nel terminale diventano una guida spiegata, poi il cruscotto del server e un file trascinato"></a>

<sub>Dimostrazione con dati di esempio. Le spiegazioni sono vere risposte del modello AI locale, registrate su un Mac con Apple Silicon. [Scarica il video a qualità piena](https://github.com/BiosBrick/Shellhen/raw/main/docs/video.mp4).</sub>

> [!WARNING]
> **Shellhen è un software sperimentale in versione beta, fornito "così com'è", senza garanzie di alcun tipo.** Lo usi a tuo rischio. Nei limiti consentiti dalla legge, gli autori non si assumono alcuna responsabilità per danni, perdite di dati, interruzioni di servizio o problemi di sicurezza derivanti dall'uso. Provalo prima su server di prova e conserva copie di backup. Vedi gli articoli 7 e 8 della [licenza](LICENSE).

> [!TIP]
> L'interfaccia è in italiano e in inglese. Segue la lingua del sistema e si cambia dalle Impostazioni.

<table>
<tr>
<td width="33%" valign="top"><img src="docs/icone/terminale.svg" width="44" alt=""><br><br><b>Terminale</b><br>Schede, pannelli divisi e riconnessione automatica.</td>
<td width="33%" valign="top"><img src="docs/icone/file.svg" width="44" alt=""><br><br><b>File</b><br>Trascini, modifichi con il tuo editor e sincronizzi.</td>
<td width="33%" valign="top"><img src="docs/icone/server.svg" width="44" alt=""><br><br><b>Cruscotto</b><br>CPU, memoria, dischi, servizi e container.</td>
</tr>
<tr>
<td width="33%" valign="top"><img src="docs/icone/flotta.svg" width="44" alt=""><br><br><b>Flotta</b><br>Un comando su più server, risposte uguali raggruppate.</td>
<td width="33%" valign="top"><img src="docs/icone/tunnel.svg" width="44" alt=""><br><br><b>Tunnel</b><br>Apri il <code>localhost</code> del server nel tuo browser.</td>
<td width="33%" valign="top"><img src="docs/icone/scudo.svg" width="44" alt=""><br><br><b>Sicurezza</b><br>Password nel portachiavi o in una cassaforte cifrata, nessun account, nessuna telemetria.</td>
</tr>
</table>

## Funzioni

### Tutte le connessioni in ordine

Cartelle, etichette, preferiti e note. I server in produzione si riconoscono dal rosso.

<img src="docs/inizio.png" width="100%" alt="Schermata iniziale: connessioni divise per cartella, con preferiti, etichette e ambiente">

### Terminale

<img src="docs/terminale.png" width="100%" alt="Due terminali divisi con il pannello dei file del server a sinistra">

- Schede e pannelli divisi, SSH o locali. I pannelli di una scheda usano la stessa connessione, senza ripetere l'accesso.
- Riconnessione automatica quando cade la linea e riapertura delle schede precedenti.
- Scrittura in più terminali insieme, con un avviso sempre visibile.
- Link cliccabili (⌘ o Ctrl + clic): un `localhost` scritto dal server si apre attraverso un tunnel.
- Memoria dei comandi, con la durata e cosa è cambiato dall'ultima volta.
- Cronologia dei comandi, se la accendi: li ritrovi dopo mesi per testo, server, data ed esito, e li riscrivi nel terminale senza eseguirli. Scegli per quali connessioni e per quanto tempo.
- Ricerca, registrazione in formato [asciicast](https://docs.asciinema.org/manual/asciicast/v2/) e avviso quando un'operazione lunga smette di scrivere.

### Guide

<img src="docs/guida.png" width="100%" alt="Una guida con passi numerati, spiegazioni, un avviso su una password coperta e i comandi da copiare">

- Premi **Registra**, lavora come sempre, premi **Ferma**: restano comandi, esiti e risposte, con i segreti riconosciuti coperti.
- Trasforma una registrazione in una guida passo per passo, correggila ed esportala in Markdown. I comandi falliti restano fuori e quelli rischiosi hanno un avviso.
- **Ripeti una guida su altri server**: togli o correggi i passi, trasforma nomi e indirizzi in variabili e parti dal primo server, un passo alla volta. Gli altri seguono a ondate solo se il primo arriva in fondo; se un passo finisce in modo diverso ci si ferma e decidi tu. Comandi rischiosi e server in produzione chiedono ogni volta, editor e comandi che fanno domande vengono riconosciuti, e alla fine c'è un resoconto. La guida si esporta anche come script per la shell.
- Un modello AI locale, facoltativo, scrive le spiegazioni senza che nulla esca dal computer. Servono 8 GB di memoria, consigliati 16. È provato a mano solo sui Mac con Apple Silicon, dove usa la scheda grafica; altrove, dalla prossima versione, lavora solo il processore e può essere lento. L'app controlla il computer prima di proporre lo scaricamento. Sono 3,35 GB, scaricati solo se lo chiedi dalle Impostazioni. I comandi sono sempre quelli che hai eseguito tu. Rileggi il testo: un modello può sbagliare.
- Lo stesso modello spiega un errore: seleziona il testo o parti da un comando non riuscito, poi **Spiega**. Dice che cosa è successo, le cause probabili e i comandi per guardare meglio, che vengono solo scritti: li esegui tu.

### File

<img src="docs/file.png" width="100%" alt="Gestore file a due pannelli: un file viene trascinato su una cartella del server">

- Due pannelli, il tuo computer e il server, più un pannello rapido accanto al terminale.
- Copia tra due server: scegli un server da ogni lato e trascina. I dati passano dal tuo computer senza essere salvati su disco, e si vede sempre in che verso vanno.
- Anche i server e i dispositivi senza SFTP funzionano, attraverso la loro shell, con la stessa coda e le stesse conferme.
- **Cloud WebDAV, archivi S3 e FTP** con TLS, nello stesso gestore: certificati sempre controllati, e un avviso chiaro se scegli una connessione in chiaro. Ciò che un posto non sa fare è spento, con il motivo. [Come si aprono](docs/guide/it/other-files.md).
- Trascinamento da e verso il Finder o Esplora file, anche sopra una sottocartella.
- Modifica con il tuo editor: ogni salvataggio torna sul server, con un avviso se nel frattempo il file è cambiato.
- Sincronizzazione di cartelle: vedi prima le differenze e scegli cosa copiare. Non elimina mai nulla.
- Permessi, ricerca nelle sottocartelle e conferma prima di sostituire un file sul server.
- **Apri come amministratore**: modifichi i file di sistema con `sudo` o `doas`, senza entrare come root. Proprietario e permessi del file non cambiano.

### Server

<img src="docs/server.png" width="100%" alt="Cruscotto di un server: CPU, memoria, carico, rete e dischi">

- Cruscotto per server Linux: CPU, memoria, rete, dischi, processi e cartelle che occupano più spazio.
- Controllo di uno o più server in parole semplici: dischi quasi pieni, servizi non riusciti, aggiornamenti di sicurezza, riavvio necessario, certificati in scadenza, porte aperte a tutti, accesso con password come root. Per ogni cosa dice perché conta, come guardare meglio e come si sistema. Legge soltanto, mostra i comandi che usa ed elenca ciò che non ha potuto controllare.
- Che cosa è cambiato: pacchetti, servizi, porte, utenti, lavori programmati e file di configurazione, rispetto a un altro giorno o a un altro server.
- Servizi systemd e container Docker, con log e riavvio.
- Modalità amministratore, sempre segnalata in rosso, per servizi, container e log. La password si chiede solo quando serve e resta in memoria, se vuoi, finché sei connesso. In produzione c'è una conferma in più.
- Elenco delle porte: apri nel browser un servizio remoto con un clic, attraverso SSH.
- **Modifica sicura** di SSH, firewall, rete, sudo e nginx: prima il server programma il ritorno, poi si applica. La modifica resta solo se una connessione nuova riesce a entrare; altrimenti torna tutto com'era, anche se l'app si chiude. Per Debian, Ubuntu e famiglia Red Hat con systemd; [come funziona e i limiti](docs/modifica-sicura.md).
- Flotta: un comando su più server, oppure un file da inviare o raccogliere; le risposte uguali vengono raggruppate, così le anomalie si notano subito, e due si confrontano fianco a fianco. Procede a ondate (un server, pochi, poi tutti) e si ferma se qualcosa va storto. I risultati si salvano e si esportano.
- Agenti AI, spenti di base e per ora su macOS e Linux: un agente chiede un comando tramite MCP, tu lo leggi per intero e decidi. Vede il nome che scegli, mai password o chiavi; i segreti riconosciuti sono coperti, tutto viene registrato e un pulsante ferma ogni cosa. [Progetto e modello delle minacce](docs/agenti-ai.md).
- Log di più server in un solo elenco, in ordine di tempo: servizi, container e file, con filtri, pausa e le righe attorno a quella trovata.
- Ricette: comandi riutilizzabili con variabili `{{nome}}`.

### Protocolli e accesso

| Area | Cosa è incluso |
| --- | --- |
| **Protocolli** | SSH, SFTP, S3, WebDAV, FTP con TLS, Telnet, porta seriale, VNC e RDP in una scheda, oppure RDP con il client del sistema |
| **Accesso** | ssh-agent (anche Pageant), chiavi, [dispositivi di sicurezza](docs/guide/it/security-key.md) tramite l'agent (beta), certificati OpenSSH, password, codici a due fattori |
| **Identità** | Un utente e il suo modo di entrare per molte connessioni: li cambi in un posto solo |
| **Server** | Chiavi e autorità dei certificati di `known_hosts`, con modelli, esclusioni e revoche come in OpenSSH |
| **Percorso** | Jump host, anche in catena |
| **Tunnel** | Locali, remoti e SOCKS5, anche verso socket Unix; restano aperti senza terminale e si riconnettono da soli |
| **Catalogo** | Cartelle con valori predefiniti (identità, jump host, ambiente, colore, proxy), etichette, ambiente, preferiti, note, filtri e modifiche in gruppo |
| **Continuità** | Facoltativa: con tmux sul server i programmi continuano se cade la linea o chiudi l'app, e li riprendi quando torni |
| **Importazione** | Da PuTTY, WinSCP, FileZilla, Remmina, CSV e `~/.ssh/config`, con anteprima e annullamento; le password in quei file non vengono mai lette; esportazione delle sessioni senza password; tutto in un file per cambiare computer |
| **Più computer** | Connessioni, identità, ricette e valori delle cartelle in un file cifrato, in una cartella tua o su un tuo server: le modifiche si uniscono voce per voce e i conflitti li decidi tu. Nessun servizio in mezzo; [come funziona](docs/dati-condivisi.md) |
| **Squadra** | Un catalogo in sola lettura da un file, da Git, da un indirizzo https, da un inventario Ansible o da un comando: vedi che cosa cambia prima di aggiornare, e ognuno usa la propria identità |
| **Chiavi** | Creazione Ed25519 e installazione sul server |
| **Facoltativi** | X11 forwarding e inoltro di ssh-agent, spenti finché non li attivi. Per le finestre grafiche una guida aiuta a installare il server X, avviarlo e aprire una finestra di prova |

## Installazione

Scarica Shellhen dall'[ultima versione](https://github.com/BiosBrick/Shellhen/releases/latest) e scegli il pacchetto per il tuo sistema. In alternativa puoi [compilare l'app](#sviluppo).

| Sistema | Pacchetti | Stato |
| --- | --- | --- |
| macOS (Apple Silicon) | `.dmg` | Provato a mano |
| macOS (Intel) | `.dmg`, dalla prossima versione | Compilato e testato dalla CI, da provare a mano |
| Windows (x64) | `.msi`, `-setup.exe`; `-portable.zip`, dalla prossima versione | Compilato e testato dalla CI, da provare a mano |
| Windows (ARM) | `-setup.exe`, `-portable.zip`, dalla prossima versione | Compilato e testato dalla CI, da provare a mano; può mancare l'AI locale |
| Linux (x64) | `.deb`, `.rpm` | Compilato e testato dalla CI, da provare a mano |
| Linux (ARM) | `.deb`, `.rpm`, dalla prossima versione | Compilato e testato dalla CI, da provare a mano |

> [!NOTE]
> I pacchetti non sono firmati, quindi Windows e macOS possono mostrare un avviso alla prima apertura.

La versione portatile per Windows non si installa: estrai la cartella e apri `shellhen.exe`. Connessioni e impostazioni restano nel tuo account su quel computer, non nella cartella.

Togliere Shellhen lascia connessioni e impostazioni [dove sono](#sicurezza).

### Verificare un pacchetto

I pacchetti pubblicati dopo la versione 0.1.2 hanno un'attestazione firmata: dimostra che proprio quel file è stato compilato da GitHub a partire dal codice di questo progetto. Con la [GitHub CLI](https://cli.github.com), scrivi il nome del file scaricato al posto di `FILE`:

```sh
gh attestation verify FILE --repo BiosBrick/Shellhen
```

L'elenco dei componenti (SBOM, formato CycloneDX) è in `Shellhen-sbom.cdx.json`, accanto ai pacchetti.

## Primi passi

1. Premi **Nuovo** e rispondi alle domande. Se hai fretta, scrivi `utente@host` nella ricerca.
2. Al primo accesso confronta l'impronta del server con quella che conosci, poi conferma.
3. Premi ⌘K, o Ctrl+Shift+K, per trovare ogni azione, sessione e ricetta.

Non sai come fare qualcosa? Premi **Aiuto** nella prima pagina: compiti ed errori, una pagina breve per ognuno, anche senza internet. Puoi anche [leggerle qui](docs/guide/it/index.md).

Arrivi da un altro programma? Premi **Nuovo**, poi **Importa da altri programmi**: vedi che cosa è nuovo prima di aggiungerlo.

## Scorciatoie

| Azione | macOS | Windows e Linux |
| --- | --- | --- |
| Palette comandi | ⌘K | Ctrl+Shift+K |
| Le tue connessioni | ⌘O | Ctrl+Shift+O |
| Terminale locale | ⌘T | Ctrl+Shift+T |
| Chiudi pannello | ⌘W | Ctrl+Shift+W |
| Dividi a destra | ⌘D | Ctrl+Shift+D |
| Dividi in basso | ⌘⇧D | Ctrl+Shift+E |
| Vai alla scheda 1-9 | ⌘1-9 | Ctrl+Shift+1-9 |

<details>
<summary>Tutte le altre</summary>

| Azione | macOS | Windows e Linux |
| --- | --- | --- |
| Cerca nel terminale | ⌘F | Ctrl+Shift+F |
| Copia / incolla | ⌘C / ⌘V | Ctrl+Shift+C / V |
| Dimensione testo | ⌘+ / ⌘- / ⌘0 | Ctrl+Shift+= / - / 0 |
| Impostazioni | ⌘, | Ctrl+Shift+I |
| Menu dell'elemento scelto | ⇧F10 | Maiusc+F10 |
| File: invia all'altro pannello | F5 | F5 |
| File: rinomina / nuova cartella (server) | F2 / F7 | F2 / F7 |

</details>

## Riga di comando e collegamenti

| Comando | Che cosa fa |
| --- | --- |
| `shellhen open web-1` | Apre una connessione salvata, per nome o come `cartella/nome` |
| `shellhen anna@example.com:2222` | Si collega subito |
| `shellhen list` | Elenca le connessioni salvate |
| `shellhen list --json` | Lo stesso elenco, per gli script |
| `shellhen mcp` | Connettore per agenti AI, avviato dal loro programma |

Se Shellhen è già aperto si usa quella finestra. Su Linux il comando è pronto dopo l'installazione. Su macOS va collegato una volta: `sudo ln -s /Applications/Shellhen.app/Contents/MacOS/shellhen /usr/local/bin/shellhen`. Su Windows aggiungi la cartella di installazione al `PATH`.

`list --json` scrive un elenco di oggetti con queste sole voci: `id`, `name`, `folder`, `protocol` (`ssh`, `telnet`, `serial`, `vnc`, `rdp`, `s3`, `webdav`, `ftp`), `user`, `host` (il percorso della porta per `serial`), `port`, `env` (vuoto, `dev`, `test`, `prod`) e `tags` (elenco di testi). Password, percorsi delle chiavi, note, comandi iniziali e tunnel non ci sono mai.

I collegamenti `ssh://utente@host:porta` e `sftp://` sono spenti finché non li accendi nelle Impostazioni, in Connessioni e file. Un collegamento può contenere solo un indirizzo: Shellhen lo mostra per intero e chiede prima di connettersi, e scarta quelli con password, opzioni o altro.

## Sicurezza

- **Server verificati.** Le chiavi si controllano con `~/.ssh/known_hosts`, lo stesso file di OpenSSH. Se una chiave cambia, la connessione si ferma e l'app mostra cosa controllare.
- **Scegli dove stanno le password.** Nel portachiavi del sistema, in una cassaforte cifrata con una password principale che si blocca da sola, o nel tuo gestore di password (1Password, gopass, pass, Bitwarden tramite `rbw`), letto solo mentre ti connetti. Mai in chiaro. Cassaforte e gestori sono nuovi: una persona esperta non li ha ancora controllati.
- **Tunnel locali.** I tunnel aperti sul tuo computer ascoltano solo su `localhost`.
- **Produzione protetta.** Serve una conferma per incollare più righe, scrivere in più terminali o eliminare file.
- **Nessuna telemetria.** L'app si collega solo ai server che scegli tu. Ci sono due eccezioni, tutte e due solo se dici di sì: il modello AI facoltativo, scaricato da Hugging Face, e gli avvisi sulle versioni nuove. Per questi Shellhen chiede a GitHub, al massimo una volta al giorno, qual è l'ultima versione. Non manda nulla su di te, sul tuo computer o sui tuoi server; come ogni sito, GitHub vede l'indirizzo della tua rete. Gli errori dell'app finiscono in un piccolo registro sul tuo computer, senza indirizzi, utenti, password o comandi: lo leggi e lo copi tu da Impostazioni > Informazioni, se vuoi segnalare un problema.

[Che cosa è protetto, e che cosa no](docs/guide/it/security.md) spiega i confini e che cosa resta fuori.

Le sessioni sono in `sessions.json`, le identità in `identities.json`, le ricette in `recipes.json` e le impostazioni in `settings.json`, senza segreti. La cartella `backups` conserva le ultime 20 versioni di ognuno, più una al giorno per un mese; per tornare indietro usa Impostazioni > Copie di sicurezza. La cronologia dei comandi, spenta finché non la accendi, è nella cartella `history`: cifrata, con la chiave insieme alle password salvate. I segreti riconosciuti sono coperti prima di salvare, ma nessuna regola li riconosce tutti. La cartella `ritratti` contiene i dati per confrontare i server, cifrati allo stesso modo. `vault.json` è la cassaforte, se la usi; `secrets.json` e `references.json` dicono dove stanno le password e quali voci del gestore usare, senza segreti. `places.json` elenca i certificati e le connessioni in chiaro che hai accettato.

| Sistema | Cartella |
| --- | --- |
| macOS | `~/Library/Application Support/Shellhen` |
| Windows | `%APPDATA%\Shellhen` |
| Linux | `~/.config/Shellhen` |

## Sviluppo

Servono [Rust](https://rustup.rs), Node 20 o successivo e i [prerequisiti di Tauri](https://tauri.app/start/prerequisites/). Su Linux anche `libdbus-1-dev`.

```sh
git clone https://github.com/BiosBrick/Shellhen.git
cd Shellhen
npm install
npm run tauri dev
```

| Comando | Cosa fa |
| --- | --- |
| `npm run tauri dev` | Avvia l'app in sviluppo |
| `npm run tauri build` | Crea i pacchetti per il sistema in uso |
| `npm run build` | Controlla i tipi e compila l'interfaccia |
| `cargo test` (in `src-tauri`) | Esegue i test; su macOS e Linux usa un vero `sshd` temporaneo |
| `npm run testi` | Controlla che ogni testo sia tradotto |
| `npm run prove` | Su macOS e Linux prova l'interfaccia: vedi [CONTRIBUTING.md](CONTRIBUTING.md#interface-tests) |
| `npm run prove:unita` | Prova la logica dell'interfaccia e controlla le pagine d'aiuto |
| `npm run immagini` | Rifà le immagini delle pagine d'aiuto: vedi [CONTRIBUTING.md](CONTRIBUTING.md#help-pages) |
| `npm run velocita` | Misura velocità e memoria: vedi [CONTRIBUTING.md](CONTRIBUTING.md#speed) |
| `npm run licenze` | Controlla le licenze e aggiorna l'elenco |
| `npm run vulnerabilita` | Cerca vulnerabilità note nelle dipendenze |
| `npm run motore` | Compila il motore AI (serve CMake); la compilazione lo esegue da sola. Su Windows e Linux, senza CMake, l'app si compila senza |

Come lavorano insieme le parti: [docs/architecture.md](docs/architecture.md), in inglese.

```text
src/               Interfaccia: TypeScript, xterm.js, noVNC
src-tauri/src/     Motore in Rust
  ssh.rs           Connessione, accesso e verifica dei server
  files.rs         SFTP e trasferimenti
  queue.rs         Coda dei trasferimenti: più file insieme, pausa e ripresa
  place.rs         Posti senza SFTP: la base comune
  s3.rs, dav.rs, ftp.rs  S3, WebDAV e FTP
  wire.rs, web.rs  Linea con TLS, certificati e richieste HTTP dei posti
  shell.rs         File attraverso la shell del server
  sync.rs          Sincronizzazione ed editor esterno
  tunnel.rs        Tunnel
  cli.rs           Riga di comando e collegamenti ssh://
  server.rs        Cruscotto
  checkup.rs       Controllo dei server: comandi che leggono soltanto, e ritratti
  history.rs       Cronologia dei comandi
  replay.rs        Guide ripetute su altri server
  safe.rs          Modifica sicura, con il ritorno programmato
  guests.rs        Agenti AI: richieste, permessi, limiti e copertura
  gate.rs          Agenti AI: canale locale per il solo utente
  mcp.rs           Agenti AI: il connettore shellhen mcp
  net.rs           Telnet, VNC e il client RDP del sistema
  rdp.rs           Desktop remoto in una scheda: certificato, accesso, schermo
  serial.rs        porta seriale: linea, segnali, nomi dei dispositivi
  x11.rs           finestre grafiche dei server: controllo di accesso, server X, finestra di prova
  modem.rs         invio di file con XMODEM, YMODEM e ZMODEM
  ai.rs            Modello locale: scaricamento e motore
  leash.rs         Programmi che si fermano con l'app
  update.rs        Avvisi sulle versioni nuove, solo se vuoi
src-tauri/tests/   Test contro un server SSH reale
prove/             Prove dell'interfaccia
docs/guide/        Pagine d'aiuto, le stesse che mostra l'app
```

### Contribuire

Si lavora sempre da una copia del progetto (fork) e con una pull request: vedi [CONTRIBUTING.md](CONTRIBUTING.md). Hai trovato un problema di sicurezza? Segui [SECURITY.md](SECURITY.md).

1. Per una modifica grande, apri prima una [segnalazione](https://github.com/BiosBrick/Shellhen/issues) e descrivi il problema.
2. Leggi [LEGALE.md](LEGALE.md): niente codice, icone o testi presi da altri client.
3. Prima della pull request esegui `npm run build`, `npm run testi` e `cargo test`. Se cambi le dipendenze, anche `npm run licenze`.

## Licenza

Shellhen è distribuito con la [licenza Apache 2.0](LICENSE): puoi usarlo, modificarlo e ridistribuirlo, anche a scopo commerciale, conservando la licenza e le note di copyright. È fornito senza garanzie. I contributi sono accettati con la stessa licenza.

Le licenze dei componenti usati sono in [LICENZE-TERZE-PARTI.txt](LICENZE-TERZE-PARTI.txt).

Shellhen usa [Tauri](https://tauri.app), [russh](https://github.com/Eugeny/russh), [xterm.js](https://xtermjs.org), [noVNC](https://novnc.com) e [llama.cpp](https://github.com/ggml-org/llama.cpp). Il modello facoltativo è [Gemma 4 E2B](https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf) di Google, con licenza Apache 2.0; Shellhen non è affiliato a Google. I marchi citati appartengono ai rispettivi proprietari.

<div align="center">
<br>
<img src="assets/icon.svg" width="64" alt="">
<br>
<sub><a href="#funzioni">Torna alle funzioni</a></sub>
</div>

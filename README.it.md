<div align="center">

<h1><img src="docs/copertina.png" width="100%" alt="Shellhen: terminale, file e controllo dei tuoi server in una sola finestra"></h1>

[![Build](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml) ![Versione 0.1.2](https://img.shields.io/badge/versione-0.1.2-ffd23f?labelColor=17212b) ![Rust](https://img.shields.io/badge/Rust-e5484d?logo=rust&logoColor=white) ![Tauri 2](https://img.shields.io/badge/Tauri_2-2f3e4d?logo=tauri&logoColor=ffd23f) ![TypeScript](https://img.shields.io/badge/TypeScript-3178c6?logo=typescript&logoColor=white) [![Licenza: Apache 2.0](https://img.shields.io/badge/licenza-Apache_2.0-2f3e4d)](LICENSE)

[English](README.md) &nbsp;|&nbsp; **Italiano**

**[Funzioni](#funzioni)** &nbsp;·&nbsp; **[Installazione](#installazione)** &nbsp;·&nbsp; **[Primi passi](#primi-passi)** &nbsp;·&nbsp; **[Scorciatoie](#scorciatoie)** &nbsp;·&nbsp; **[Sicurezza](#sicurezza)** &nbsp;·&nbsp; **[Sviluppo](#sviluppo)**

</div>

<br>

Shellhen riunisce quello che di solito richiede più programmi: terminale SSH, gestore di file, cruscotto dei server e desktop remoti. È pensato per chi sviluppa, per chi amministra server e per chi deve solo caricare un file senza imparare i comandi.

<a href="https://github.com/BiosBrick/Shellhen/raw/main/docs/video.mp4"><img src="docs/video.webp" width="100%" alt="Dimostrazione: i comandi registrati nel terminale diventano una guida spiegata, poi il cruscotto del server e un file trascinato"></a>

<sub>Dimostrazione con dati di esempio. Le spiegazioni sono vere risposte del modello AI locale, che per ora funziona solo sui Mac con Apple Silicon. [Scarica il video a qualità piena](https://github.com/BiosBrick/Shellhen/raw/main/docs/video.mp4).</sub>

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
<td width="33%" valign="top"><img src="docs/icone/scudo.svg" width="44" alt=""><br><br><b>Sicurezza</b><br>Password nel portachiavi, nessun account, nessuna telemetria.</td>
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
- Ricerca, registrazione in formato [asciicast](https://docs.asciinema.org/manual/asciicast/v2/) e avviso quando un'operazione lunga smette di scrivere.

### Guide

<img src="docs/guida.png" width="100%" alt="Una guida con passi numerati, spiegazioni, un avviso su una password coperta e i comandi da copiare">

- Premi **Registra**, lavora come sempre, premi **Ferma**: restano comandi, esiti e risposte, con i segreti riconosciuti coperti.
- Trasforma una registrazione in una guida passo per passo, correggila ed esportala in Markdown. I comandi falliti restano fuori e quelli rischiosi hanno un avviso.
- Sui Mac con Apple Silicon un modello AI locale, facoltativo, scrive le spiegazioni senza che nulla esca dal computer. Sono 3,35 GB, scaricati solo se lo chiedi dalle Impostazioni. I comandi sono sempre quelli che hai eseguito tu. Rileggi il testo: un modello può sbagliare.

### File

<img src="docs/file.png" width="100%" alt="Gestore file a due pannelli: un file viene trascinato su una cartella del server">

- Due pannelli, il tuo computer e il server, più un pannello rapido accanto al terminale.
- Trascinamento da e verso il Finder o Esplora file, anche sopra una sottocartella.
- Modifica con il tuo editor: ogni salvataggio torna sul server, con un avviso se nel frattempo il file è cambiato.
- Sincronizzazione di cartelle: vedi prima le differenze e scegli cosa copiare. Non elimina mai nulla.
- Permessi, ricerca nelle sottocartelle e conferma prima di sostituire un file sul server.

### Server

<img src="docs/server.png" width="100%" alt="Cruscotto di un server: CPU, memoria, carico, rete e dischi">

- Cruscotto per server Linux: CPU, memoria, rete, dischi, processi e cartelle che occupano più spazio.
- Servizi systemd e container Docker, con log e riavvio.
- Elenco delle porte: apri nel browser un servizio remoto con un clic, attraverso SSH.
- Flotta: un comando su più server; le risposte uguali vengono raggruppate, così le anomalie si notano subito.
- Ricette: comandi riutilizzabili con variabili `{{nome}}`.

### Protocolli e accesso

| Area | Cosa è incluso |
| --- | --- |
| **Protocolli** | SSH, SFTP, Telnet, porta seriale, VNC nell'app, RDP con il client del sistema |
| **Accesso** | ssh-agent (anche Pageant), chiavi, password, codici a due fattori |
| **Percorso** | Jump host, anche in catena |
| **Tunnel** | Locali, remoti e SOCKS5, riaperti a ogni connessione |
| **Catalogo** | Cartelle, etichette, ambiente, preferiti, note, filtri e modifiche in gruppo |
| **Importazione** | Da `~/.ssh/config`; esportazione delle sessioni senza password |
| **Chiavi** | Creazione Ed25519 e installazione sul server |
| **Facoltativi** | X11 forwarding e inoltro di ssh-agent, spenti finché non li attivi |

## Installazione

Scarica Shellhen dall'[ultima versione](https://github.com/BiosBrick/Shellhen/releases/latest) e scegli il pacchetto per il tuo sistema. In alternativa puoi [compilare l'app](#sviluppo).

| Sistema | Pacchetti | Stato |
| --- | --- | --- |
| macOS (Apple Silicon) | `.dmg` | Provato a mano |
| Windows | `.msi`, `-setup.exe` | Compilato dalla CI, da provare a mano |
| Linux | `.deb`, `.rpm` | Compilato e testato dalla CI, da provare a mano |

> [!NOTE]
> I pacchetti non sono firmati, quindi Windows e macOS possono mostrare un avviso alla prima apertura.

## Primi passi

1. Premi **Nuovo** e rispondi alle domande. Se hai fretta, scrivi `utente@host` nella ricerca.
2. Al primo accesso confronta l'impronta del server con quella che conosci, poi conferma.
3. Premi ⌘K, o Ctrl+Shift+K, per trovare ogni azione, sessione e ricetta.

Usi già OpenSSH? L'app può importare le connessioni da `~/.ssh/config`.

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

## Sicurezza

- **Server verificati.** Le chiavi si controllano con `~/.ssh/known_hosts`, lo stesso file di OpenSSH. Se una chiave cambia, la connessione viene rifiutata.
- **Password nel portachiavi.** Password e passphrase si salvano solo nel portachiavi del sistema, mai nei file dell'app.
- **Tunnel locali.** I tunnel aperti sul tuo computer ascoltano solo su `localhost`.
- **Produzione protetta.** Serve una conferma per incollare più righe, scrivere in più terminali o eliminare file.
- **Nessuna telemetria.** L'app si collega solo ai server che scegli tu. L'unica eccezione è il modello AI facoltativo, scaricato da Hugging Face quando lo chiedi.

Le sessioni sono in `sessions.json`, senza segreti:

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
| `npm run licenze` | Controlla le licenze e aggiorna l'elenco |
| `npm run motore` | Sui Mac con Apple Silicon compila il motore AI (serve CMake); la compilazione lo esegue da sola |

```text
src/               Interfaccia: TypeScript, xterm.js, noVNC
src-tauri/src/     Motore in Rust
  ssh.rs           Connessione, accesso e verifica dei server
  files.rs         SFTP e trasferimenti
  sync.rs          Sincronizzazione ed editor esterno
  tunnel.rs        Tunnel
  server.rs        Cruscotto
  net.rs           Telnet, seriale, VNC e RDP
  ai.rs            Modello locale: scaricamento e motore
src-tauri/tests/   Test contro un server SSH reale
```

### Contribuire

Si lavora sempre da una copia del progetto (fork) e con una pull request: vedi [CONTRIBUTING.md](CONTRIBUTING.md). Hai trovato un problema di sicurezza? Segui [SECURITY.md](SECURITY.md).

1. Per una modifica grande, apri prima una [segnalazione](https://github.com/BiosBrick/Shellhen/issues) e descrivi il problema.
2. Leggi [LEGALE.md](LEGALE.md): niente codice, icone o testi presi da altri client.
3. Prima della pull request esegui `npm run build`, `npm run testi` e `cargo test`. Se cambi le dipendenze, anche `npm run licenze`.

## Licenza

Shellhen è distribuito con la [licenza Apache 2.0](LICENSE): puoi usarlo, modificarlo e ridistribuirlo, anche a scopo commerciale, conservando la licenza e le note di copyright. È fornito senza garanzie. I contributi sono accettati con la stessa licenza.

Le licenze dei componenti usati sono in [LICENZE-TERZE-PARTI.txt](LICENZE-TERZE-PARTI.txt).

Shellhen usa [Tauri](https://tauri.app), [russh](https://github.com/Eugeny/russh), [xterm.js](https://xtermjs.org), [noVNC](https://novnc.com) e, su Mac, [llama.cpp](https://github.com/ggml-org/llama.cpp). Il modello facoltativo è [Gemma 4 E2B](https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf) di Google, con licenza Apache 2.0; Shellhen non è affiliato a Google. I marchi citati appartengono ai rispettivi proprietari.

<div align="center">
<br>
<img src="assets/icon.svg" width="64" alt="">
<br>
<sub><a href="#funzioni">Torna alle funzioni</a></sub>
</div>

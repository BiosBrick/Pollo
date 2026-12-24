# PolloSsh

Client SSH/SFTP per Windows, macOS e Linux. Motore in Rust (`russh`), interfaccia Tauri con `xterm.js`.

## Funzioni

- **Terminali** SSH e locali, a schede e con pannelli divisi. I pannelli di una scheda condividono la stessa connessione, quindi non si ripete l'accesso.
- **Accesso** con ssh-agent (anche Pageant), chiavi, password e codici a due fattori; jump host anche in catena.
- **File** via SFTP: carica trascinando, scarica intere cartelle, modifica i file di testo sul posto, permessi, rinomina, elimina.
- **Tunnel** locali, remoti e SOCKS5, riaperti a ogni connessione. In ascolto solo su `localhost`.
- **Scrittura in più terminali** insieme, con avviso sempre visibile.
- **Carico, memoria e disco** del server nella barra di stato (server Linux).
- **Import** da `~/.ssh/config`.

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
| Cerca sessione | ⌘K | Ctrl+Shift+K |
| Copia / incolla | ⌘C / ⌘V | Ctrl+Shift+C / V |
| Vai alla scheda 1-9 | ⌘1-9 | Ctrl+Shift+1-9 |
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

## Non ancora presenti

X11 forwarding, RDP, VNC, Telnet, seriale, macro.

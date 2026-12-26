<div align="center">

<h1><img src="docs/cover.png" width="100%" alt="Shellhen: terminal, files and server monitoring in a single window"></h1>

[![Build](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml) ![Version 0.1.3](https://img.shields.io/badge/version-0.1.3-ffd23f?labelColor=17212b) ![Rust](https://img.shields.io/badge/Rust-e5484d?logo=rust&logoColor=white) ![Tauri 2](https://img.shields.io/badge/Tauri_2-2f3e4d?logo=tauri&logoColor=ffd23f) ![TypeScript](https://img.shields.io/badge/TypeScript-3178c6?logo=typescript&logoColor=white) [![License: Apache 2.0](https://img.shields.io/badge/license-Apache_2.0-2f3e4d)](LICENSE)

**English** &nbsp;|&nbsp; [Italiano](README.it.md)

**[Features](#features)** &nbsp;·&nbsp; **[Installation](#installation)** &nbsp;·&nbsp; **[Getting started](#getting-started)** &nbsp;·&nbsp; **[Shortcuts](#shortcuts)** &nbsp;·&nbsp; **[Security](#security)** &nbsp;·&nbsp; **[Development](#development)**

</div>

<br>

Shellhen brings together what usually takes several programs: an SSH terminal, a file manager, a server dashboard and remote desktops. It is made for developers, for system administrators, and for anyone who just needs to upload a file without learning commands.

<a href="https://github.com/BiosBrick/Shellhen/raw/main/docs/en/video.mp4"><img src="docs/en/video.webp" width="100%" alt="Demo: commands are recorded in the terminal and become an explained guide, then the server dashboard and a file being dragged"></a>

<sub>Demo with sample data. The explanations are real output of the local AI model, recorded on a Mac with Apple silicon. [Download the full-quality video](https://github.com/BiosBrick/Shellhen/raw/main/docs/en/video.mp4).</sub>

<table>
<tr>
<td width="33%" valign="top"><img src="docs/icone/terminale.svg" width="44" alt=""><br><br><b>Terminal</b><br>Tabs, split panes and automatic reconnection.</td>
<td width="33%" valign="top"><img src="docs/icone/file.svg" width="44" alt=""><br><br><b>Files</b><br>Drag and drop, edit in your own editor, sync folders.</td>
<td width="33%" valign="top"><img src="docs/icone/server.svg" width="44" alt=""><br><br><b>Dashboard</b><br>CPU, memory, disks, services and containers.</td>
</tr>
<tr>
<td width="33%" valign="top"><img src="docs/icone/flotta.svg" width="44" alt=""><br><br><b>Fleet</b><br>One command on many servers, identical answers grouped.</td>
<td width="33%" valign="top"><img src="docs/icone/tunnel.svg" width="44" alt=""><br><br><b>Tunnels</b><br>Open the server's <code>localhost</code> in your browser.</td>
<td width="33%" valign="top"><img src="docs/icone/scudo.svg" width="44" alt=""><br><br><b>Security</b><br>Passwords in the keychain or in an encrypted vault, no account, no telemetry.</td>
</tr>
</table>

> [!WARNING]
> **Shellhen is experimental beta software, provided "as is", without warranties of any kind.** You use it at your own risk. To the extent permitted by law, the authors accept no liability for damage, data loss, service interruptions or security problems arising from its use. Try it on test servers first and keep backups. See sections 7 and 8 of the [license](LICENSE).

> [!TIP]
> The interface is available in English and Italian. It follows your system language, and you can change it in Settings.

## Features

### All your connections, organized

Folders, tags, favorites and notes. Production servers stand out in red.

<img src="docs/en/home.png" width="100%" alt="Home screen: connections grouped by folder, with favorites, tags and environment">

### Terminal

<img src="docs/en/terminal.png" width="100%" alt="Two split terminals with the server's file panel on the left">

- Tabs and split panes, over SSH or local. Panes in a tab share one connection, so you sign in once.
- Automatic reconnection when the line drops, and your previous tabs can be reopened.
- Type into several terminals at once, with a warning that stays visible.
- Clickable links (⌘ or Ctrl + click): a `localhost` address printed by the server opens through a tunnel.
- Command history with duration and what changed since the last time you ran it.
- Command history, if you turn it on: find commands again months later by text, server, date and result, and write them back in the terminal without running them. You choose for which connections and for how long.
- Search, recording in [asciicast](https://docs.asciinema.org/manual/asciicast/v2/) format, and an alert when a long task stops printing.

### Guides

<img src="docs/en/guide.png" width="100%" alt="A guide with numbered steps, explanations, a warning about a hidden password and the commands to copy">

- Press **Record**, work as usual, press **Stop**: commands, results and output are kept, and recognized secrets are masked.
- Turn a recording into a step-by-step guide, correct it and export it as Markdown. Failed commands are left out and risky ones carry a warning.
- **Repeat a guide on other servers**: remove or correct steps, turn names and addresses into variables and start with the first server, one step at a time. The others follow in waves only if the first gets to the end; if a step ends differently it stops and you decide. Risky commands and production servers ask every time, editors and commands that ask questions are recognized, and there is a report at the end. A guide can also be exported as a shell script.
- An optional local AI model writes the explanations, with nothing leaving your computer. It needs 8 GB of memory, 16 recommended. It is tested by hand only on Macs with Apple silicon, where it uses the graphics card; elsewhere, from the next version, only the processor works and it can be slow. The app checks your computer before offering the download. It is a 3.35 GB download, made only when you ask for it in Settings. Commands are always the ones you ran. Read the text through: a model can be wrong.
- The same model explains an error: select the text or start from a failed command, then **Explain**. It says what happened, the likely causes and the commands to look closer, which are only written: you run them.

### Files

<img src="docs/en/files.png" width="100%" alt="Two-pane file manager: a file is being dragged onto a server folder">

- Two panes, your computer and the server, plus a quick panel next to the terminal.
- Copy between two servers: pick a server on either side and drag. Data passes through your computer without being saved to disk, and you always see which way it goes.
- Servers and devices without SFTP work too, through their shell, with the same queue and confirmations.
- **WebDAV clouds, S3 storage and FTP** with TLS, in the same file manager: certificates are always checked, with a clear warning if you choose a connection in the clear. What a place cannot do is turned off, with the reason. [How to open them](docs/guide/en/other-files.md).
- Drag and drop to and from Finder or File Explorer, including onto a subfolder.
- Edit with your own editor: every save goes back to the server, with a warning if the file has changed in the meantime.
- Folder sync: see the differences first, then choose what to copy. It never deletes anything.
- Permissions, search in subfolders, and confirmation before replacing a file on the server.
- **Open as administrator**: edit system files with `sudo` or `doas`, without signing in as root. The file's owner and permissions don't change.

### Server

<img src="docs/en/server.png" width="100%" alt="Server dashboard: CPU, memory, load, network and disks">

- Dashboard for Linux servers: CPU, memory, network, disks, processes and the folders using the most space.
- Check-up of one or more servers in plain language: disks almost full, failed services, security updates, restart needed, certificates about to expire, ports open to everyone, password sign-in as root. For each it says why it matters, how to look closer and how to fix it. It only reads, shows the commands it uses and lists what it could not check.
- What changed: packages, services, ports, users, scheduled jobs and configuration files, compared with another day or another server.
- systemd services and Docker containers, with logs and restart.
- Administrator mode, always marked in red, for services, containers and logs. The password is asked only when needed and, if you like, stays in memory while you are connected. Production servers ask for one more confirmation.
- Port list: open a remote service in your browser with one click, through SSH.
- **Safe change** of SSH, firewall, network, sudo and nginx: first the server schedules the return, then the change is applied. It stays only if a new connection gets in; otherwise everything goes back as it was, even if the app closes. For Debian, Ubuntu and the Red Hat family with systemd; [how it works and its limits](docs/modifica-sicura.md) (in Italian).
- Fleet: run one command on many servers, send them a file or collect one; identical answers are grouped, so anomalies stand out, and two can be compared side by side. It goes in waves (one server, a few, then all) and stops if something goes wrong. Results can be saved and exported.
- AI agents, off by default and for now on macOS and Linux: an agent asks for a command through MCP, you read it in full and decide. It sees the name you choose, never passwords or keys; recognized secrets are covered, everything is recorded and one button stops it all. [Design and threat model](docs/agenti-ai.md) (in Italian).
- Logs from several servers in one list, ordered by time: services, containers and files, with filters, pause and the lines around a match.
- Recipes: reusable commands with `{{name}}` variables.

### Protocols and access

| Area | What's included |
| --- | --- |
| **Protocols** | SSH, SFTP, S3, WebDAV, FTP with TLS, Telnet, serial port, VNC and RDP in a tab, or RDP through the system client |
| **Sign-in** | ssh-agent (Pageant too), keys, [security keys](docs/guide/en/security-key.md) through the agent (beta), OpenSSH certificates, passwords, two-factor codes |
| **Identities** | One user and way to sign in for many connections: change them in one place |
| **Servers** | Keys and certificate authorities from `known_hosts`, with patterns, exclusions and revocations as in OpenSSH |
| **Route** | Jump hosts, chained if needed |
| **Tunnels** | Local, remote and SOCKS5, also to Unix sockets; they can stay open without a terminal and reconnect on their own |
| **Catalog** | Folders with default values (identity, jump host, environment, color, proxy), tags, environment, favorites, notes, filters and bulk edits |
| **Continuity** | Optional: with tmux on the server, programs keep running when the connection drops or the app closes, and you pick them up again |
| **Import** | From PuTTY, WinSCP, FileZilla, Remmina, CSV and `~/.ssh/config`, with a preview and an undo; passwords in those files are never read; sessions export without passwords; everything in one file to move to another computer |
| **Several computers** | Connections, identities, recipes and folder defaults in an encrypted file, in a folder of yours or on your own server: changes merge item by item and you decide conflicts. No service in between; [how it works](docs/dati-condivisi.md) (in Italian) |
| **Team** | A read-only catalog from a file, Git, an https address, an Ansible inventory or a command: you see what changes before updating, and everyone uses their own identity |
| **Keys** | Ed25519 key creation and installation on the server |
| **Optional** | X11 forwarding and ssh-agent forwarding, off until you enable them. For graphical windows, a guide helps you install the X server, start it and open a test window |

## Installation

Download Shellhen from the [latest release](https://github.com/BiosBrick/Shellhen/releases/latest) and pick the package for your system. You can also [build the app](#development) yourself.

| System | Packages | Status |
| --- | --- | --- |
| macOS (Apple Silicon) | `.dmg` | Tested by hand |
| macOS (Intel) | `.dmg`, from the next version | Built and tested by CI, not yet tested by hand |
| Windows (x64) | `.msi`, `-setup.exe`; `-portable.zip`, from the next version | Built and tested by CI, not yet tested by hand |
| Windows (ARM) | `-setup.exe`, `-portable.zip`, from the next version | Built and tested by CI, not yet tested by hand; it may lack the local AI |
| Linux (x64) | `.deb`, `.rpm` | Built and tested by CI, not yet tested by hand |
| Linux (ARM) | `.deb`, `.rpm`, from the next version | Built and tested by CI, not yet tested by hand |

> [!NOTE]
> The packages are not signed, so Windows and macOS may show a warning the first time you open the app.

The portable version for Windows is not installed: extract the folder and open `shellhen.exe`. Connections and settings stay in your account on that computer, not in the folder.

Removing Shellhen leaves your connections and settings [where they are](#security).

### Verify a package

Packages released after version 0.1.2 carry a signed attestation: it proves that GitHub built that exact file from the source code in this repository. With the [GitHub CLI](https://cli.github.com), put the name of the file you downloaded in place of `FILE`:

```sh
gh attestation verify FILE --repo BiosBrick/Shellhen
```

The list of components (SBOM, CycloneDX format) is in `Shellhen-sbom.cdx.json`, next to the packages.

## Getting started

1. Press **New** and answer the questions. In a hurry? Type `user@host` in the search box.
2. On first sign-in, compare the server's fingerprint with the one you know, then confirm.
3. Press ⌘K, or Ctrl+Shift+K, to find every action, session and recipe.

Not sure how to do something? Press **Help** on the first page: tasks and errors, one short page each, without internet too. You can also [read them here](docs/guide/en/index.md).

Coming from another program? Press **New**, then **Import from other programs**: you see what is new before anything is added.

## Shortcuts

| Action | macOS | Windows and Linux |
| --- | --- | --- |
| Command palette | ⌘K | Ctrl+Shift+K |
| Your connections | ⌘O | Ctrl+Shift+O |
| Local terminal | ⌘T | Ctrl+Shift+T |
| Close pane | ⌘W | Ctrl+Shift+W |
| Split right | ⌘D | Ctrl+Shift+D |
| Split down | ⌘⇧D | Ctrl+Shift+E |
| Go to tab 1-9 | ⌘1-9 | Ctrl+Shift+1-9 |

<details>
<summary>All the others</summary>

| Action | macOS | Windows and Linux |
| --- | --- | --- |
| Find in terminal | ⌘F | Ctrl+Shift+F |
| Copy / paste | ⌘C / ⌘V | Ctrl+Shift+C / V |
| Text size | ⌘+ / ⌘- / ⌘0 | Ctrl+Shift+= / - / 0 |
| Settings | ⌘, | Ctrl+Shift+I |
| Menu for the selected item | ⇧F10 | Shift+F10 |
| Files: send to the other pane | F5 | F5 |
| Files: rename / new folder (server) | F2 / F7 | F2 / F7 |

</details>

## Command line and links

| Command | What it does |
| --- | --- |
| `shellhen open web-1` | Opens a saved connection, by name or as `folder/name` |
| `shellhen anna@example.com:2222` | Connects right away |
| `shellhen list` | Lists the saved connections |
| `shellhen list --json` | The same list, for scripts |
| `shellhen mcp` | Connector for AI agents, started by their program |

If Shellhen is already open, that window is used. On Linux the command is ready after installation. On macOS, link it once: `sudo ln -s /Applications/Shellhen.app/Contents/MacOS/shellhen /usr/local/bin/shellhen`. On Windows, add the installation folder to `PATH`.

`list --json` prints an array of objects with these fields only: `id`, `name`, `folder`, `protocol` (`ssh`, `telnet`, `serial`, `vnc`, `rdp`, `s3`, `webdav`, `ftp`), `user`, `host` (the port path for `serial`), `port`, `env` (empty, `dev`, `test`, `prod`) and `tags` (array of strings). Passwords, key paths, notes, startup commands and tunnels are never included.

`ssh://user@host:port` and `sftp://` links are off until you turn them on in Settings, under Connections and files. A link can carry only an address: Shellhen shows it in full and asks before connecting, and discards links with passwords, options or anything else.

## Security

- **Verified servers.** Host keys are checked against `~/.ssh/known_hosts`, the same file OpenSSH uses. If a key changes, the connection stops and the app shows what to check.
- **You choose where passwords are kept.** In the system keychain, in an encrypted vault with a master password that locks by itself, or in your password manager (1Password, gopass, pass, Bitwarden through `rbw`), read only while connecting. Never in plain text. The vault and the managers are new and have not been reviewed by an expert yet.
- **Local tunnels.** Tunnels opened on your computer listen on `localhost` only.
- **Protected production.** You are asked to confirm before pasting multiple lines, typing into several terminals or deleting files.
- **No telemetry.** The app connects only to the servers you choose. There are two exceptions, both only if you say yes: the optional AI model, downloaded from Hugging Face, and the news about new versions. For these Shellhen asks GitHub, at most once a day, which version is the latest. It sends nothing about you, your computer or your servers; like any website, GitHub sees your network address. App errors go to a small log on your computer, without addresses, users, passwords or commands: you read it and copy it yourself from Settings > About, if you want to report a problem.

[What is protected, and what is not](docs/guide/en/security.md) explains the borders and what is left out.

Sessions are stored in `sessions.json`, identities in `identities.json`, recipes in `recipes.json` and settings in `settings.json`, without secrets. The `backups` folder keeps the last 20 versions of each, plus one a day for a month; go back to one from Settings > Backups. The command history, off until you turn it on, is in the `history` folder: encrypted, with the key kept with the saved passwords. Recognized secrets are masked before saving, but no rule recognizes them all. The `ritratti` folder holds the data used to compare servers, encrypted in the same way. `vault.json` is the vault, if you use it; `secrets.json` and `references.json` say where passwords are kept and which password manager items to use, without secrets. `places.json` lists the certificates and the connections in the clear you accepted.

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/Shellhen` |
| Windows | `%APPDATA%\Shellhen` |
| Linux | `~/.config/Shellhen` |

## Development

You need [Rust](https://rustup.rs), Node 20 or later and the [Tauri prerequisites](https://tauri.app/start/prerequisites/). On Linux, also `libdbus-1-dev`.

```sh
git clone https://github.com/BiosBrick/Shellhen.git
cd Shellhen
npm install
npm run tauri dev
```

| Command | What it does |
| --- | --- |
| `npm run tauri dev` | Runs the app in development |
| `npm run tauri build` | Builds the packages for your system |
| `npm run build` | Checks types and builds the interface |
| `cargo test` (in `src-tauri`) | Runs the tests; on macOS and Linux it uses a real temporary `sshd` |
| `npm run testi` | Checks that every text is translated |
| `npm run prove` | On macOS and Linux, tests the interface: see [CONTRIBUTING.md](CONTRIBUTING.md#interface-tests) |
| `npm run prove:unita` | Tests the logic of the interface and checks the help pages |
| `npm run immagini` | Makes the images of the help pages again: see [CONTRIBUTING.md](CONTRIBUTING.md#help-pages) |
| `npm run velocita` | Measures speed and memory: see [CONTRIBUTING.md](CONTRIBUTING.md#speed) |
| `npm run licenze` | Checks licenses and updates the list |
| `npm run vulnerabilita` | Checks dependencies for known vulnerabilities |
| `npm run motore` | Builds the AI engine (needs CMake); the build runs it for you. On Windows and Linux, without CMake, the app is built without it |

How the parts work together: [docs/architecture.md](docs/architecture.md).

```text
src/               Interface: TypeScript, xterm.js, noVNC
src-tauri/src/     Rust engine
  ssh.rs           Connection, sign-in and host verification
  files.rs         SFTP and transfers
  queue.rs         Transfer queue: several files at once, pause and resume
  place.rs         Places without SFTP: the common base
  s3.rs, dav.rs, ftp.rs  S3, WebDAV and FTP
  wire.rs, web.rs  TLS line, certificates and HTTP requests of the places
  shell.rs         Files through the server's shell
  sync.rs          Folder sync and external editor
  tunnel.rs        Tunnels
  cli.rs           Command line and ssh:// links
  server.rs        Dashboard
  checkup.rs       Server check-up: commands that only read, and pictures
  history.rs       Command history
  replay.rs        Guides repeated on other servers
  safe.rs          Safe change, with the scheduled return
  guests.rs        AI agents: requests, approvals, limits and covering
  gate.rs          AI agents: local channel for the same user only
  mcp.rs           AI agents: the shellhen mcp connector
  net.rs           Telnet, VNC and the system RDP client
  rdp.rs           Remote desktop in a tab: certificate, sign-in, screen
  serial.rs        serial port: line settings, signals, device names
  x11.rs           graphical windows from servers: access check, X server, test window
  modem.rs         file sending with XMODEM, YMODEM and ZMODEM
  ai.rs            Local model: download and engine
  leash.rs         Programs that stop when the app does
  update.rs        News about new versions, only if you agree
src-tauri/tests/   Tests against a real SSH server
prove/             Interface tests
docs/guide/        Help pages, the same ones the app shows
```

### Contributing

Everyone works from a fork and a pull request: see [CONTRIBUTING.md](CONTRIBUTING.md). Found a security problem? Follow [SECURITY.md](SECURITY.md).

1. For a large change, open an [issue](https://github.com/BiosBrick/Shellhen/issues) first and describe the problem.
2. Read [LEGAL.md](LEGAL.md): no code, icons or text taken from other clients.
3. Before opening a pull request, run `npm run build`, `npm run testi` and `cargo test`. If you change dependencies, run `npm run licenze` too.

## License

Shellhen is released under the [Apache License 2.0](LICENSE): you can use, modify and redistribute it, even commercially, as long as you keep the license and copyright notices. It comes without warranty. Contributions are accepted under the same license.

Licenses of the bundled components are in [LICENZE-TERZE-PARTI.txt](LICENZE-TERZE-PARTI.txt).

Shellhen is built with [Tauri](https://tauri.app), [russh](https://github.com/Eugeny/russh), [xterm.js](https://xtermjs.org), [noVNC](https://novnc.com) and [llama.cpp](https://github.com/ggml-org/llama.cpp). The optional model is [Gemma 4 E2B](https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf) by Google, under Apache 2.0; Shellhen is not affiliated with Google. All trademarks belong to their respective owners.

<div align="center">
<br>
<img src="assets/icon.svg" width="64" alt="">
<br>
<sub><a href="#features">Back to features</a></sub>
</div>

<div align="center">

<h1><img src="docs/cover.png" width="100%" alt="Shellhen: terminal, files and server monitoring in a single window"></h1>

[![Build](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/BiosBrick/Shellhen/actions/workflows/build.yml) ![Version 0.1.2](https://img.shields.io/badge/version-0.1.2-ffd23f?labelColor=17212b) ![Rust](https://img.shields.io/badge/Rust-e5484d?logo=rust&logoColor=white) ![Tauri 2](https://img.shields.io/badge/Tauri_2-2f3e4d?logo=tauri&logoColor=ffd23f) ![TypeScript](https://img.shields.io/badge/TypeScript-3178c6?logo=typescript&logoColor=white) [![License: Apache 2.0](https://img.shields.io/badge/license-Apache_2.0-2f3e4d)](LICENSE)

**English** &nbsp;|&nbsp; [Italiano](README.it.md)

**[Features](#features)** &nbsp;·&nbsp; **[Installation](#installation)** &nbsp;·&nbsp; **[Getting started](#getting-started)** &nbsp;·&nbsp; **[Shortcuts](#shortcuts)** &nbsp;·&nbsp; **[Security](#security)** &nbsp;·&nbsp; **[Development](#development)**

</div>

<br>

Shellhen brings together what usually takes several programs: an SSH terminal, a file manager, a server dashboard and remote desktops. It is made for developers, for system administrators, and for anyone who just needs to upload a file without learning commands.

<a href="https://github.com/BiosBrick/Shellhen/raw/main/docs/en/video.mp4"><img src="docs/en/video.webp" width="100%" alt="Demo: commands are recorded in the terminal and become an explained guide, then the server dashboard and a file being dragged"></a>

<sub>Demo with sample data. The explanations are real output of the local AI model, which for now runs only on Macs with Apple silicon. [Download the full-quality video](https://github.com/BiosBrick/Shellhen/raw/main/docs/en/video.mp4).</sub>

<table>
<tr>
<td width="33%" valign="top"><img src="docs/icone/terminale.svg" width="44" alt=""><br><br><b>Terminal</b><br>Tabs, split panes and automatic reconnection.</td>
<td width="33%" valign="top"><img src="docs/icone/file.svg" width="44" alt=""><br><br><b>Files</b><br>Drag and drop, edit in your own editor, sync folders.</td>
<td width="33%" valign="top"><img src="docs/icone/server.svg" width="44" alt=""><br><br><b>Dashboard</b><br>CPU, memory, disks, services and containers.</td>
</tr>
<tr>
<td width="33%" valign="top"><img src="docs/icone/flotta.svg" width="44" alt=""><br><br><b>Fleet</b><br>One command on many servers, identical answers grouped.</td>
<td width="33%" valign="top"><img src="docs/icone/tunnel.svg" width="44" alt=""><br><br><b>Tunnels</b><br>Open the server's <code>localhost</code> in your browser.</td>
<td width="33%" valign="top"><img src="docs/icone/scudo.svg" width="44" alt=""><br><br><b>Security</b><br>Passwords in the system keychain, no account, no telemetry.</td>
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
- Search, recording in [asciicast](https://docs.asciinema.org/manual/asciicast/v2/) format, and an alert when a long task stops printing.

### Guides

<img src="docs/en/guide.png" width="100%" alt="A guide with numbered steps, explanations, a warning about a hidden password and the commands to copy">

- Press **Record**, work as usual, press **Stop**: commands, results and output are kept, and recognized secrets are masked.
- Turn a recording into a step-by-step guide, correct it and export it as Markdown. Failed commands are left out and risky ones carry a warning.
- On Macs with Apple silicon an optional local AI model writes the explanations, with nothing leaving your computer. It is a 3.35 GB download, made only when you ask for it in Settings. Commands are always the ones you ran. Read the text through: a model can be wrong.

### Files

<img src="docs/en/files.png" width="100%" alt="Two-pane file manager: a file is being dragged onto a server folder">

- Two panes, your computer and the server, plus a quick panel next to the terminal.
- Drag and drop to and from Finder or File Explorer, including onto a subfolder.
- Edit with your own editor: every save goes back to the server, with a warning if the file has changed in the meantime.
- Folder sync: see the differences first, then choose what to copy. It never deletes anything.
- Permissions, search in subfolders, and confirmation before replacing a file on the server.

### Server

<img src="docs/en/server.png" width="100%" alt="Server dashboard: CPU, memory, load, network and disks">

- Dashboard for Linux servers: CPU, memory, network, disks, processes and the folders using the most space.
- systemd services and Docker containers, with logs and restart.
- Port list: open a remote service in your browser with one click, through SSH.
- Fleet: run one command on many servers; identical answers are grouped, so anomalies stand out.
- Recipes: reusable commands with `{{name}}` variables.

### Protocols and access

| Area | What's included |
| --- | --- |
| **Protocols** | SSH, SFTP, Telnet, serial port, built-in VNC, RDP through the system client |
| **Sign-in** | ssh-agent (Pageant too), keys, passwords, two-factor codes |
| **Route** | Jump hosts, chained if needed |
| **Tunnels** | Local, remote and SOCKS5, reopened on every connection |
| **Catalog** | Folders, tags, environment, favorites, notes, filters and bulk edits |
| **Import** | From `~/.ssh/config`; sessions export without passwords |
| **Keys** | Ed25519 key creation and installation on the server |
| **Optional** | X11 forwarding and ssh-agent forwarding, off until you enable them |

## Installation

Download Shellhen from the [latest release](https://github.com/BiosBrick/Shellhen/releases/latest) and pick the package for your system. You can also [build the app](#development) yourself.

| System | Packages | Status |
| --- | --- | --- |
| macOS (Apple Silicon) | `.dmg` | Tested by hand |
| Windows | `.msi`, `-setup.exe` | Built by CI, not yet tested by hand |
| Linux | `.deb`, `.rpm` | Built and tested by CI, not yet tested by hand |

> [!NOTE]
> The packages are not signed, so Windows and macOS may show a warning the first time you open the app.

## Getting started

1. Press **New** and answer the questions. In a hurry? Type `user@host` in the search box.
2. On first sign-in, compare the server's fingerprint with the one you know, then confirm.
3. Press ⌘K, or Ctrl+Shift+K, to find every action, session and recipe.

Already using OpenSSH? The app can import your connections from `~/.ssh/config`.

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

## Security

- **Verified servers.** Host keys are checked against `~/.ssh/known_hosts`, the same file OpenSSH uses. If a key changes, the connection is refused.
- **Passwords in the keychain.** Passwords and passphrases are saved only in the system keychain, never in the app's files.
- **Local tunnels.** Tunnels opened on your computer listen on `localhost` only.
- **Protected production.** You are asked to confirm before pasting multiple lines, typing into several terminals or deleting files.
- **No telemetry.** The app connects only to the servers you choose. The one exception is the optional AI model, downloaded from Hugging Face when you ask for it.

Sessions are stored in `sessions.json`, without secrets:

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
| `npm run licenze` | Checks licenses and updates the list |
| `npm run motore` | On Macs with Apple silicon, builds the AI engine (needs CMake); the build runs it for you |

```text
src/               Interface: TypeScript, xterm.js, noVNC
src-tauri/src/     Rust engine
  ssh.rs           Connection, sign-in and host verification
  files.rs         SFTP and transfers
  sync.rs          Folder sync and external editor
  tunnel.rs        Tunnels
  server.rs        Dashboard
  net.rs           Telnet, serial, VNC and RDP
  ai.rs            Local model: download and engine
src-tauri/tests/   Tests against a real SSH server
```

### Contributing

Everyone works from a fork and a pull request: see [CONTRIBUTING.md](CONTRIBUTING.md). Found a security problem? Follow [SECURITY.md](SECURITY.md).

1. For a large change, open an [issue](https://github.com/BiosBrick/Shellhen/issues) first and describe the problem.
2. Read [LEGALE.md](LEGALE.md) (in Italian): no code, icons or text taken from other clients.
3. Before opening a pull request, run `npm run build`, `npm run testi` and `cargo test`. If you change dependencies, run `npm run licenze` too.

## License

Shellhen is released under the [Apache License 2.0](LICENSE): you can use, modify and redistribute it, even commercially, as long as you keep the license and copyright notices. It comes without warranty. Contributions are accepted under the same license.

Licenses of the bundled components are in [LICENZE-TERZE-PARTI.txt](LICENZE-TERZE-PARTI.txt).

Shellhen is built with [Tauri](https://tauri.app), [russh](https://github.com/Eugeny/russh), [xterm.js](https://xtermjs.org), [noVNC](https://novnc.com) and, on Mac, [llama.cpp](https://github.com/ggml-org/llama.cpp). The optional model is [Gemma 4 E2B](https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf) by Google, under Apache 2.0; Shellhen is not affiliated with Google. All trademarks belong to their respective owners.

<div align="center">
<br>
<img src="assets/icon.svg" width="64" alt="">
<br>
<sub><a href="#features">Back to features</a></sub>
</div>

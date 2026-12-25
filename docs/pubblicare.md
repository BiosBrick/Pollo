# Pubblicare una versione nei gestori di pacchetti

Per chi mantiene il progetto. La CI prepara i file a ogni versione, ma non pubblica niente: servono account e chiavi che ha solo una persona.

## Che cosa prepara la CI

A ogni tag `v*`, in fondo alla pagina del workflow Build, c'è l'archivio `Gestori`:

| Cartella | Per | Dove va |
| --- | --- | --- |
| `winget` | Windows | Una pull request a `microsoft/winget-pkgs` |
| `homebrew` | macOS | Il repository `BiosBrick/homebrew-tap` |
| `aur` | Arch Linux | Il repository `shellhen-bin` su AUR |

Le impronte sono quelle dei pacchetti di quella stessa esecuzione. Nella pagina della versione carica proprio quelli, senza cambiare i nomi: con altri file l'installazione si ferma. Se rilanci la compilazione, riprendi anche l'archivio.

Per prepararli a mano: `node scripts/gestori.mjs CARTELLA-DEI-PACCHETTI CARTELLA-DI-USCITA`.

## winget

1. Pubblica prima la versione su GitHub: gli indirizzi devono funzionare.
2. Su Windows prova i file: `winget validate --manifest CARTELLA`, poi `winget install --manifest CARTELLA`.
3. Apri la pull request con la cartella `manifests` così com'è. Microsoft la controlla; un programma non firmato può richiedere più tempo.

## Homebrew

1. Crea una volta sola il repository pubblico `BiosBrick/homebrew-tap`.
2. A ogni versione copia `Casks/shellhen.rb`.
3. Provalo: `brew install --cask biosbrick/tap/shellhen`, poi `brew audit --cask biosbrick/tap/shellhen`.

Il catalogo principale di Homebrew chiede un'app firmata e autenticata da Apple.

## AUR

1. Serve un account su AUR con una chiave SSH.
2. In cima a `PKGBUILD` scrivi chi lo mantiene.
3. Su Arch provalo con `makepkg -si` e controlla che `makepkg --printsrcinfo` dia lo stesso contenuto di `.SRCINFO`.
4. Pubblica i due file nel repository `shellhen-bin`.

## Ciò che non è preparato

- **Repository apt e dnf.** Servono una chiave GPG del progetto e un posto dove tenere gli indici firmati, per esempio GitHub Pages. La chiave va creata da una persona e tenuta fuori dal repository: chi la possiede può aggiornare tutti i computer.
- **Flathub.** Servono un account e una revisione. Un'app chiusa nella sua sandbox non raggiunge da sola `~/.ssh`, l'agent SSH, le porte seriali e la shell del computer: prima va deciso che cosa permettere.
- **Aggiornamento dentro l'app.** Serve la coppia di chiavi di Tauri (`npx tauri signer generate`): la parte pubblica va nel programma, quella privata nei segreti della CI. Finché non c'è, l'app avvisa soltanto e porta alla pagina della versione.

## Righe per il README

Da aggiungere solo quando il comando funziona davvero:

| Sistema | Comando |
| --- | --- |
| Windows | `winget install BiosBrick.Shellhen` |
| macOS | `brew install --cask biosbrick/tap/shellhen` |
| Arch Linux | `yay -S shellhen-bin` |

Togliere il pacchetto non tocca connessioni e impostazioni: stanno nella cartella dell'utente, che nessuno di questi file elimina.

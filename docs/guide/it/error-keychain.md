# Il portachiavi non salva

Shellhen conserva le password nel portachiavi del sistema, se non hai scelto altro. Se il portachiavi non risponde, la password non viene salvata da nessuna parte: ti sarà chiesta di nuovo.

## Che cosa fare

1. Su macOS, sblocca il portachiavi e consenti l'accesso a Shellhen quando il sistema lo chiede.
2. Su Linux serve un servizio come GNOME Keyring o KWallet, avviato e sbloccato.
3. Su Windows, le password sono in Gestione credenziali: controlla che un criterio aziendale non lo impedisca.
4. Riprova la connessione e spunta di nuovo **Ricorda nel portachiavi**.

La connessione funziona lo stesso: cambia solo che scrivi la password ogni volta.

Se su questo computer un portachiavi non c'è, puoi [usare la cassaforte](password-vault.md).

## Se la chiave è cambiata

Nel portachiavi c'è anche la chiave che cifra le versioni dei file, la cronologia dei comandi e i dati del **Controllo dei server**. Se è andata persa, quei dati non si possono più leggere: succede per esempio copiando i file di Shellhen su un altro computer.

- Per la cronologia, in Impostazioni premi **Elimina tutta…**: quella nuova riparte da vuota.
- Per il controllo di un server, premi **Elimina i ritratti…** nel suo risultato.

Sui server non cambia nulla.

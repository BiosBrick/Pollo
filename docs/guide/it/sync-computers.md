# Gli stessi dati su più computer

Connessioni, identità, ricette e valori delle cartelle stanno in un file cifrato, in un posto tuo: una cartella sincronizzata, una chiavetta o un tuo server. Il progetto Shellhen non riceve nulla.

## Il primo computer

1. Apri **Impostazioni**, poi **Copie di sicurezza**. Accanto a **Gli stessi dati su più computer** premi **Apri…**.
2. Scegli **Dove tenere il file** e premi **Continua**.
3. Scrivi due volte una passphrase di almeno 12 caratteri. Quattro o cinque parole a caso vanno bene.
4. Guarda che cosa va nel file, poi premi **Unisci**.

> Se perdi la passphrase il file non si apre più, e nessuno può recuperarla. I dati restano sui computer che li hanno già.

## Gli altri computer

1. Fai gli stessi passi e scegli la stessa cartella o lo stesso file sul server.
2. Scrivi la passphrase di prima.
3. Controlla che cosa arriva, poi premi **Unisci**.

## Dopo

- Con una cartella il file si aggiorna da solo mentre l'app è aperta. Con un server premi **Sincronizza ora** quando vuoi.
- Puoi lavorare senza linea su più computer: al ritorno le modifiche si uniscono voce per voce.
- Se la stessa voce è cambiata da due parti, scegli tu quale tenere. Lo stesso vale per una voce eliminata di qua e cambiata di là.
- Eliminazioni, comandi che partono da soli, cambi di indirizzo, connessioni in chiaro e altre modifiche delicate aspettano sempre il tuo sì.
- Le ricette arrivate da un altro computer si rileggono prima di usarle.

- Se usi la cassaforte ed è bloccata, l'aggiornamento automatico aspetta che la sblocchi. Con **Sincronizza ora** ti chiede di sbloccarla.

## Che cosa resta fuori

- Le password e le chiavi segrete di S3, se non accendi **Anche le password**. Chi ha il file e la passphrase le avrebbe tutte. Una password cambiata da sola parte con la modifica successiva, oppure con **Sincronizza ora**.
- La voce da usare di un gestore di password: si sceglie su ogni computer, e una password che arriva dal file non ne prende il posto.
- I file delle chiavi private: nel file c'è solo dove si trovano.
- Le preferenze del computer, le registrazioni e la cronologia.
- Le connessioni che seguono `~/.ssh/config` e quelle del catalogo della squadra.

## Se qualcosa non va

- La cartella non si trova: collega la chiavetta o il disco di rete. I dati di questo computer restano dove sono.
- Il file è danneggiato o la passphrase è sbagliata: Shellhen si ferma e non lo tocca.
- Un file nuovo con un'altra passphrase: premi **Scollega…** su ogni computer, sposta il file vecchio e ricomincia.

## Leggere il file senza Shellhen

Il file `shellhen.age` usa il formato aperto age, con una passphrase. Con il programma `age` si legge così:

```
age -d shellhen.age > dati.json
```

Dentro c'è il JSON di **Esporta tutto**, quindi si può usare anche con **Importa tutto**. Le parti sono queste:

- `sessions`, `identities` e `recipes`: gli elenchi, una voce per oggetto, ognuna con il suo `id`.
- `settings.folders`: i valori delle cartelle, con il percorso della cartella come nome.
- `passwords`: solo se le hai accese. Il nome è l'`id` della connessione, oppure `identity:` e l'`id` dell'identità.
- `sync`: serve a unire. `seen` dice fino a quale modifica di ogni computer il file è aggiornato; `marks` dice quale computer ha scritto ogni gruppo di campi, e quando.

Il file `dati.json` non è cifrato: eliminalo appena hai finito.

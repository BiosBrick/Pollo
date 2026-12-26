# Aprire un cloud, un archivio S3 o un FTP

Non tutti i file stanno dietro SSH. Shellhen apre anche i cloud con WebDAV, gli archivi S3 e gli hosting con FTP, con lo stesso gestore file, la stessa coda e le stesse conferme.

## Collegarsi

1. Nella pagina **Le tue connessioni** premi **Nuovo** e scegli **Gestire file**.
2. Scegli **Cloud con WebDAV**, **Archivio S3** oppure **Hosting con FTP**.
3. Scrivi i dati che ti ha dato il servizio. In **Indirizzo** puoi incollare l'indirizzo intero, come `https://cloud.esempio.it/dav`: il resto si compila da solo.
4. Password e chiave segreta si scrivono in **Accesso**, oppure quando Shellhen le chiede. Se le salvi, restano su questo computer, nel portachiavi o nella cassaforte.
5. Premi **Salva e connetti**.

## I dati che servono

- WebDAV: indirizzo, nome utente e password. Se il cloud usa i codici a due fattori, di solito serve una password per le app, che si crea nelle sue impostazioni.
- S3: indirizzo del servizio, **Chiave di accesso**, **Chiave segreta** e il nome del contenitore. Usa una chiave che apre solo quel contenitore.
- FTP: indirizzo, nome utente e password dell'hosting. Se l'hosting offre anche SFTP, preferiscilo.

## La protezione

- La connessione è cifrata con TLS e il certificato si controlla sempre.
- Se il certificato non è valido, per esempio su un NAS di casa, Shellhen mostra la sua impronta e chiede. Accetta solo se è quella giusta: la risposta vale per quel server, e se il certificato cambia la domanda torna.
- Con **No, in chiaro** chi è sulla stessa rete può leggere i file e, con FTP e WebDAV, anche la password. Shellhen lo scrive e chiede prima di collegarsi.

## Che cosa cambia da un posto all'altro

- In nessuno di questi posti ci sono terminale, ricerca nelle sottocartelle e modalità amministratore. Ciò che non si può fare è spento, con il motivo.
- S3 e WebDAV non tengono la data e i permessi dei file caricati. FTP li tiene solo se il server lo sa fare.
- Dove le date non si tengono, la sincronizzazione considera uguale un file con la stessa grandezza e una copia più recente.
- Su S3 una cartella non si può rinominare, e i contenitori si creano e si eliminano dal sito del servizio.
- WebDAV funziona con nome e password semplici: altri modi di entrare non ci sono.
- Per passare da un proxy ci sono SOCKS5, HTTP e un server SSH, non un programma.

## Se qualcosa non va

- [Accesso negato](error-sign-in.md)
- [Il computer non risponde](error-timeout.md)

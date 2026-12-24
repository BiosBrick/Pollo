# Regole legali del progetto

Regole pratiche per ridurre i rischi. Non sono un parere legale: prima di vendere o distribuire l'app falle verificare a un professionista.

## Codice, grafica e testi

- Tutto il codice del progetto è scritto da zero, a partire da standard pubblici (RFC per SSH, SFTP, Telnet e SOCKS5) e dalle API documentate delle librerie.
- Non si copiano codice, icone, testi, schermate o documentazione di altri client. Non si decompilano prodotti concorrenti.
- Le funzioni comuni a tutti i client (schede, SFTP, tunnel) si realizzano con un'interfaccia nostra.
- Le icone sono disegnate per questo progetto. I font sono quelli del sistema, non vengono distribuiti.

## Licenza del progetto

- Il progetto è distribuito con licenza Apache-2.0: `LICENSE` contiene il testo ufficiale e non va modificato, `NOTICE` la nota di copyright.
- La licenza non concede l'uso del nome e del logo (articolo 6).

## Dipendenze

- Sono ammesse solo le licenze elencate in `scripts/licenze.mjs`. GPL, LGPL e AGPL non sono ammesse, salvo pacchetti che offrono anche un'alternativa permissiva.
- La CI si ferma se compare una licenza non ammessa.
- `LICENZE-TERZE-PARTI.txt` va rigenerato a ogni cambio di dipendenze ed è consultabile nell'app.
- I componenti MPL-2.0 (tra cui noVNC) si usano senza modifiche. Se un giorno se ne modifica un file, i sorgenti di quel file vanno pubblicati con licenza MPL-2.0.

## Programmi esterni

- Su Linux si distribuiscono solo `.deb` e `.rpm`, che usano WebKitGTK del sistema. Un AppImage la incorporerebbe, con gli obblighi della licenza LGPL.
- Server X, client RDP e agent SSH non sono inclusi: l'app usa quelli che l'utente ha già installato.

## AI locale

- Il motore è llama.cpp (MIT), compilato da `scripts/motore.mjs` da un commit preciso e senza modifiche. Le licenze sue e del codice che contiene finiscono nell'app, in `LICENZE-MOTORE.txt`.
- Il modello (Gemma 4 E2B, Apache 2.0) non è incluso nei pacchetti: lo scarica l'utente dalla pagina ufficiale di Google su Hugging Face. Prima di cambiarlo va controllata la licenza: alcune versioni precedenti di Gemma ne hanno una più restrittiva.
- "Gemma" si usa solo per dire quale modello è, precisando che non c'è affiliazione con Google.

## Nomi e marchi

- I nomi di altri prodotti compaiono solo dove servono a indicare compatibilità. Non si usano loghi altrui, né formule come "alternativa a…" nel nome o nell'icona.
- Il nome è "Shellhen". "SSH" si usa solo per descrivere il protocollo: SSH Communications Security lo ha rivendicato come marchio anche verso nomi di prodotti di terzi (caso OpenSSH, 2001).
- "Pollo", usato fino alla 0.1.0, è stato abbandonato perché "Pollo AI" è un marchio registrato negli USA per servizi informatici.
- Prima di una pubblicazione va fatta una ricerca di anteriorità su EUIPO, UIBM e USPTO.

## Dati e crittografia

- L'app non raccoglie dati e non contatta servizi propri: si collega solo ai server scelti dall'utente.
- Contiene crittografia: chi la distribuisce fuori dall'UE o negli store deve verificare gli obblighi sull'esportazione.

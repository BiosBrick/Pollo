# Entrare con un dispositivo di sicurezza

Un dispositivo di sicurezza è una piccola chiave da collegare al computer: la parte segreta non ne esce mai, e firma solo quando lo tocchi. Shellhen lo usa tramite l'agent SSH, il programma che conserva le chiavi.

> Beta: provato con dispositivi simulati e un vero server SSH, non ancora con quelli in commercio. Se il tuo non funziona, faccelo sapere.

## Che cosa serve

- OpenSSH 8.2 o successivo, su questo computer e sul server.
- Un agent che sappia usare questi dispositivi. Quello compreso in macOS di solito non può: usa quello di un OpenSSH completo.

## Creare la chiave

1. Collega il dispositivo e apri un terminale su questo computer.
2. Scrivi il comando qui sotto. Se il dispositivo rifiuta, scrivi `ecdsa-sk` al posto di `ed25519-sk`.
3. Scrivi il PIN del dispositivo se ti viene chiesto, e toccalo quando lampeggia.

```sh
ssh-keygen -t ed25519-sk
```

## Metterla sul server

1. Copia il contenuto del file che finisce in `.pub`.
2. Sul server aggiungilo come nuova riga in `~/.ssh/authorized_keys`.

## Darla all'agent

1. Scrivi il comando qui sotto, con il nome del tuo file.
2. In Shellhen premi **Nuovo** e crea la connessione, o cambiane una con **Modifica…**.
3. In **Accesso** scegli Agent, poi la chiave. Con **Automatico** viene provata insieme alle altre.

```sh
ssh-add ~/.ssh/id_ed25519_sk
```

Quando ti connetti, Shellhen dice quando toccare il dispositivo. Se serve un PIN lo chiede l'agent: non scriverlo mai in Shellhen.

> Crea una seconda chiave su un altro dispositivo, o tieni un altro modo per entrare: se perdi l'unico, resti fuori.

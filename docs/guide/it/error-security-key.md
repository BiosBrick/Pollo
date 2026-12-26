# Il dispositivo di sicurezza non firma

Il server era pronto a farti entrare, ma il dispositivo non ha risposto, o l'agent non riesce a usarlo.

## Che cosa fare

1. Controlla che il dispositivo sia collegato, poi riprova a connetterti.
2. Quando lampeggia, toccalo. C'è circa un minuto e mezzo.
3. Se non lampeggia, togli la chiave dall'agent e aggiungila di nuovo: `ssh-add -d`, poi `ssh-add`, con il nome del tuo file.
4. Se nella connessione hai scelto il file di chiave, in **Accesso** scegli Agent.

Se serve un PIN lo chiede l'agent, a volte in una finestra dietro le altre.

Come si prepara il dispositivo: [Entrare con un dispositivo di sicurezza](security-key.md).

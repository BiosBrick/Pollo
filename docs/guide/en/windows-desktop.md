# Open the desktop of a Windows PC

The screen of the PC opens in a tab, with keyboard, mouse and shortcuts. It works with Windows Remote Desktop (RDP).

## Prepare the PC

1. On the PC turn on "Remote Desktop" in the system settings. It needs a Pro, Enterprise or Server edition.
2. Note the name or address of the PC and the user you sign in with.

## Open it

1. Create an RDP connection with the address and the user name. For a domain user type `DOMAIN\user`.
2. The first time, Shellhen shows the certificate of the PC. If you can, compare the SHA-1 fingerprint with the one shown on the PC, then press **I trust it, connect**.
3. Type the password. With **Remember in the keychain** it will not be asked again.

If you change the size of the window, the screen of the PC follows when the server allows it; otherwise it is scaled down.

## Copy and paste

The clipboard is not shared on its own. **Send clipboard** puts on the PC the text you copied here, and then you paste it there. **Copy from server** brings here the text copied on the PC.

## If something is wrong

- A key types the wrong character: in **Edit**, **Advanced**, **Keyboard** choose the same layout set on the PC.
- The PC can be reached only through another server: in **Advanced** choose that server in **Go through (jump host)**.
- You need the sound of the PC, which the tab does not have: in **Advanced**, under **Where it opens**, choose **System program**. It opens the Windows client, Windows App on the Mac or FreeRDP on Linux.

> Windows renews its certificate by itself about every six months, and then Shellhen stops and asks. If nobody knows about the change, do not connect.

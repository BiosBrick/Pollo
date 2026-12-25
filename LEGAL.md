# Legal rules of the project

This is the English version of [LEGALE.md](LEGALE.md). When one changes, the other changes too.

Practical rules to reduce risks. They are not legal advice: before selling or distributing the app, have a professional check them.

## Code, graphics and texts

- All the code of the project is written from scratch, starting from public standards (RFCs for SSH, SFTP, Telnet, SOCKS5, HTTP, WebDAV and FTP; for S3 the public documentation of the service) and from the documented APIs of the libraries.
- Code, icons, texts, screenshots and documentation of other clients are not copied. Competing products are not decompiled.
- Features common to all clients (tabs, SFTP, tunnels) are made with an interface of our own.
- The icons are drawn for this project. The fonts are those of the system and are not distributed.

## License of the project

- The project is distributed under the Apache-2.0 license: `LICENSE` holds the official text and must not be changed, `NOTICE` holds the copyright notice.
- The license does not grant the use of the name and the logo (section 6).

## Dependencies

- Only the licenses listed in `scripts/licenze.mjs` are allowed. GPL, LGPL and AGPL are not allowed, except for packages that also offer a permissive alternative.
- CI stops if a license that is not allowed appears.
- `LICENZE-TERZE-PARTI.txt` must be generated again at every change of dependencies, and can be read in the app.
- MPL-2.0 components (noVNC among them) are used without changes. If one of their files is ever changed, the source of that file must be published under the MPL-2.0 license.

## External programs

- On Linux only `.deb` and `.rpm` are distributed: they use the system's WebKitGTK. An AppImage would embed it, with the obligations of the LGPL license.
- X server, system RDP client and SSH agent are not included: the app uses those the user has already installed.
- For the X server the app opens the official page (VcXsrv on Windows, XQuartz on macOS) and starts the installed one, as a separate process. It does not download it and does not install it.

### An X server in the Windows package

VcXsrv was checked piece by piece, from the sources of the main branch and from the installation script, in December 2026 (latest published version: 21.1.16.1). Outcome: it is not included.

| Piece | License | Allowed here |
| --- | --- | --- |
| VcXsrv as a whole (`COPYING`) | GPL-3.0 | No |
| `libregex`, from the GNU C library | LGPL-2.1 or later | No |
| `libgcc_s_sjlj-1.dll`, `libiconv-2.dll`, distributed already compiled | From libgcc and libiconv: GPL with an exception and LGPL; the installation script does not add their texts | No |
| `vcruntime140.dll`, `msvcp140.dll` | Microsoft's terms for redistribution | To be checked |
| X.Org (`xorg-server`, `libX11`, `libxcb` and similar), pixman, PuTTY `plink` | MIT and similar | Yes |
| OpenSSL 3, `pthreads` | Apache-2.0 | Yes |
| FreeType | FTL or GPL-2.0, your choice | FTL, with credit |
| Mesa | Mostly MIT, with files under other licenses | To be checked file by file |
| X.Org fonts | One license per family | To be checked one by one |

The compatible way would be to build only the X.Org server for Windows without the GPL and LGPL parts: a job of its own, with security maintenance on the project's shoulders.

## Local AI

- The engine is llama.cpp (MIT), built by `scripts/motore.mjs` from a precise commit and without changes. Its licenses, and those of the code it contains, end up in the app, in `LICENZE-MOTORE.txt`.
- The model (Gemma 4 E2B, Apache 2.0) is not included in the packages: the user downloads it from Google's official page on Hugging Face. Before changing it, check the license: some earlier versions of Gemma have a more restrictive one.
- "Gemma" is used only to say which model it is, making clear that there is no affiliation with Google.

## Names and trademarks

- The names of other products appear only where they are needed to state compatibility. Other people's logos are not used, nor phrases such as "alternative to…" in the name or in the icon.
- The name is "Shellhen". "SSH" is used only to describe the protocol: SSH Communications Security has claimed it as a trademark also against names of third-party products (the OpenSSH case, 2001).
- "Pollo", used up to 0.1.0, was dropped because "Pollo AI" is a registered trademark in the USA for computer services.
- Before a publication, a search for earlier rights must be made on EUIPO, UIBM and USPTO.

## Data and encryption

- The app collects no data and has no services of its own: it connects only to the servers chosen by the user. With the user's yes it also contacts Hugging Face, for the AI model, and GitHub, for new versions: neither request carries data about the user.
- It contains encryption: whoever distributes it outside the EU or in app stores must check the export obligations.

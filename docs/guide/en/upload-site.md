# Upload a site or a file

You do not need to know any commands. You need three things, found in your provider's email or control panel under SSH or SFTP: address, user name and password.

![The file manager: this computer on the left, the server on the right, with one file selected](upload-site.webp)

## The first time

1. On the **Your connections** page press **New**.
2. Choose **Manage files**, then **Web space or hosting**.
3. Fill in **Address** and **User name**, and the password below them. It stays on this computer, in the keychain or in the vault.
4. Press **Save and connect**.
5. Shellhen shows the server's fingerprint, which works like an identity card. If your provider publishes it, compare the two. Then press **I trust it, connect**.

## Copy the files

1. The files of this computer are on the left, those of the server on the right.
2. On the right, double-click the folder of the site. It is often called `public_html`, `www` or `htdocs`: if you are not sure, ask your provider.
3. On the left, find your files and drag them to the right. Or select them and press **Upload**.
4. If a file is already there, Shellhen asks what to do: choose and press **Continue**.
5. Open the site in your browser and reload the page.

Next time, one click on the connection is enough, on the **Your connections** page.

## If something goes wrong

- [Access denied](error-sign-in.md)
- [Permission denied on a file](error-permission.md)

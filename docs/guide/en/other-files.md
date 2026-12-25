# Open a cloud, an S3 storage or an FTP

Not all files live behind SSH. Shellhen also opens clouds with WebDAV, S3 storage and hosting with FTP, with the same file manager, the same queue and the same confirmations.

## Connect

1. On the **Your connections** page press **New** and choose **Manage files**.
2. Choose **Cloud with WebDAV**, **S3 storage** or **Hosting with FTP**.
3. Enter the details the service gave you. In **Address** you can paste the whole address, such as `https://cloud.example.com/dav`: the rest is filled in for you.
4. Password and secret key go in **Sign-in**, or are entered when Shellhen asks. If you save them, they stay on this computer, in the keychain or in the vault.
5. Press **Save and connect**.

## What you need

- WebDAV: address, user name and password. If the cloud uses two-factor codes, you usually need an app password, created in its settings.
- S3: address of the service, **Access key**, **Secret key** and the name of the bucket. Use a key that opens only that bucket.
- FTP: address, user name and password of the hosting. If the hosting also offers SFTP, prefer that.

## Protection

- The connection is encrypted with TLS and the certificate is always checked.
- If the certificate is not valid, for example on a home NAS, Shellhen shows its fingerprint and asks. Accept only if it is the right one: the answer applies to that server, and if the certificate changes the question comes back.
- With **No, in the clear** anyone on the same network can read the files and, with FTP and WebDAV, the password too. Shellhen says so and asks before connecting.

## What changes from one place to another

- None of these places has a terminal, search in subfolders or administrator mode. What cannot be done is turned off, with the reason.
- S3 and WebDAV do not keep the date and permissions of uploaded files. FTP keeps them only if the server can.
- Where dates are not kept, syncing treats a file with the same size and a newer copy as the same.
- On S3 a folder cannot be renamed, and buckets are created and deleted from the website of the service.
- WebDAV works with a plain name and password: other ways to sign in are not available.
- To go through a proxy there are SOCKS5, HTTP and an SSH server, not a program.

## If something goes wrong

- [Access denied](error-sign-in.md)
- [The computer is not answering](error-timeout.md)

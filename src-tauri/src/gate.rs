//! Il passaggio tra Shellhen e il suo connettore per gli agenti AI: un canale di questo
//! computer, aperto al solo utente che lo ha creato. Mai una porta di rete.
//! Il progetto è in docs/agenti-ai.md.

use std::path::Path;

use crate::past::private_dir;
use crate::ssh::{err, Res};

#[cfg(unix)]
mod system {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;

    use tokio::net::{UnixListener, UnixStream};

    use super::*;

    pub type Caller = UnixStream;
    pub type Line = UnixStream;

    pub struct Gate {
        listener: UnixListener,
        path: PathBuf,
        owner: u32,
    }

    pub fn open(dir: &Path) -> Res<Gate> {
        let dir = dir.join("agent");
        private_dir(&dir)?;
        // Poteva esserci già, con altri permessi o come rimando a un'altra cartella.
        if !dir.symlink_metadata().map_err(err)?.is_dir() {
            return Err("La cartella del connettore non è utilizzabile".into());
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
        let path = dir.join("socket");
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            return Err("Il connettore è già acceso in un'altra copia di Shellhen".into());
        }
        // Rimasto da una chiusura improvvisa.
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(err)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(err)?;
        let owner = path.symlink_metadata().map_err(err)?.uid();
        Ok(Gate { listener, path, owner })
    }

    impl Gate {
        /// Il prossimo programma che si collega, se è dello stesso utente.
        pub async fn next(&mut self) -> std::io::Result<Caller> {
            loop {
                let (s, _) = self.listener.accept().await?;
                if s.peer_cred().is_ok_and(|c| c.uid() == self.owner) {
                    return Ok(s);
                }
            }
        }
    }

    impl Drop for Gate {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// Dalla parte del connettore.
    pub async fn knock(dir: &Path) -> std::io::Result<Line> {
        UnixStream::connect(dir.join("agent/socket")).await
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;
    use std::path::PathBuf;

    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};

    use super::*;

    pub type Caller = NamedPipeServer;
    pub type Line = NamedPipeClient;

    #[repr(C)]
    struct Attributes {
        length: u32,
        descriptor: *mut c_void,
        inherit: i32,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text: *const u16, revision: u32, out: *mut *mut c_void, size: *mut u32) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    pub struct Gate {
        name: String,
        path: PathBuf,
        ready: NamedPipeServer,
    }

    /// Un'attesa sul canale. `first`: nessuno deve avere già preso il nome.
    fn wait(name: &str, first: bool) -> std::io::Result<NamedPipeServer> {
        // Solo il proprietario, senza ereditare altro: di base una pipe la leggono tutti.
        let text: Vec<u16> = "D:P(A;;GA;;;OW)\0".encode_utf16().collect();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: il testo finisce con uno zero; il descrittore vive fino a LocalFree, dopo la creazione.
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut a = Attributes { length: std::mem::size_of::<Attributes>() as u32, descriptor, inherit: 0 };
            let made = ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(name, (&mut a as *mut Attributes).cast());
            LocalFree(descriptor);
            made
        }
    }

    pub fn open(dir: &Path) -> Res<Gate> {
        let dir = dir.join("agent");
        private_dir(&dir)?;
        // Un nome fisso potrebbe averlo preso prima un altro programma: è a caso, e lo dice un file dell'utente.
        let name = format!(r"\\.\pipe\shellhen-{}", uuid::Uuid::new_v4().simple());
        let ready = wait(&name, true).map_err(err)?;
        let path = dir.join("pipe");
        crate::disk::write(&path, name.as_bytes())?;
        Ok(Gate { name, path, ready })
    }

    impl Gate {
        pub async fn next(&mut self) -> std::io::Result<Caller> {
            self.ready.connect().await?;
            let next = wait(&self.name, false)?;
            Ok(std::mem::replace(&mut self.ready, next))
        }
    }

    impl Drop for Gate {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub async fn knock(dir: &Path) -> std::io::Result<Line> {
        let name = std::fs::read_to_string(dir.join("agent").join("pipe"))?;
        if !name.starts_with(r"\\.\pipe\shellhen-") {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        // Tutte occupate, per un momento: la prossima si sta aprendo.
        for _ in 0..20 {
            match ClientOptions::new().open(&name) {
                Err(e) if e.raw_os_error() == Some(231) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
                r => return r,
            }
        }
        Err(std::io::ErrorKind::TimedOut.into())
    }
}

pub use system::{knock, open, Caller, Gate, Line};

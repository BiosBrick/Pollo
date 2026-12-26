//! Il computer sta per sospendersi. Per ora lo dice solo macOS: altrove la cassaforte si blocca al
//! risveglio, prima che qualcuno la usi (vedi `secrets.rs`).

/// `act` parte prima della sospensione, sul thread che riceve l'avviso: dev'essere breve.
#[cfg(target_os = "macos")]
pub fn before(act: impl Fn() + Send + Sync + 'static) {
    use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
    let block = block2::RcBlock::new(move |_| act());
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: il nome è una costante del sistema, e `act` si può chiamare da ogni thread.
    let observer = unsafe { center.addObserverForName_object_queue_usingBlock(Some(NSWorkspaceWillSleepNotification), None, None, &block) };
    // Vale finché vive l'app.
    std::mem::forget(observer);
}

#[cfg(not(target_os = "macos"))]
pub fn before(_: impl Fn() + Send + Sync + 'static) {}

#[cfg(test)]
mod tests {
    #![cfg(target_os = "macos")]
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn avviso_di_sospensione() {
        static HEARD: AtomicUsize = AtomicUsize::new(0);
        super::before(|| { HEARD.fetch_add(1, Ordering::SeqCst); });
        // Questo avviso resta dentro il processo della prova: il computer non si sospende.
        let center = objc2_app_kit::NSWorkspace::sharedWorkspace().notificationCenter();
        unsafe { center.postNotificationName_object(objc2_app_kit::NSWorkspaceWillSleepNotification, None) };
        assert_eq!(HEARD.load(Ordering::SeqCst), 1);
    }
}

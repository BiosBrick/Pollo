fn main() {
    // Fa parte del pacchetto: deve esistere anche dove il motore AI non è stato compilato (scripts/motore.mjs).
    let note = std::path::Path::new("engine/LICENZE-MOTORE.txt");
    if !note.exists() {
        let _ = std::fs::create_dir_all("engine").and_then(|_| std::fs::write(note, "Motore AI non incluso in questa versione.\n"));
    }
    tauri_build::build()
}

//! Offline native host. No desktop state, credentials or output device required.
use retune_app::lastfm::storage::ImportSessionStore;
use std::{env, fs, path::Path, time::Instant};

fn checkpoint(path: &Path) -> Result<(), String> {
    // Even loading can quarantine a bad checkpoint. Only ever touch a sandbox.
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let copy = dir.path().join("lastfm-import.json");
    fs::copy(path, &copy).map_err(|e| e.to_string())?;
    let store = ImportSessionStore::new(dir.path());
    let start = Instant::now();
    let session = store.load()?.ok_or("No valid standalone checkpoint")?;
    println!("load {:?}", start.elapsed());
    for _ in 0..5 {
        let start = Instant::now();
        store.save(&session)?;
        println!("save {:?}", start.elapsed());
    }
    println!(
        "bytes {}",
        fs::metadata(copy).map_err(|e| e.to_string())?.len()
    );
    Ok(())
}

fn main() -> Result<(), String> {
    checkpoint(Path::new(
        &env::args_os().nth(1).ok_or("expected checkpoint path")?,
    ))
}

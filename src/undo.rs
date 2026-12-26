use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const KEEP: usize = 50;

/// One finished `update_messages` call and what its messages looked like before.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub at: i64,
    pub action: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    /// Survives moves, unlike the message id.
    pub global_id: i64,
    pub account: String,
    pub subject: String,
    pub mailbox: String,
    pub labels: Vec<String>,
    pub read: bool,
    /// Mail's flag index, -1 without a flag.
    pub flag: i64,
    /// Mailbox that holds the message since the change.
    pub now_in: i64,
}

fn path() -> Result<PathBuf> {
    Ok(crate::fts::index_path()?.with_file_name("undo.json"))
}

pub fn load() -> Vec<Entry> {
    path().ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn add(entry: Entry) -> Result<()> {
    let mut all = load();
    all.push(entry);
    let skip = all.len().saturating_sub(KEEP);
    save(&all[skip..])
}

/// Keeps only `left` of an entry, or drops it when nothing is left to restore.
pub fn shrink(id: &str, left: Vec<Item>) -> Result<()> {
    let mut all = load();
    if let Some(e) = all.iter_mut().find(|e| e.id == id) {
        e.items = left;
    }
    all.retain(|e| !e.items.is_empty());
    save(&all)
}

/// Written next to the target and renamed, because several servers may run at once.
fn save(entries: &[Entry]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let p = path()?;
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(&serde_json::to_vec(entries)?)?;
    std::fs::rename(&tmp, &p).with_context(|| format!("cannot write {}", p.display()))
}

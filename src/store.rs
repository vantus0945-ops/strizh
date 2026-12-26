//! Files on disk: keys, the session, and a small cache that makes the window useful before the network answers.

use crate::model::{Chat, File, Folder, Msg};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const CACHED_CHATS: usize = 400;
const CACHED_MESSAGES: usize = 80;

#[derive(Clone, Serialize, Deserialize)]
pub struct Keys {
    pub api_id: i32,
    pub api_hash: String,
}

#[derive(Clone)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        for d in [dir.clone(), dir.join("chats"), dir.join("media")] {
            // Only the owner may look inside: there are messages and the session there.
            fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
        }
        Ok(Self { dir })
    }

    pub fn default_dir() -> PathBuf {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join("Library/Application Support/Strizh")
    }

    pub fn keys(&self) -> Option<Keys> {
        read(&self.dir.join("keys.json"))
    }

    pub fn session(&self) -> PathBuf {
        self.dir.join("session.db")
    }

    pub fn media(&self, name: &str) -> PathBuf {
        self.dir.join("media").join(name)
    }

    pub fn photo(&self, id: i64) -> PathBuf {
        self.media(&format!("{id}.jpg"))
    }

    pub fn file(&self, f: &File) -> PathBuf {
        self.media(&format!("{}.{}", f.id, f.ext))
    }

    pub fn thumb(&self, id: i64) -> PathBuf {
        self.media(&format!("t{id}.img"))
    }

    pub fn chats(&self) -> Vec<Chat> {
        read(&self.dir.join("chats.json")).unwrap_or_default()
    }

    pub fn save_chats(&self, chats: &[Chat]) {
        write(&self.dir.join("chats.json"), &chats[..chats.len().min(CACHED_CHATS)]);
    }

    pub fn folders(&self) -> Vec<Folder> {
        read(&self.dir.join("folders.json")).unwrap_or_default()
    }

    pub fn save_folders(&self, folders: &[Folder]) {
        write(&self.dir.join("folders.json"), folders);
    }

    pub fn messages(&self, chat: i64) -> Vec<Msg> {
        read(&self.dir.join("chats").join(format!("{chat}.json"))).unwrap_or_default()
    }

    pub fn save_messages(&self, chat: i64, messages: &[Msg]) {
        let from = messages.len().saturating_sub(CACHED_MESSAGES);
        write(&self.dir.join("chats").join(format!("{chat}.json")), &messages[from..]);
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Written aside and renamed, so a crash never leaves half a file.
fn write<T: Serialize + ?Sized>(path: &Path, value: &T) {
    let tmp = path.with_extension("tmp");
    let result = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(&serde_json::to_vec(value)?)?;
        fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        eprintln!("cache: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn keeps_the_newest_messages_private() {
        let dir = std::env::temp_dir().join(format!("strizh-test-{}", std::process::id()));
        let store = Store::open(dir.clone()).unwrap();
        let all: Vec<_> = (0..200).map(|i| crate::demo::message(i, false, "текст", i as i64)).collect();
        store.save_messages(-5, &all);
        let back = store.messages(-5);
        assert_eq!(back.len(), CACHED_MESSAGES);
        assert_eq!(back.last().unwrap().id, 199);
        let mode = fs::metadata(dir.join("chats/-5.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(store.messages(6).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

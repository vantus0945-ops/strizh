//! Plain data shared by the network side and the interface.

use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    User,
    Bot,
    Group,
    Channel,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chat {
    pub id: i64,
    /// Lets the session address this chat again after a restart.
    pub auth: i64,
    pub name: String,
    pub username: Option<String>,
    pub kind: Kind,
    pub me: bool,
    pub pinned: bool,
    pub muted: bool,
    pub can_write: bool,
    pub unread: i32,
    pub read_out: i32,
    pub last: Option<Msg>,
    pub avatar: Option<PathBuf>,
    pub has_avatar: bool,
}

impl Chat {
    pub fn date(&self) -> i64 {
        self.last.as_ref().map_or(0, |m| m.date)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Style {
    Bold,
    Italic,
    Code,
    Strike,
    Underline,
    Link(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Photo {
    pub id: i64,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum FileKind {
    Video,
    Round,
    Gif,
    Voice,
    Music,
    Sticker,
    Other,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct File {
    pub id: i64,
    pub kind: FileKind,
    pub w: i32,
    pub h: i32,
    pub secs: f64,
    pub name: String,
    pub size: u64,
    pub ext: String,
    /// Heights from 0 to 31, only for voice messages.
    pub wave: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Sending {
    No,
    Pending,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Msg {
    pub id: i32,
    pub out: bool,
    pub sender: Option<String>,
    pub sender_id: i64,
    pub text: String,
    /// Byte ranges of `text`.
    pub styles: Vec<(usize, usize, Style)>,
    /// Seconds since 1970.
    pub date: i64,
    pub edited: bool,
    pub service: bool,
    pub media: Option<String>,
    pub photo: Option<Photo>,
    #[serde(default)]
    pub file: Option<File>,
    pub reply_to: Option<i32>,
    /// Pictures sent together share this number.
    #[serde(default)]
    pub album: Option<i64>,
    pub sending: Sending,
}

impl Msg {
    /// One line for the list of chats and for replies.
    pub fn preview(&self) -> String {
        let text = self.text.split_whitespace().take(24).collect::<Vec<_>>().join(" ");
        match (&self.media, text.is_empty()) {
            (Some(m), true) => m.clone(),
            (Some(m), false) => format!("{m}, {text}"),
            _ => text,
        }
    }
}

/// The messages shown together with message `ix`. Only pictures and videos make an album.
pub fn album(messages: &[Msg], ix: usize) -> Range<usize> {
    let Some(id) = messages.get(ix).and_then(|m| m.album) else { return ix..ix + 1 };
    let same = |m: &&Msg| m.album == Some(id);
    let from = ix - messages[..ix].iter().rev().take_while(same).count();
    let to = ix + messages[ix..].iter().take_while(same).count();
    let visual = |m: &Msg| m.photo.is_some() || m.file.as_ref().is_some_and(|f| f.kind == FileKind::Video);
    if messages[from..to].iter().all(visual) { from..to } else { ix..ix + 1 }
}

/// Telegram counts text in UTF-16 units, Rust in bytes.
pub fn utf16_to_bytes(text: &str, offset: i32, length: i32) -> Option<(usize, usize)> {
    let (from, to) = (offset.max(0) as usize, (offset + length).max(0) as usize);
    let (mut start, mut end, mut units) = (None, None, 0);
    for (ix, c) in text.char_indices() {
        if units >= from && start.is_none() {
            start = Some(ix);
        }
        if units >= to {
            end = Some(ix);
            break;
        }
        units += c.len_utf16();
    }
    let start = start?;
    let end = end.unwrap_or(text.len());
    (start < end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_utf16_offsets() {
        let text = "Привет 👋 мир";
        let (a, b) = utf16_to_bytes(text, 7, 2).unwrap();
        assert_eq!(&text[a..b], "👋");
        let (a, b) = utf16_to_bytes(text, 10, 3).unwrap();
        assert_eq!(&text[a..b], "мир");
        assert_eq!(utf16_to_bytes(text, 40, 2), None);
        assert_eq!(utf16_to_bytes(text, 0, 0), None);
        let (a, b) = utf16_to_bytes(text, 10, 99).unwrap();
        assert_eq!(&text[a..b], "мир");
    }

    #[test]
    fn albums_are_found_from_any_picture() {
        let mut all: Vec<_> = (0..6).map(|i| crate::demo::message(i, false, "", 0)).collect();
        for m in &mut all[1..4] {
            m.album = Some(7);
            m.photo = Some(Photo { id: 1, w: 1, h: 1 });
        }
        for ix in 1..4 {
            assert_eq!(album(&all, ix), 1..4);
        }
        assert_eq!(album(&all, 0), 0..1);
        assert_eq!(album(&all, 5), 5..6);
        all[2].photo = None; // a file among them: shown one by one
        assert_eq!(album(&all, 1), 1..2);
    }

    #[test]
    fn preview_is_one_line() {
        let mut m = crate::demo::message(1, false, "раз\nдва\n\nтри", 0);
        assert_eq!(m.preview(), "раз два три");
        m.media = Some("Фото".into());
        assert_eq!(m.preview(), "Фото, раз два три");
        m.text.clear();
        assert_eq!(m.preview(), "Фото");
    }
}

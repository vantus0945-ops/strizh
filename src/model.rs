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
    #[serde(default)]
    pub contact: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub seen: Seen,
    #[serde(default)]
    pub draft: String,
    /// Marked as unread by hand.
    #[serde(default)]
    pub marked: bool,
    /// Found by search, but not joined.
    #[serde(default)]
    pub outside: bool,
}

/// When a person was last seen. Seconds since 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Seen {
    #[default]
    Unknown,
    Online(i64),
    At(i64),
    Recently,
    Week,
    Month,
}

impl Chat {
    pub fn date(&self) -> i64 {
        self.last.as_ref().map_or(0, |m| m.date)
    }
}

/// Chats outside of basic groups and private ones number their messages on their own.
pub fn own_numbers(chat: i64) -> bool {
    chat <= -1_000_000_000_000
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Folder {
    pub id: i32,
    pub name: String,
    pub contacts: bool,
    pub strangers: bool,
    pub groups: bool,
    pub channels: bool,
    pub bots: bool,
    pub skip_muted: bool,
    pub skip_read: bool,
    pub skip_archived: bool,
    /// Numbers of chats; zero stands for the saved messages.
    pub pinned: Vec<i64>,
    pub include: Vec<i64>,
    pub exclude: Vec<i64>,
}

impl Folder {
    pub fn has(&self, c: &Chat) -> bool {
        let listed = |list: &[i64]| list.contains(&c.id) || (c.me && list.contains(&0));
        if listed(&self.pinned) || listed(&self.include) {
            return true;
        }
        if listed(&self.exclude)
            || (self.skip_muted && c.muted)
            || (self.skip_read && c.unread == 0 && !c.marked)
            || (self.skip_archived && c.archived)
        {
            return false;
        }
        match c.kind {
            Kind::User if c.contact || c.me => self.contacts,
            Kind::User => self.strangers,
            Kind::Bot => self.bots,
            Kind::Group => self.groups,
            Kind::Channel => self.channels,
        }
    }

    /// Chats pinned in the folder go first, in their own order.
    pub fn place(&self, c: &Chat) -> usize {
        self.pinned.iter().position(|id| *id == c.id || (*id == 0 && c.me)).unwrap_or(usize::MAX)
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

/// Where a forwarded message was first written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    /// Zero when the author hides the account.
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    pub count: i32,
    pub mine: bool,
    /// The number of a custom emoji. These and paid stars are only shown.
    pub custom: Option<i64>,
    pub paid: bool,
}

/// What the message will look like after a click, before Telegram answers. `None` clears.
pub fn react(reactions: &mut Vec<Reaction>, emoji: Option<&str>) {
    for r in reactions.iter_mut().filter(|r| r.mine && !r.paid) {
        r.mine = false;
        r.count -= 1;
    }
    if let Some(emoji) = emoji {
        match reactions.iter_mut().find(|r| r.emoji == emoji && r.custom.is_none() && !r.paid) {
            Some(r) => (r.count, r.mine) = (r.count + 1, true),
            None => reactions.push(Reaction { emoji: emoji.into(), count: 1, mine: true, custom: None, paid: false }),
        }
    }
    reactions.retain(|r| r.count > 0);
}

/// Old hearts and signs need a hint to be drawn in colour.
pub fn colored(emoji: &str) -> String {
    let mut chars = emoji.chars();
    match (chars.next(), chars.next()) {
        (Some('\u{2190}'..='\u{2bff}'), None) => format!("{emoji}\u{fe0f}"),
        _ => emoji.into(),
    }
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
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub forwarded: Option<Origin>,
    #[serde(default)]
    pub buttons: Vec<Vec<Button>>,
    /// Buttons instead of the keyboard; an empty list puts them away.
    #[serde(default)]
    pub keyboard: Option<Vec<Vec<String>>>,
    #[serde(default)]
    pub poll: Option<Poll>,
    #[serde(default)]
    pub card: Option<Card>,
    #[serde(default)]
    pub views: Option<i32>,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Press {
    Url(String),
    Data(Vec<u8>),
    Copy(String),
    Chat(i64),
    /// Payments, games and web apps stay in the official app.
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Button {
    pub text: String,
    pub press: Press,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub text: String,
    pub option: Vec<u8>,
    pub votes: i32,
    pub mine: bool,
    pub right: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Poll {
    pub id: i64,
    pub question: String,
    pub answers: Vec<Answer>,
    pub total: i32,
    pub closed: bool,
    pub many: bool,
    pub quiz: bool,
    pub public: bool,
}

impl Poll {
    pub fn voted(&self) -> bool {
        self.answers.iter().any(|a| a.mine)
    }

    /// New numbers. With `min` Telegram does not say which answer is mine.
    pub fn count(&mut self, news: &Poll, min: bool) {
        for a in &mut self.answers {
            if let Some(n) = news.answers.iter().find(|n| n.option == a.option) {
                a.votes = n.votes;
                if !min {
                    (a.mine, a.right) = (n.mine, n.right);
                }
            }
        }
        (self.total, self.closed) = (news.total, self.closed || news.closed);
    }
}

/// A web page, a contact or a place under the text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub site: String,
    pub title: String,
    pub text: String,
    pub open: Press,
}

#[derive(Clone, Debug)]
pub struct Person {
    pub id: i64,
    pub name: String,
    pub role: String,
    pub seen: Seen,
}

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub chat: i64,
    pub about: String,
    pub phone: String,
    pub username: String,
    pub birthday: String,
    pub count: Option<i32>,
    pub online: Option<i32>,
    pub blocked: bool,
    pub people: Vec<Person>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shared {
    Media,
    Files,
    Links,
    Music,
    Voices,
}

/// Stories of one person. Each one looks like a message with a picture or a video.
#[derive(Clone, Debug)]
pub struct Stories {
    pub chat: i64,
    pub name: String,
    pub items: Vec<Msg>,
    pub read: i32,
}

/// Marks like **bold**, __italic__, ~~struck~~ and `code`, as in the official app.
pub fn marks(text: &str) -> (String, Vec<(usize, usize, Style)>) {
    let (mut out, mut styles, mut open) = (String::new(), vec![], vec![]);
    let mut rest = text;
    'next: while let Some(c) = rest.chars().next() {
        for (mark, style) in [("**", Style::Bold), ("__", Style::Italic), ("~~", Style::Strike), ("`", Style::Code)] {
            let Some(after) = rest.strip_prefix(mark) else { continue };
            let code = open.iter().any(|(_, s)| *s == Style::Code);
            if let Some(ix) = open.iter().position(|(_, s)| *s == style) {
                let (from, style) = open.remove(ix);
                styles.push((from, out.len(), style));
                rest = after;
                continue 'next;
            }
            // Opens only when something closes it later and there is text inside.
            if !code && after.find(mark).is_some_and(|n| !after[..n].trim().is_empty()) {
                open.push((out.len(), style));
                rest = after;
                continue 'next;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    styles.sort_by_key(|(a, b, _)| (*a, std::cmp::Reverse(*b)));
    (out, styles)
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

/// Where a piece of the old text is in the edited one. Counts in UTF-16 units.
pub fn moved(old: &str, new: &str, offset: i32, length: i32) -> Option<(i32, i32)> {
    let (old, new): (Vec<u16>, Vec<u16>) = (old.encode_utf16().collect(), new.encode_utf16().collect());
    let most = old.len().min(new.len());
    let head = (0..most).take_while(|i| old[*i] == new[*i]).count();
    let tail = (0..most - head).take_while(|i| old[old.len() - 1 - i] == new[new.len() - 1 - i]).count();
    let (after, shift) = (old.len() - tail, new.len() as i32 - old.len() as i32);
    let place = |at: usize, start: bool| match at {
        at if at < head || (at == head && (!start || head < after)) => at as i32,
        at if at >= after => at as i32 + shift,
        _ if start => after as i32 + shift,
        _ => head as i32,
    };
    let (a, b) = (offset.max(0) as usize, (offset + length).max(0) as usize);
    // A piece that starts inside of the change but goes on after it keeps only its tail.
    let (from, to) = (place(a, true), place(b.min(old.len()), false));
    (to > from).then_some((from, to - from))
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

    #[test]
    fn a_click_moves_my_reaction() {
        let mut r = vec![];
        react(&mut r, Some("👍"));
        r[0].count = 3;
        react(&mut r, Some("🔥"));
        assert_eq!(r.iter().map(|r| (r.emoji.as_str(), r.count, r.mine)).collect::<Vec<_>>(), [("👍", 2, false), ("🔥", 1, true)]);
        react(&mut r, None);
        assert_eq!(r.len(), 1);
        assert_eq!(colored("❤"), "❤\u{fe0f}");
        assert_eq!(colored("👍"), "👍");
    }

    #[test]
    fn formatting_follows_an_edit() {
        // "bold" at 4..8
        let was = "one bold end";
        assert_eq!(moved(was, "one two bold end", 4, 4), Some((8, 4)));
        assert_eq!(moved(was, "one bold end!", 4, 4), Some((4, 4)));
        assert_eq!(moved(was, "one boXld end", 4, 4), Some((4, 5)));
        assert_eq!(moved(was, "new", 4, 4), None);
        assert_eq!(moved(was, was, 4, 4), Some((4, 4)));
        assert_eq!(moved("👋 bold", "👋👋 bold", 3, 4), Some((5, 4)));
    }

    #[test]
    fn folders_choose_chats() {
        let all = crate::demo::chats(0);
        let (person, group) = (all.iter().find(|c| c.kind == Kind::User).unwrap(), all.iter().find(|c| c.kind == Kind::Group).unwrap());
        let mut f = Folder { groups: true, ..Default::default() };
        assert!(f.has(group) && !f.has(person));
        f.include.push(person.id);
        f.exclude.push(group.id);
        assert!(!f.has(group) && f.has(person));
        let me = Chat { me: true, ..person.clone() };
        assert!(Folder { pinned: vec![0], ..Default::default() }.has(&me));
    }

    #[test]
    fn marks_become_styles() {
        let (text, styles) = marks("вот **жирный** и `код **x**` и 2 ** 3");
        assert_eq!(text, "вот жирный и код **x** и 2 ** 3");
        assert_eq!(styles.iter().map(|(a, b, s)| (&text[*a..*b], s.clone())).collect::<Vec<_>>(), [("жирный", Style::Bold), ("код **x**", Style::Code)]);
        assert_eq!(marks("a__b snake_case __init__").0, "a__b snake_case __init__".replace("__b snake_case __", "b snake_case "));
        assert_eq!(marks("****").0, "****");
        assert_eq!(marks("`").0, "`");
    }

    #[test]
    fn votes_are_counted() {
        let answer = |o: u8, votes, mine| Answer { text: "x".into(), option: vec![o], votes, mine, right: false };
        let poll = |answers, total| Poll { id: 1, question: "?".into(), answers, total, closed: false, many: false, quiz: false, public: false };
        let mut p = poll(vec![answer(1, 1, true), answer(2, 0, false)], 1);
        p.count(&poll(vec![answer(2, 4, false), answer(1, 2, false)], 6), true);
        assert_eq!((p.answers[0].votes, p.answers[0].mine, p.answers[1].votes, p.total), (2, true, 4, 6));
    }
}

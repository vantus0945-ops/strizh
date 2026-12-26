//! Invented chats: for pictures, for measuring and for trying the window without an account.

use crate::backend::{Auth, Cmd, Event};
use crate::model::*;
use crate::store::Store;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

const NAMES: &[&str] = &[
    "Лев Орлов", "Мастерская", "Аня Светлова", "Ночной дозор", "Rust по-русски", "Дима", "Походы 2027", "Книжный клуб",
    "Марк", "Город и кофе", "София", "Гитаристы", "Ева", "Котики", "Тимур", "Наука рядом",
];
const PEOPLE: &[&str] = &["Лев Орлов", "Аня Светлова", "Дима", "Марк", "София", "Ева", "Тимур"];
const LINES: &[&str] = &[
    "Привет! Ты где?",
    "Смотри, что получилось 🔥",
    "Собрал новую версию, запускается мгновенно",
    "Давай завтра в шесть, у входа",
    "Ага, договорились 👌",
    "Прочитал статью про Rust. Там объясняют, почему память не нужно освобождать руками и откуда берётся скорость. Советую!",
    "Кто-нибудь брал палатку на троих?",
    "😂😂😂",
    "Скинь ссылку, пожалуйста",
    "Спасибо, выручил",
];

fn is_group(chat: i64) -> bool {
    !PEOPLE.contains(&NAMES[(chat - 1) as usize % NAMES.len()])
}

pub fn message(id: i32, out: bool, text: &str, date: i64) -> Msg {
    Msg {
        id,
        out,
        sender: None,
        sender_id: 0,
        text: text.into(),
        styles: vec![],
        date,
        edited: false,
        service: false,
        media: None,
        photo: None,
        file: None,
        reply_to: None,
        album: None,
        reactions: vec![],
        forwarded: None,
        sending: Sending::No,
    }
}

fn history(chat: i64, before: i32, count: i32, now: i64) -> Vec<Msg> {
    ((before - count).max(1)..before)
        .map(|id| {
            let n = (id as i64 * 7 + chat * 3) as usize;
            let mut m = message(id, n % 3 == 0, LINES[n % LINES.len()], now - (5000 - id as i64) * 340);
            if is_group(chat) && !m.out {
                let who = n % PEOPLE.len();
                m.sender = Some(PEOPLE[who].into());
                m.sender_id = who as i64;
            }
            if n % 11 == 0 {
                m.reply_to = Some(id - 2);
            }
            m
        })
        .collect()
}

fn file(id: i64, kind: FileKind, w: i32, h: i32, secs: f64, name: &str, ext: &str) -> File {
    let wave = if kind == FileKind::Voice { (0..100).map(|i| (16. + 14. * (i as f32 * 0.7).sin() * (i as f32 * 0.13).cos()) as u8).collect() } else { vec![] };
    File { id, kind, w, h, secs, name: name.into(), size: 2_400_000, ext: ext.into(), wave }
}

/// One of everything. The files come from tools/demo_media.sh; without them the chat stays plain.
fn gallery(now: i64) -> Vec<Msg> {
    use FileKind::*;
    let mut all = vec![];
    for (n, (w, h)) in [(800, 600), (600, 800), (700, 700)].into_iter().enumerate() {
        let mut m = message(5001 + n as i32, false, if n == 0 { "Вечер, набережная и небо. Какое фото лучше?" } else { "" }, now - 900);
        (m.album, m.photo) = (Some(1), Some(Photo { id: n as i64 + 1, w, h }));
        all.push(m);
    }
    let files = [
        file(11, Video, 640, 360, 6., "", "mp4"),
        file(14, Voice, 0, 0, 8., "", "ogg"),
        file(13, Gif, 320, 240, 4., "", "mp4"),
        file(16, Other, 0, 0, 0., "Маршрут похода.pdf", "pdf"),
        file(15, Sticker, 256, 256, 0., "", "webp"),
        file(12, Round, 384, 384, 6., "", "mp4"),
    ];
    for (n, f) in files.into_iter().enumerate() {
        let mut m = message(5010 + n as i32, n % 2 == 1, "", now - 800 + n as i64 * 60);
        m.file = Some(f);
        if n % 2 == 0 {
            let r = |emoji: &str, count, mine| Reaction { emoji: emoji.into(), count, mine, custom: None, paid: false };
            m.reactions = vec![r("❤", 2, true), r("🔥", 1, false)];
        }
        all.push(m);
    }
    all
}

pub fn chats(now: i64) -> Vec<Chat> {
    (1..=1000)
        .map(|id| Chat {
            id,
            auth: 0,
            name: match id as usize {
                n if n <= NAMES.len() => NAMES[n - 1].into(),
                n => format!("{} {n}", NAMES[(n - 1) % NAMES.len()]),
            },
            username: None,
            kind: if is_group(id) { Kind::Group } else { Kind::User },
            me: false,
            pinned: id <= 2,
            muted: id % 5 == 0,
            can_write: true,
            unread: if id % 4 == 0 { (id % 30) as i32 } else { 0 },
            read_out: 4990,
            last: history(id, 5000, 1, now - id * 700).pop(),
            avatar: None,
            has_avatar: false,
            contact: id % 2 == 0,
            archived: id % 100 == 9,
        })
        .collect()
}

pub async fn run(store: Store, mut cmds: UnboundedReceiver<Cmd>, events: UnboundedSender<Event>) {
    let now = chrono::Utc::now().timestamp();
    let _ = events.send(Event::Auth(Auth::Ready));
    let folder = |id, name: &str| Folder { id, name: name.into(), ..Default::default() };
    let _ = events.send(Event::Folders(vec![
        Folder { contacts: true, strangers: true, ..folder(2, "Личные") },
        Folder { groups: true, ..folder(3, "Группы") },
        Folder { skip_read: true, skip_muted: true, contacts: true, strangers: true, groups: true, ..folder(4, "Новое") },
    ]));
    let _ = events.send(Event::Chats(chats(now)));
    let later = events.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let message = message(5090, false, "Ты где? Мы уже у входа", chrono::Utc::now().timestamp());
        let _ = later.send(Event::New { chat: 7, message, info: None, silent: true });
    });
    let mut next = 5100;
    while let Some(cmd) = cmds.recv().await {
        let _ = match cmd {
            Cmd::Open(3) if store.photo(1).exists() => {
                let mut messages = history(3, 5000, 20, now);
                messages.extend(gallery(now));
                events.send(Event::History { chat: 3, messages, older: false, end: false })
            }
            Cmd::Stickers => events.send(Event::Stickers(vec![("Недавние".into(), vec![file(15, FileKind::Sticker, 256, 256, 0., "", "webp"); 7])])),
            Cmd::Gifs => events.send(Event::Gifs(vec![file(13, FileKind::Gif, 320, 240, 4., "", "mp4"); 3])),
            Cmd::Open(chat) => events.send(Event::History { chat, messages: history(chat, 5000, 50, now), older: false, end: false }),
            Cmd::Older(chat, before) => {
                let messages = history(chat, before, 50, now);
                let end = messages.len() < 50;
                events.send(Event::History { chat, messages, older: true, end })
            }
            Cmd::Send { chat, temp, text, reply_to } => {
                next += 1;
                let mut m = message(next, true, &text, chrono::Utc::now().timestamp());
                m.reply_to = reply_to;
                events.send(Event::Sent { chat, temp, result: Ok(m) })
            }
            Cmd::Attach { chat, temp, text, .. } => {
                next += 1;
                events.send(Event::Sent { chat, temp, result: Ok(message(next, true, &text, chrono::Utc::now().timestamp())) })
            }
            Cmd::Forward { ids, to, comment, .. } => {
                let date = chrono::Utc::now().timestamp();
                if let Some((temp, text)) = comment {
                    next += 1;
                    let _ = events.send(Event::Sent { chat: to, temp, result: Ok(message(next, true, &text, date)) });
                }
                for _ in ids {
                    next += 1;
                    let mut message = message(next, true, "Маршрут готов, выходим в семь", date);
                    message.forwarded = Some(Origin { id: 3, name: "Аня Светлова".into() });
                    let _ = events.send(Event::New { chat: to, message, info: None, silent: true });
                }
                Ok(())
            }
            Cmd::Delete { ids, .. } => events.send(Event::Deleted { channel: None, ids }),
            Cmd::Tops => events.send(Event::Tops(["👍", "❤", "🔥", "🥰", "👏", "😁", "🤔", "🤯", "😱", "😢", "🎉", "🙏"].map(String::from).to_vec())),
            _ => Ok(()),
        };
    }
}

//! Invented chats: for pictures, for measuring and for trying the window without an account.

use crate::backend::{Auth, Cmd, Event};
use crate::model::*;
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
        reply_to: None,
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
        })
        .collect()
}

pub async fn run(mut cmds: UnboundedReceiver<Cmd>, events: UnboundedSender<Event>) {
    let now = chrono::Utc::now().timestamp();
    let _ = events.send(Event::Auth(Auth::Ready));
    let _ = events.send(Event::Chats(chats(now)));
    let mut next = 5000;
    while let Some(cmd) = cmds.recv().await {
        let _ = match cmd {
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
            _ => Ok(()),
        };
    }
}

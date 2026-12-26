//! Invented chats: for pictures, for measuring and for trying the window without an account.

use crate::backend::{Auth, Change, Cmd, Event};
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
        buttons: vec![],
        keyboard: None,
        poll: None,
        card: None,
        views: None,
        sending: Sending::No,
    }
}

/// Somebody whose chat is not in the list: enough to draw a face.
pub fn nobody(id: i64, name: &str) -> Chat {
    Chat {
        id,
        auth: 0,
        name: name.into(),
        username: None,
        kind: Kind::User,
        me: false,
        pinned: false,
        muted: false,
        can_write: true,
        unread: 0,
        read_out: 0,
        last: None,
        avatar: None,
        has_avatar: false,
        contact: false,
        archived: false,
        seen: Seen::Unknown,
        draft: String::new(),
        marked: false,
        outside: false,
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

/// Polls, buttons, cards and living stickers.
fn extras(store: &Store, now: i64) -> Vec<Msg> {
    let answer = |n: u8, text: &str, votes, mine, right| Answer { text: text.into(), option: vec![n], votes, mine, right };
    let poll = |id, question: &str, answers: Vec<Answer>, quiz, many| {
        let total = answers.iter().map(|a| a.votes).sum();
        Some(Poll { id, question: question.into(), answers, total, closed: false, many, quiz, public: false })
    };
    let card = |site: &str, title: &str, text: &str, open| Some(Card { site: site.into(), title: title.into(), text: text.into(), open });
    let key = |text: &str, press| Button { text: text.into(), press };
    let mut all: Vec<Msg> = vec![];
    let mut add = |out, text: &str| {
        let n = all.len() as i32;
        let mut m = message(5200 + n, out, text, now - 900 + n as i64 * 20);
        if !out {
            (m.sender, m.sender_id) = (Some("Аня Светлова".into()), 3);
        }
        all.push(m);
        n as usize
    };
    let texts = ["Привет! Собираемся на выходных?", "", "", "Вот маршрут https://example.com/route", "Записать вас на поход?", "🔥🎉", "", "", ""];
    let at: Vec<usize> = texts.iter().enumerate().map(|(n, t)| add(n == 5, t)).collect();
    all[at[1]].poll = poll(1, "Куда идём?", vec![answer(1, "К озеру", 3, false, false), answer(2, "В горы", 5, false, false), answer(3, "Остаёмся дома", 0, false, false)], false, false);
    all[at[2]].poll = poll(2, "Сколько километров в морской миле?", vec![answer(1, "1,609", 4, true, false), answer(2, "1,852", 9, false, true)], true, false);
    let url = "https://example.com/route";
    all[at[3]].styles = vec![(22, 47, Style::Link(url.into()))];
    all[at[3]].card = card("example.com", "Маршрут на два дня", "Озеро, перевал и ночёвка у костра. 24 километра, дорога простая.", Press::Url(url.into()));
    all[at[4]].buttons = vec![
        vec![key("Да", Press::Data(vec![1])), key("Нет", Press::Data(vec![2]))],
        vec![key("Открыть сайт", Press::Url(url.into()))],
        vec![key("Скопировать код", Press::Copy("STRIZH".into()))],
    ];
    all[at[4]].views = Some(1520);
    all[at[6]].card = card("Контакт", "Марк Лесной", "+000 00 000 00 00", Press::Copy("+00000000000".into()));
    all[at[7]].card = card("Место", "Кофейня у парка", "Садовая, 12", Press::Url("https://maps.apple.com/?ll=39.65,66.95".into()));
    all[at[8]].keyboard = Some(vec![vec!["Расписание".into(), "Помощь".into()]]);
    all[at[8]].text = "Выбери кнопку внизу".into();
    // Your own stickers can be put here: 17.tgs and 18.webm in the folder of the demo.
    for (id, ext) in [(17, "tgs"), (18, "webm")] {
        let f = file(id, FileKind::Sticker, 512, 512, 0., "", ext);
        if store.file(&f).exists() {
            let mut m = message(5220 + id as i32, false, "", now - 500);
            (m.sender, m.sender_id, m.file) = (Some("Аня Светлова".into()), 3, Some(f));
            all.push(m);
        }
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
            seen: match id % 4 {
                _ if is_group(id) => Seen::Unknown,
                1 => Seen::Online(now + 300),
                2 => Seen::Recently,
                _ => Seen::At(now - 3000),
            },
            draft: if id == 5 { "Скину вечером".into() } else { String::new() },
            marked: id == 6,
            outside: false,
        })
        .collect()
}

pub async fn run(store: Store, mut cmds: UnboundedReceiver<Cmd>, events: UnboundedSender<Event>) {
    let now = chrono::Utc::now().timestamp();
    let _ = events.send(Event::Auth(Auth::Ready));
    let folder = |id, name: &str| Folder { id, name: name.into(), ..Default::default() };
    let _ = events.send(Event::Chats(chats(now)));
    let later = events.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let message = message(5090, false, "Ты где? Мы уже у входа", chrono::Utc::now().timestamp());
        let _ = later.send(Event::New { chat: 7, message, info: None, silent: true });
    });
    let mut folders = vec![
        Folder { contacts: true, strangers: true, ..folder(2, "Личные") },
        Folder { groups: true, ..folder(3, "Группы") },
        Folder { skip_read: true, skip_muted: true, contacts: true, strangers: true, groups: true, ..folder(4, "Новое") },
    ];
    let _ = events.send(Event::Folders(folders.clone()));
    let _ = events.send(Event::Typing { chat: 3, who: "Аня".into(), what: "печатает" });
    let mut next = 5400;
    while let Some(cmd) = cmds.recv().await {
        let _ = match cmd {
            Cmd::Open(3) if store.photo(1).exists() => {
                let mut messages = history(3, 5000, 20, now);
                messages.extend(gallery(now));
                events.send(Event::History { chat: 3, messages, older: false, end: false })
            }
            Cmd::Stickers => events.send(Event::Stickers(vec![("Недавние".into(), vec![file(15, FileKind::Sticker, 256, 256, 0., "", "webp"); 7])])),
            Cmd::Gifs => events.send(Event::Gifs(vec![file(13, FileKind::Gif, 320, 240, 4., "", "mp4"); 3])),
            Cmd::Open(4) => {
                let mut messages = history(4, 5000, 20, now);
                messages.extend(extras(&store, now));
                events.send(Event::History { chat: 4, messages, older: false, end: false })
            }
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
            Cmd::Around(chat, id) => {
                let messages = history(chat, id + 25, 50, now);
                let (start, end) = (id < 25, id > 4970);
                events.send(Event::Around { chat, id, messages, start, end })
            }
            Cmd::Newer(chat, after) => events.send(Event::Newer { chat, messages: history(chat, (after + 51).min(5000), 50.min(4999 - after), now), end: after >= 4949 }),
            Cmd::Find { chat, text } => {
                let mut messages = history(chat, 5000, 300, now);
                messages.retain(|m| m.text.contains(&text));
                messages.reverse();
                events.send(Event::Hits { chat, text, messages })
            }
            Cmd::Search(query) => {
                let hit = |c: i64| history(c, 5000, 50, now).into_iter().rev().find(|m| m.text.contains(&query)).map(|m| (c, m));
                events.send(Event::Found { messages: (1..=12).filter_map(hit).collect(), query, chats: vec![] })
            }
            Cmd::Pins(chat) => events.send(Event::Pins { chat, messages: if is_group(chat) { history(chat, 4980, 2, now) } else { vec![] } }),
            Cmd::Profile(chat, all) => {
                let mut p = Profile { chat, about: "Люблю горы, кофе и долгие дороги".into(), ..Default::default() };
                if is_group(chat) {
                    (p.count, p.online) = (Some(PEOPLE.len() as i32), Some(3));
                    if all {
                        let role = |n| ["владелец", "админ", ""][usize::min(n, 2)].to_string();
                        let seen = |n| if n < 3 { Seen::Online(now + 300) } else { Seen::At(now - 4000 * n as i64) };
                        p.people = PEOPLE.iter().enumerate().map(|(n, name)| Person { id: 5000 + n as i64, name: (*name).into(), role: role(n), seen: seen(n) }).collect();
                    }
                } else {
                    (p.username, p.phone, p.birthday) = ("strizh_demo".into(), "+000 00 000 00 00".into(), "12.04".into());
                }
                events.send(Event::Profile(p))
            }
            Cmd::Shared { chat, kind, .. } => {
                let mut messages = gallery(now);
                messages.retain(|m| match (kind, &m.photo, &m.file) {
                    (Shared::Media, Some(_), _) => true,
                    (Shared::Media, _, Some(f)) => f.kind == FileKind::Video,
                    (Shared::Files, _, Some(f)) => f.kind == FileKind::Other,
                    (Shared::Voices, _, Some(f)) => f.kind == FileKind::Voice,
                    _ => false,
                });
                events.send(Event::Shared { chat, kind, messages, more: false, end: true })
            }
            Cmd::Vote { chat, id, options } => {
                let poll = extras(&store, now).into_iter().find(|m| m.id == id && chat == 4).and_then(|m| m.poll);
                poll.map_or(Ok(()), |mut poll| {
                    for a in poll.answers.iter_mut().filter(|a| options.contains(&a.option)) {
                        (a.votes, a.mine) = (a.votes + 1, true);
                    }
                    poll.total += 1;
                    events.send(Event::Poll { poll, min: false })
                })
            }
            Cmd::Press { .. } => events.send(Event::Answer { text: "Готово, вы записаны".into(), url: None }),
            Cmd::Change(chat, what) => events.send(match what {
                Change::Pin(on) => Event::Pinned { chat, on },
                Change::Mute(muted) => Event::Muted { chat, muted },
                Change::Archive(archived) => Event::Archived { chat, archived },
                Change::Unread(on) => Event::Marked { chat, on },
                Change::Block(blocked) => Event::Profile(Profile { chat, blocked, ..Default::default() }),
                Change::Leave => Event::Left(chat),
            }),
            Cmd::Folder(mut f) => {
                match folders.iter().position(|x| x.id == f.id) {
                    Some(ix) => folders[ix] = f,
                    None => {
                        f.id = folders.iter().map(|x| x.id).max().unwrap_or(1) + 1;
                        folders.push(f);
                    }
                }
                events.send(Event::Folders(folders.clone()))
            }
            Cmd::DropFolder(id) => {
                folders.retain(|f| f.id != id);
                events.send(Event::Folders(folders.clone()))
            }
            Cmd::Stories if store.photo(1).exists() => {
                let mut items = gallery(now);
                items.retain(|m| m.photo.is_some() || m.file.as_ref().is_some_and(|f| f.kind == FileKind::Video));
                let video = items.pop().into_iter().collect();
                events.send(Event::Stories(vec![
                    Stories { chat: 1, name: "Лев".into(), items, read: 0 },
                    Stories { chat: 3, name: "Аня".into(), items: video, read: 0 },
                ]))
            }
            _ => Ok(()),
        };
    }
}

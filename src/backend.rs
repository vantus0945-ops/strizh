//! Everything that talks to Telegram. Runs on its own threads, so the window never waits for the network.

use crate::model::*;
use crate::store::{Keys, Store};
use grammers_client::media::{ChatPhoto, Downloadable, Media, PhotoSize};
use grammers_client::message::{InputMessage, Message};
use grammers_client::peer::Peer;
use grammers_client::update::Update;
use grammers_client::{Client, SignInError, tl};
use grammers_mtsender::{SenderPool, UpdatesConfiguration};
use grammers_session::storages::SqliteSession;
use grammers_session::types::{ChannelKind, PeerAuth, PeerId, PeerRef};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

const PAGE: usize = 50;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Auth {
    Connecting,
    NoKeys,
    Phone,
    Code,
    Password(Option<String>),
    Ready,
}

pub enum Cmd {
    Phone(String),
    Code(String),
    Password(String),
    Open(i64),
    Older(i64, i32),
    Send { chat: i64, temp: i32, text: String, reply_to: Option<i32> },
    Read(i64),
    Search(String),
    Avatar(i64),
    Photo(i64),
}

pub enum Event {
    Auth(Auth),
    Chats(Vec<Chat>),
    History { chat: i64, messages: Vec<Msg>, older: bool, end: bool },
    HistoryFailed(i64),
    New { chat: i64, message: Msg, info: Option<Chat> },
    Edited { chat: i64, message: Msg },
    /// Outside channels Telegram names only the messages, not the chat.
    Deleted { channel: Option<i64>, ids: Vec<i32> },
    ReadOut { chat: i64, max: i32 },
    ReadIn { chat: i64, unread: i32 },
    Sent { chat: i64, temp: i32, result: Result<Msg, String> },
    Avatar { chat: i64, path: PathBuf },
    PhotoReady,
    Found { query: String, chats: Vec<Chat> },
    Error(String),
}

#[derive(Default)]
struct Known {
    refs: HashMap<i64, PeerRef>,
    avatars: HashMap<i64, ChatPhoto>,
    photos: HashMap<i64, PhotoSize>,
}

#[derive(Clone)]
struct Net {
    client: Client,
    events: UnboundedSender<Event>,
    known: Arc<Mutex<Known>>,
    store: Store,
    downloads: Arc<Semaphore>,
}

pub async fn run(store: Store, cached: Vec<(i64, i64)>, cmds: UnboundedReceiver<Cmd>, events: UnboundedSender<Event>) {
    let Some(keys) = store.keys() else {
        let _ = events.send(Event::Auth(Auth::NoKeys));
        return;
    };
    // A panic inside the library must become a message in the window, not a silent stop.
    let job = tokio::spawn(work(store, keys, cached, cmds, events.clone()));
    let text = match job.await {
        Ok(Ok(())) => return,
        Ok(Err(e)) => explain(&e.to_string()),
        Err(_) => "Связь с Telegram оборвалась из-за ошибки. Перезапусти приложение".into(),
    };
    let _ = events.send(Event::Error(text));
}

async fn work(
    store: Store,
    keys: Keys,
    cached: Vec<(i64, i64)>,
    mut cmds: UnboundedReceiver<Cmd>,
    events: UnboundedSender<Event>,
) -> Res<()> {
    let session = Arc::new(SqliteSession::open(store.session()).await?);
    private(&store.session());
    let SenderPool { runner, updates, handle } = SenderPool::new(Arc::clone(&session), keys.api_id);
    let client = Client::new(handle);
    tokio::spawn(runner.run());

    let mut known = Known::default();
    for (id, auth) in cached {
        if let Some(peer) = PeerId::from_bot_api_dialog_id(id) {
            known.refs.insert(id, PeerRef { id: peer, auth: PeerAuth::from_hash(auth) });
        }
    }
    let net = Net { client, events, known: Arc::new(Mutex::new(known)), store, downloads: Arc::new(Semaphore::new(4)) };

    let mut wait = 1;
    let authorized = loop {
        match net.client.is_authorized().await {
            Ok(yes) => break yes,
            Err(e) => {
                net.send(Event::Error(explain(&e.to_string())));
                tokio::time::sleep(Duration::from_secs(wait)).await;
                wait = (wait * 2).min(30);
            }
        }
    };
    if !authorized {
        net.login(&keys, &mut cmds).await?;
    }
    net.send(Event::Auth(Auth::Ready));

    let n = net.clone();
    tokio::spawn(async move {
        // The session has to meet the chats before it can follow their updates.
        if let Err(e) = n.dialogs().await {
            n.send(Event::Error(explain(&e.to_string())));
        }
        let mut stream = match n.client.stream_updates(updates, UpdatesConfiguration { catch_up: false }).await {
            Ok(s) => s,
            Err(e) => return n.send(Event::Error(explain(&e.to_string()))),
        };
        loop {
            match stream.next().await {
                Ok(update) => n.update(update).await,
                Err(e) => {
                    eprintln!("updates: {e}");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    });

    while let Some(cmd) = cmds.recv().await {
        let n = net.clone();
        tokio::spawn(async move { n.handle(cmd).await });
    }
    Ok(())
}

impl Net {
    fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn peer(&self, chat: i64) -> Option<PeerRef> {
        self.known.lock().unwrap().refs.get(&chat).copied()
    }

    async fn login(&self, keys: &Keys, cmds: &mut UnboundedReceiver<Cmd>) -> Res<()> {
        self.send(Event::Auth(Auth::Phone));
        let mut code_token = None;
        let mut password_token = None;
        while let Some(cmd) = cmds.recv().await {
            let checking_password = matches!(cmd, Cmd::Password(_));
            let result = match cmd {
                Cmd::Phone(phone) => {
                    let (client, hash) = (self.client.clone(), keys.api_hash.clone());
                    match tokio::spawn(async move { client.request_login_code(&phone, &hash).await }).await {
                        Ok(Ok(token)) => {
                            code_token = Some(token);
                            self.send(Event::Auth(Auth::Code));
                        }
                        Ok(Err(e)) => self.send(Event::Error(explain(&e.to_string()))),
                        Err(_) => self.send(Event::Error("Telegram ответил непонятно. Попробуй позже".into())),
                    }
                    continue;
                }
                Cmd::Code(code) => match &code_token {
                    Some(token) => self.client.sign_in(token, &code).await,
                    None => continue,
                },
                Cmd::Password(password) => match password_token.take() {
                    Some(token) => self.client.check_password(token, password).await,
                    None => continue,
                },
                _ => continue,
            };
            match result {
                Ok(_) => {
                    private(&self.store.session());
                    return Ok(());
                }
                Err(SignInError::PasswordRequired(token)) => {
                    self.send(Event::Auth(Auth::Password(token.hint().map(Into::into))));
                    password_token = Some(token);
                }
                Err(SignInError::InvalidPassword(token)) => {
                    password_token = Some(token);
                    self.send(Event::Error("Пароль не подошёл".into()));
                }
                Err(SignInError::InvalidCode) => self.send(Event::Error("Код не подошёл".into())),
                Err(SignInError::SignUpRequired) => {
                    self.send(Event::Error("На этом номере нет аккаунта Telegram".into()));
                    self.send(Event::Auth(Auth::Phone));
                }
                Err(SignInError::Other(e)) => {
                    let text = e.to_string();
                    // The password step is used up and an old code is useless: both start over.
                    if checking_password || text.contains("PHONE_CODE_EXPIRED") {
                        self.send(Event::Auth(Auth::Phone));
                    }
                    self.send(Event::Error(explain(&text)));
                }
            }
        }
        Err("окно закрыто".into())
    }

    async fn dialogs(&self) -> Res<()> {
        let mut chats = Vec::new();
        let mut iter = self.client.iter_dialogs();
        while let Some(dialog) = iter.next().await? {
            let tl::enums::Dialog::Dialog(raw) = &dialog.raw else { continue };
            if raw.folder_id == Some(1) {
                continue; // archive
            }
            let mut chat = self.chat(&dialog.peer, dialog.peer_ref()).await;
            chat.pinned = raw.pinned;
            chat.unread = raw.unread_count;
            chat.read_out = raw.read_outbox_max_id;
            let tl::enums::PeerNotifySettings::Settings(notify) = &raw.notify_settings;
            chat.muted = notify.mute_until.is_some_and(|t| t as i64 > chrono::Utc::now().timestamp());
            chat.last = dialog.last_message.as_ref().map(|m| self.message(m));
            chats.push(chat);
            if chats.len() == 100 {
                self.send(Event::Chats(chats.clone())); // the first screen does not wait for the rest
            }
            if chats.len() >= 400 {
                break;
            }
        }
        self.send(Event::Chats(chats));
        Ok(())
    }

    async fn chat(&self, peer: &Peer, reference: PeerRef) -> Chat {
        let id = reference.id.bot_api_dialog_id_unchecked();
        let photo = peer.photo(false).await.ok().flatten();
        let path = photo.as_ref().and_then(|p| self.avatar_path(p));
        let (kind, me, can_write) = match peer {
            Peer::User(u) => (if u.is_bot() { Kind::Bot } else { Kind::User }, u.is_self(), !u.deleted()),
            Peer::Channel(c) if c.kind() == Some(ChannelKind::Broadcast) => {
                (Kind::Channel, false, c.raw.creator || c.admin_rights().is_some_and(|r| r.post_messages))
            }
            _ => (Kind::Group, false, true),
        };
        let chat = Chat {
            id,
            auth: reference.auth.hash(),
            name: match peer {
                _ if me => "Избранное".into(),
                Peer::User(u) if u.deleted() => "Удалённый аккаунт".into(),
                Peer::User(u) => u.full_name(),
                p => p.name().unwrap_or("Без названия").into(),
            },
            username: peer.username().map(Into::into),
            kind,
            me,
            pinned: false,
            muted: false,
            can_write,
            unread: 0,
            read_out: 0,
            last: None,
            avatar: path.filter(|p| p.exists()),
            has_avatar: photo.is_some(),
        };
        let mut known = self.known.lock().unwrap();
        known.refs.insert(id, reference);
        if let Some(photo) = photo {
            known.avatars.insert(id, photo);
        }
        chat
    }

    fn avatar_path(&self, photo: &ChatPhoto) -> Option<PathBuf> {
        match photo.to_raw_input_location()? {
            tl::enums::InputFileLocation::InputPeerPhotoFileLocation(l) => Some(self.store.media(&format!("a{}.jpg", l.photo_id))),
            _ => None,
        }
    }

    fn message(&self, m: &Message) -> Msg {
        let text = m.text().to_string();
        let mut photo = None;
        let media = match m.media() {
            Some(Media::Photo(p)) => {
                if let Some((size, w, h)) = best_size(&p.thumbs()) {
                    self.known.lock().unwrap().photos.insert(p.id(), size);
                    photo = Some(Photo { id: p.id(), w, h });
                }
                Some("Фото".into())
            }
            Some(Media::Sticker(s)) => Some(format!("{} Стикер", s.emoji()).trim().to_string()),
            Some(Media::Document(d)) => {
                let mime = d.mime_type().unwrap_or_default();
                let time = d.duration().map(|t| format!(" {}:{:02}", t as i64 / 60, t as i64 % 60)).unwrap_or_default();
                Some(if d.is_animated() {
                    "GIF".into()
                } else if mime.starts_with("video/") {
                    format!("Видео{time}")
                } else if mime == "audio/ogg" {
                    format!("Голосовое{time}")
                } else if mime.starts_with("audio/") {
                    format!("Музыка: {}", d.audio_title().or(d.name()).unwrap_or("без названия"))
                } else {
                    format!("Файл: {}", d.name().unwrap_or("без названия"))
                })
            }
            Some(Media::Poll(_)) => Some("Опрос".into()),
            Some(Media::Contact(_)) => Some("Контакт".into()),
            Some(Media::Geo(_) | Media::GeoLive(_) | Media::Venue(_)) => Some("Место на карте".into()),
            Some(Media::Dice(d)) => Some(format!("{} {}", d.emoji(), d.value())),
            Some(Media::WebPage(_)) | None => None,
            Some(_) => Some("Вложение".into()),
        };
        let service = m.action().is_some();
        let unknown = !service && text.is_empty() && media.is_none();
        Msg {
            id: m.id(),
            out: m.outgoing(),
            sender: m.sender().map(|p| match p {
                Peer::User(u) => u.full_name(),
                p => p.name().unwrap_or_default().to_string(),
            }),
            sender_id: m.sender_id().map_or(0, |p| p.bot_api_dialog_id_unchecked()),
            styles: m.fmt_entities().map(|e| styles(&text, e)).unwrap_or_default(),
            text: match m.action() {
                Some(a) => action(a).into(),
                None if unknown => "Это сообщение Strizh пока не умеет показывать".into(),
                None => text,
            },
            date: m.date().as_second(),
            edited: m.edit_date().is_some() && !m.edit_hide(),
            service,
            media,
            photo,
            reply_to: m.reply_to_message_id(),
            sending: Sending::No,
        }
    }

    async fn update(&self, update: Update) {
        match update {
            Update::NewMessage(m) => {
                let chat = m.peer_id().bot_api_dialog_id_unchecked();
                let info = match (m.peer(), m.peer_ref().await.ok().flatten()) {
                    (Some(peer), Some(reference)) => Some(self.chat(peer, reference).await),
                    _ => None,
                };
                self.send(Event::New { chat, message: self.message(&m), info });
            }
            Update::MessageEdited(m) => {
                self.send(Event::Edited { chat: m.peer_id().bot_api_dialog_id_unchecked(), message: self.message(&m) });
            }
            Update::MessageDeleted(d) => self.send(Event::Deleted {
                channel: d.channel_id().map(|c| PeerId::channel_unchecked(c).bot_api_dialog_id_unchecked()),
                ids: d.messages().to_vec(),
            }),
            Update::Raw(raw) => match raw.raw {
                tl::enums::Update::ReadHistoryOutbox(u) => self.send(Event::ReadOut { chat: dialog_id(u.peer), max: u.max_id }),
                tl::enums::Update::ReadChannelOutbox(u) => self.send(Event::ReadOut { chat: channel_id(u.channel_id), max: u.max_id }),
                tl::enums::Update::ReadHistoryInbox(u) => {
                    self.send(Event::ReadIn { chat: dialog_id(u.peer), unread: u.still_unread_count })
                }
                tl::enums::Update::ReadChannelInbox(u) => {
                    self.send(Event::ReadIn { chat: channel_id(u.channel_id), unread: u.still_unread_count })
                }
                _ => {}
            },
            _ => {}
        }
    }

    async fn history(&self, chat: i64, before: i32) -> Res<(Vec<Msg>, bool)> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        let mut iter = self.client.iter_messages(peer).limit(PAGE).offset_id(before);
        let mut messages = Vec::with_capacity(PAGE);
        while let Some(m) = iter.next().await? {
            messages.push(self.message(&m));
        }
        messages.reverse();
        let end = messages.len() < PAGE;
        Ok((messages, end))
    }

    async fn handle(&self, cmd: Cmd) {
        match cmd {
            Cmd::Phone(_) | Cmd::Code(_) | Cmd::Password(_) => {}
            Cmd::Open(chat) => self.load(chat, 0).await,
            Cmd::Older(chat, before) => self.load(chat, before).await,
            Cmd::Send { chat, temp, text, reply_to } => {
                let result = match self.peer(chat) {
                    Some(peer) => self
                        .client
                        .send_message(peer, InputMessage::new().text(text).reply_to(reply_to))
                        .await
                        .map(|m| self.message(&m))
                        .map_err(|e| explain(&e.to_string())),
                    None => Err("Чат не найден".into()),
                };
                self.send(Event::Sent { chat, temp, result });
            }
            Cmd::Read(chat) => {
                if let Some(peer) = self.peer(chat)
                    && let Err(e) = self.client.mark_as_read(peer).await
                {
                    eprintln!("read: {e}");
                }
            }
            Cmd::Search(query) => {
                let request = tl::functions::contacts::Search { broadcasts: false, bots: false, q: query.clone(), limit: 20 };
                let mut chats = Vec::new();
                if let Ok(tl::enums::contacts::Found::Found(f)) = self.client.invoke(&request).await {
                    let users = f.users.into_iter().map(|u| {
                        Peer::User(grammers_client::peer::User::from_raw(&self.client, u))
                    });
                    let peers: Vec<_> = users.chain(f.chats.into_iter().map(|c| Peer::from_raw(&self.client, c))).collect();
                    for peer in &peers {
                        if let Ok(Some(reference)) = peer.to_ref().await {
                            chats.push(self.chat(peer, reference).await);
                        }
                    }
                }
                self.send(Event::Found { query, chats });
            }
            Cmd::Avatar(chat) => {
                let photo = self.known.lock().unwrap().avatars.get(&chat).cloned();
                if let Some(photo) = photo
                    && let Some(path) = self.avatar_path(&photo)
                    && self.download(&photo, &path).await
                {
                    self.send(Event::Avatar { chat, path });
                }
            }
            Cmd::Photo(id) => {
                let size = self.known.lock().unwrap().photos.get(&id).cloned();
                if let Some(size) = size
                    && self.download(&size, &self.store.photo(id)).await
                {
                    self.send(Event::PhotoReady);
                }
            }
        }
    }

    async fn load(&self, chat: i64, before: i32) {
        match self.history(chat, before).await {
            Ok((messages, end)) => self.send(Event::History { chat, messages, older: before != 0, end }),
            Err(e) => {
                self.send(Event::HistoryFailed(chat));
                self.send(Event::Error(explain(&e.to_string())));
            }
        }
    }

    async fn download<D: Downloadable>(&self, what: &D, path: &PathBuf) -> bool {
        if path.exists() {
            return true;
        }
        let _slot = self.downloads.acquire().await;
        let part = path.with_extension("part");
        if let Err(e) = self.client.download_media(what, &part).await {
            eprintln!("download: {e}");
            return false;
        }
        tokio::fs::rename(&part, path).await.is_ok()
    }
}

fn private(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

fn dialog_id(peer: tl::enums::Peer) -> i64 {
    PeerId::from(peer).bot_api_dialog_id_unchecked()
}

fn channel_id(id: i64) -> i64 {
    PeerId::channel_unchecked(id).bot_api_dialog_id_unchecked()
}

/// The largest picture that is still not bigger than the bubble needs on a retina screen.
fn best_size(sizes: &[PhotoSize]) -> Option<(PhotoSize, i32, i32)> {
    let mut all: Vec<_> = sizes
        .iter()
        .filter_map(|s| match s {
            PhotoSize::Size(x) => Some((s.clone(), x.width, x.height)),
            PhotoSize::Progressive(x) => Some((s.clone(), x.width, x.height)),
            _ => None,
        })
        .collect();
    all.sort_by_key(|(_, w, h)| w.max(h).to_owned());
    let fit = all.iter().rposition(|(_, w, h)| *w.max(h) <= 800).unwrap_or(0);
    (!all.is_empty()).then(|| all.swap_remove(fit))
}

fn styles(text: &str, entities: &[tl::enums::MessageEntity]) -> Vec<(usize, usize, Style)> {
    use tl::enums::MessageEntity as E;
    entities
        .iter()
        .filter_map(|e| {
            let (offset, length) = (e.offset(), e.length());
            let (a, b) = utf16_to_bytes(text, offset, length)?;
            let style = match e {
                E::Bold(_) => Style::Bold,
                E::Italic(_) => Style::Italic,
                E::Code(_) | E::Pre(_) => Style::Code,
                E::Strike(_) => Style::Strike,
                E::Underline(_) => Style::Underline,
                E::TextUrl(u) => Style::Link(u.url.clone()),
                E::Url(_) => Style::Link(text[a..b].into()),
                E::Mention(_) => Style::Link(format!("https://t.me/{}", text[a..b].trim_start_matches('@'))),
                _ => return None,
            };
            Some((a, b, style))
        })
        .collect()
}

fn action(a: &tl::enums::MessageAction) -> &'static str {
    use tl::enums::MessageAction as A;
    match a {
        A::ChatAddUser(_) | A::ChatJoinedByLink(_) | A::ChatJoinedByRequest => "Новый участник",
        A::ChatDeleteUser(_) => "Участник вышел",
        A::ChatCreate(_) | A::ChannelCreate(_) => "Чат создан",
        A::ChatEditTitle(_) => "Название изменено",
        A::ChatEditPhoto(_) => "Фото чата изменено",
        A::PinMessage => "Сообщение закреплено",
        A::PhoneCall(_) => "Звонок",
        A::StarGift(_) | A::StarGiftUnique(_) => "Подарок",
        A::ContactSignUp => "Теперь в Telegram",
        _ => "Служебное сообщение",
    }
}

/// Telegram answers with codes. People need words.
fn explain(error: &str) -> String {
    let known = [
        ("PHONE_NUMBER_INVALID", "Номер не подошёл. Нужен полный, с кодом страны"),
        ("PHONE_CODE_EXPIRED", "Код устарел. Запроси новый"),
        ("PHONE_NUMBER_BANNED", "Этот номер заблокирован в Telegram"),
        ("PHONE_NUMBER_FLOOD", "Слишком много попыток входа. Попробуй завтра"),
        ("API_ID_INVALID", "Ключи приложения не подошли. Проверь keys.json"),
        ("FLOOD_WAIT", "Telegram просит подождать. Попробуй позже"),
        ("CHAT_WRITE_FORBIDDEN", "Сюда нельзя писать"),
        ("USER_BANNED_IN_CHANNEL", "Telegram ограничил тебе отправку сообщений"),
        ("PEER_FLOOD", "Telegram ограничил тебе отправку сообщений"),
        ("AUTH_KEY_UNREGISTERED", "Сеанс завершён. Войди заново"),
    ];
    if let Some((_, text)) = known.iter().find(|(code, _)| error.contains(code)) {
        return (*text).into();
    }
    let low = error.to_lowercase();
    if ["io error", "connect", "network", "dropped", "timed out", "transport"].iter().any(|s| low.contains(s)) {
        return "Нет связи с Telegram. Пробую снова".into();
    }
    format!("Ошибка Telegram: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_errors() {
        assert_eq!(explain("rpc error 420: FLOOD_WAIT caused by x (value: 30)"), "Telegram просит подождать. Попробуй позже");
        assert_eq!(explain("IO error: refused"), "Нет связи с Telegram. Пробую снова");
        assert!(explain("rpc error 400: SOMETHING").contains("SOMETHING"));
    }

    #[test]
    fn styles_use_byte_ranges() {
        let text = "👋 привет @strizh";
        let e = vec![
            tl::types::MessageEntityBold { offset: 3, length: 6 }.into(),
            tl::types::MessageEntityMention { offset: 10, length: 7 }.into(),
        ];
        let s = styles(text, &e);
        assert_eq!(&text[s[0].0..s[0].1], "привет");
        assert_eq!(s[1].2, Style::Link("https://t.me/strizh".into()));
    }
}

//! Everything that talks to Telegram. Runs on its own threads, so the window never waits for the network.

mod dialogs;

use crate::model::*;
use crate::store::{Keys, Store};
use grammers_client::media::{Attribute, ChatPhoto, Document, Downloadable, InputMedia, Media, PhotoSize};
use grammers_client::message::{InputMessage, Message};
use grammers_client::peer::Peer;
use grammers_client::update::Update;
use grammers_client::{Client, SignInError, tl};
use grammers_mtsender::{SenderPool, UpdatesConfiguration};
use grammers_session::Session;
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
    Thumb(i64),
    File(i64),
    Attach { chat: i64, temp: i32, paths: Vec<PathBuf>, text: String, reply_to: Option<i32> },
    Voice { chat: i64, temp: i32, path: PathBuf, secs: usize, wave: Vec<u8>, reply_to: Option<i32> },
    /// A sticker or a GIF that Telegram already has.
    Known { chat: i64, temp: i32, id: i64, reply_to: Option<i32> },
    Round { chat: i64, temp: i32, path: PathBuf, reply_to: Option<i32> },
    Stickers,
    Gifs,
    /// The comment, if any, goes first.
    Forward { from: i64, ids: Vec<i32>, to: i64, comment: Option<(i32, String)> },
    Edit { chat: i64, id: i32, text: String },
    /// `all` also deletes for the other side.
    Delete { chat: i64, ids: Vec<i32>, all: bool },
    /// `None` takes the reaction back.
    React { chat: i64, id: i32, emoji: Option<String> },
    /// The reactions this person uses most.
    Tops,
    /// Messages after this one, when the end of the chat is not loaded.
    Newer(i64, i32),
    /// Messages on both sides of this one.
    Around(i64, i32),
    /// With the list of members or without it.
    Profile(i64, bool),
    Shared { chat: i64, kind: Shared, before: i32 },
    Find { chat: i64, text: String },
    Pins(i64),
    Pin { chat: i64, id: i32, on: bool },
    Typing(i64),
    /// Whether the window is in front.
    Here(bool),
    Change(i64, Change),
    Draft { chat: i64, text: String },
    Folder(Folder),
    DropFolder(i32),
    Press { chat: i64, id: i32, data: Vec<u8> },
    Vote { chat: i64, id: i32, options: Vec<Vec<u8>> },
    /// Opens a chat by its public name, maybe at a message.
    Go(String, Option<i32>),
    Join(i64),
    Group { title: String, people: Vec<i64> },
    Stories,
    StorySeen { chat: i64, id: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Pin(bool),
    Mute(bool),
    Archive(bool),
    Unread(bool),
    Block(bool),
    Leave,
}

pub enum Event {
    Auth(Auth),
    Chats(Vec<Chat>),
    History { chat: i64, messages: Vec<Msg>, older: bool, end: bool },
    HistoryFailed(i64),
    New { chat: i64, message: Msg, info: Option<Chat>, silent: bool },
    /// With `min` Telegram does not say which reactions are mine.
    Reactions { chat: i64, id: i32, reactions: Vec<Reaction>, min: bool },
    Tops(Vec<String>),
    Folders(Vec<Folder>),
    Archived { chat: i64, archived: bool },
    Muted { chat: i64, muted: bool },
    Edited { chat: i64, message: Msg },
    /// Outside channels Telegram names only the messages, not the chat.
    Deleted { channel: Option<i64>, ids: Vec<i32> },
    ReadOut { chat: i64, max: i32 },
    ReadIn { chat: i64, unread: i32 },
    Sent { chat: i64, temp: i32, result: Result<Msg, String> },
    Avatar { chat: i64, path: PathBuf },
    PhotoReady,
    File { id: i64, ok: bool },
    Stickers(Vec<(String, Vec<File>)>),
    Gifs(Vec<File>),
    Found { query: String, chats: Vec<Chat>, messages: Vec<(i64, Msg)> },
    Newer { chat: i64, messages: Vec<Msg>, end: bool },
    Around { chat: i64, id: i32, messages: Vec<Msg>, start: bool, end: bool },
    Profile(Profile),
    Shared { chat: i64, kind: Shared, messages: Vec<Msg>, more: bool, end: bool },
    Hits { chat: i64, text: String, messages: Vec<Msg> },
    Pins { chat: i64, messages: Vec<Msg> },
    /// The list of pinned messages is out of date.
    Repinned(i64),
    Typing { chat: i64, who: String, what: &'static str },
    Seen { user: i64, seen: Seen },
    Pinned { chat: i64, on: bool },
    Marked { chat: i64, on: bool },
    Draft { chat: i64, text: String },
    Left(i64),
    Answer { text: String, url: Option<String> },
    Poll { poll: Poll, min: bool },
    Go(Chat, Option<i32>),
    Stories(Vec<Stories>),
    Error(String),
}

#[derive(Default)]
struct Known {
    refs: HashMap<i64, PeerRef>,
    avatars: HashMap<i64, ChatPhoto>,
    /// People with a picture whose chats are not in the list.
    faces: HashMap<i64, Peer>,
    photos: HashMap<i64, PhotoSize>,
    docs: HashMap<i64, Document>,
    thumbs: HashMap<i64, PhotoSize>,
    /// Authors of forwarded messages.
    names: HashMap<i64, String>,
    /// First names, for "is typing".
    firsts: HashMap<i64, String>,
    /// Plain emoji that stand for the custom ones.
    customs: HashMap<i64, String>,
    /// Whether people, groups and channels without their own settings are silent.
    quiet: [bool; 3],
}

#[derive(Clone)]
struct Net {
    client: Client,
    session: Arc<SqliteSession>,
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
    let net = Net { client, session, events, known: Arc::new(Mutex::new(known)), store, downloads: Arc::new(Semaphore::new(4)) };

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
        use tl::enums::InputNotifyPeer as P;
        for (n, peer) in [P::InputNotifyUsers, P::InputNotifyChats, P::InputNotifyBroadcasts].into_iter().enumerate() {
            if let Ok(s) = self.client.invoke(&tl::functions::account::GetNotifySettings { peer }).await {
                self.known.lock().unwrap().quiet[n] = muted(&s).unwrap_or(false);
            }
        }
        self.folders().await;
        let mut chats = Vec::new();
        let mut iter = self.client.iter_dialogs();
        while let Some(dialog) = iter.next().await? {
            let tl::enums::Dialog::Dialog(raw) = &dialog.raw else { continue };
            let mut chat = self.chat(&dialog.peer, dialog.peer_ref()).await;
            chat.archived = raw.folder_id == Some(1);
            chat.pinned = raw.pinned && !chat.archived;
            chat.unread = raw.unread_count;
            chat.read_out = raw.read_outbox_max_id;
            chat.muted = muted(&raw.notify_settings).unwrap_or(chat.muted);
            chat.marked = raw.unread_mark;
            chat.draft = raw.draft.as_ref().map(dialogs::draft).unwrap_or_default();
            chat.last = dialog.last_message.as_ref().map(|m| self.message(m));
            chats.push(chat);
            if chats.len() == 100 {
                self.send(Event::Chats(chats.clone())); // the first screen does not wait for the rest
            }
            if chats.len() >= 500 {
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
            muted: self.known.lock().unwrap().quiet[quiet_ix(kind)],
            can_write,
            unread: 0,
            read_out: 0,
            last: None,
            avatar: path.filter(|p| p.exists()),
            has_avatar: photo.is_some(),
            contact: matches!(peer, Peer::User(u) if u.contact()),
            archived: false,
            seen: match peer {
                Peer::User(u) if !u.is_bot() && !u.is_self() => dialogs::seen(u.status()),
                _ => Seen::Unknown,
            },
            draft: String::new(),
            marked: false,
            outside: match peer {
                Peer::Channel(c) => c.raw.left,
                _ => false,
            },
        };
        let mut known = self.known.lock().unwrap();
        if !me {
            known.names.insert(id, chat.name.clone());
        }
        known.refs.insert(id, reference);
        if let Some(photo) = photo {
            known.avatars.insert(id, photo);
        }
        chat
    }

    fn face(&self, id: i64, peer: &Peer) {
        let pictured = match peer {
            Peer::User(u) => u.photo().is_some(),
            Peer::Group(g) => g.photo().is_some(),
            Peer::Channel(c) => c.photo().is_some(),
            _ => false,
        };
        if pictured {
            self.known.lock().unwrap().faces.entry(id).or_insert_with(|| peer.clone());
        }
    }

    fn avatar_path(&self, photo: &ChatPhoto) -> Option<PathBuf> {
        match photo.to_raw_input_location()? {
            tl::enums::InputFileLocation::InputPeerPhotoFileLocation(l) => Some(self.store.media(&format!("a{}.jpg", l.photo_id))),
            _ => None,
        }
    }

    fn message(&self, m: &Message) -> Msg {
        let text = m.text().to_string();
        let (mut photo, mut file) = (None, None);
        let media = match m.media() {
            Some(Media::Photo(p)) => {
                if let Some((size, w, h)) = best_size(&p.thumbs()) {
                    self.known.lock().unwrap().photos.insert(p.id(), size);
                    photo = Some(Photo { id: p.id(), w, h });
                }
                Some("Фото".into())
            }
            Some(Media::Sticker(s)) => {
                file = self.file(&s.document);
                Some(format!("{} Стикер", s.emoji()).trim().to_string())
            }
            Some(Media::Document(d)) => {
                file = self.file(&d);
                file.as_ref().map(label)
            }
            Some(Media::Poll(_)) => Some("Опрос".into()),
            Some(Media::Contact(_)) => Some("Контакт".into()),
            Some(Media::Geo(_) | Media::GeoLive(_) | Media::Venue(_)) => Some("Место на карте".into()),
            Some(Media::Dice(d)) => Some(format!("{} {}", d.emoji(), d.value())),
            Some(Media::WebPage(_)) | None => None,
            Some(_) => Some("Вложение".into()),
        };
        let raw = match &m.raw {
            tl::enums::Message::Message(raw) => Some(raw),
            _ => None,
        };
        let (poll, card, preview) = raw.and_then(|r| r.media.as_ref()).map(dialogs::extras).unwrap_or_default();
        if let Some(p) = preview.map(grammers_client::media::Photo::from_raw)
            && let Some((size, w, h)) = best_size(&p.thumbs())
        {
            self.known.lock().unwrap().photos.insert(p.id(), size);
            photo = Some(Photo { id: p.id(), w, h });
        }
        if let (Some(id), Some(p)) = (m.sender_id(), m.sender()) {
            let name = match p {
                Peer::User(u) => u.first_name().unwrap_or_default().to_string(),
                p => p.name().unwrap_or_default().to_string(),
            };
            let id = id.bot_api_dialog_id_unchecked();
            self.known.lock().unwrap().firsts.insert(id, name);
            self.face(id, p);
        }
        let (buttons, keyboard) = raw.and_then(|r| r.reply_markup.as_ref()).map(dialogs::keys).unwrap_or_default();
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
            file,
            reply_to: m.reply_to_message_id(),
            album: m.grouped_id(),
            reactions: match &m.raw {
                tl::enums::Message::Message(tl::types::Message { reactions: Some(r), .. }) => self.reactions(r).0,
                _ => vec![],
            },
            forwarded: m.forward_header().map(|h| {
                let tl::enums::MessageFwdHeader::Header(h) = h;
                let id = h.from_id.map_or(0, dialog_id);
                let name = h.from_name.or_else(|| self.known.lock().unwrap().names.get(&id).cloned());
                Origin { id, name: name.unwrap_or_default() }
            }),
            buttons,
            keyboard,
            poll,
            card,
            views: raw.and_then(|r| r.views),
            sending: Sending::No,
        }
    }

    /// Finds out who wrote forwarded messages. They are already on the screen and get their names later.
    async fn authors(&self, chat: i64, messages: Vec<Msg>) {
        for mut m in messages {
            let Some(origin) = m.forwarded.as_mut().filter(|o| o.name.is_empty() && o.id != 0) else { continue };
            let known = self.known.lock().unwrap().names.get(&origin.id).cloned();
            origin.name = match known {
                Some(name) => name,
                None => {
                    let Some(id) = PeerId::from_bot_api_dialog_id(origin.id) else { continue };
                    let Ok(Some(reference)) = self.session.peer_ref(id).await else { continue };
                    let Ok(peer) = self.client.resolve_peer(reference).await else { continue };
                    let name = match &peer {
                        Peer::User(u) => u.full_name(),
                        p => p.name().unwrap_or_default().to_string(),
                    };
                    self.known.lock().unwrap().names.insert(origin.id, name.clone());
                    name
                }
            };
            self.send(Event::Edited { chat, message: m });
        }
    }

    async fn folders(&self) {
        let Ok(tl::enums::messages::DialogFilters::Filters(all)) =
            self.client.invoke(&tl::functions::messages::GetDialogFilters {}).await
        else {
            return;
        };
        let ids = |peers: &[tl::enums::InputPeer]| -> Vec<i64> {
            use tl::enums::InputPeer as P;
            let id = |p: &P| match p {
                P::PeerSelf => Some(0),
                P::User(u) => Some(u.user_id),
                P::Chat(c) => Some(-c.chat_id),
                P::Channel(c) => Some(channel_id(c.channel_id)),
                _ => None,
            };
            peers.iter().filter_map(id).collect()
        };
        let name = |t: &tl::enums::TextWithEntities| {
            let tl::enums::TextWithEntities::Entities(t) = t;
            t.text.clone()
        };
        let folders = all.filters.iter().filter_map(|f| match f {
            tl::enums::DialogFilter::Filter(f) => Some(Folder {
                id: f.id,
                name: name(&f.title),
                contacts: f.contacts,
                strangers: f.non_contacts,
                groups: f.groups,
                channels: f.broadcasts,
                bots: f.bots,
                skip_muted: f.exclude_muted,
                skip_read: f.exclude_read,
                skip_archived: f.exclude_archived,
                pinned: ids(&f.pinned_peers),
                include: ids(&f.include_peers),
                exclude: ids(&f.exclude_peers),
            }),
            tl::enums::DialogFilter::Chatlist(f) => Some(Folder {
                id: f.id,
                name: name(&f.title),
                pinned: ids(&f.pinned_peers),
                include: ids(&f.include_peers),
                ..Default::default()
            }),
            tl::enums::DialogFilter::Default => None,
        });
        self.send(Event::Folders(folders.collect()));
    }

    async fn say(&self, chat: i64, temp: i32, text: String, reply_to: Option<i32>) -> bool {
        let (text, styles) = marks(&text);
        let message = InputMessage::new().fmt_entities(dialogs::entities(&text, &styles)).text(text).reply_to(reply_to).link_preview(true);
        let result = self.post(chat, message.clear_draft(true)).await;
        let ok = result.is_ok();
        self.sent(chat, temp, result);
        ok
    }

    async fn forward(&self, from: i64, ids: &[i32], to: i64) -> Res<()> {
        let (source, target) = (self.peer(from).ok_or("чат не найден")?, self.peer(to).ok_or("чат не найден")?);
        let done = self.client.forward_messages(target, ids, source).await?;
        let messages: Vec<_> = done.iter().flatten().map(|m| self.message(m)).collect();
        if messages.len() < ids.len() {
            self.send(Event::Error("Часть сообщений не переслалась".into()));
        }
        for message in messages.clone() {
            self.send(Event::New { chat: to, message, info: None, silent: true });
        }
        self.authors(to, messages).await;
        Ok(())
    }

    /// The window already shows the new text. Whatever happens, it then gets what Telegram has.
    async fn edit(&self, chat: i64, id: i32, text: String) -> Res<()> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        let old = self.client.get_messages_by_id(peer, &[id]).await?.into_iter().flatten().next().ok_or("сообщение не найдено")?;
        let entities: Vec<_> = old.fmt_entities().into_iter().flatten().filter_map(|e| shifted(e, old.text(), &text)).collect();
        let result = self.client.edit_message(peer, id, InputMessage::new().text(text).fmt_entities(entities).link_preview(true)).await;
        let now = self.client.get_messages_by_id(peer, &[id]).await.ok().and_then(|m| m.into_iter().flatten().next()).unwrap_or(old);
        let mut message = self.message(&now);
        self.customs(std::iter::once(&mut message.reactions)).await;
        self.send(Event::Edited { chat, message });
        match result {
            Err(e) if !e.to_string().contains("MESSAGE_NOT_MODIFIED") => Err(e.into()),
            _ => Ok(()),
        }
    }

    async fn delete(&self, chat: i64, ids: Vec<i32>, all: bool) -> Res<()> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        if all || own_numbers(chat) {
            self.client.delete_messages(peer, &ids).await?;
        } else {
            self.client.invoke(&tl::functions::messages::DeleteMessages { revoke: false, id: ids.clone() }).await?;
        }
        self.send(Event::Deleted { channel: own_numbers(chat).then_some(chat), ids });
        Ok(())
    }

    fn reactions(&self, all: &tl::enums::MessageReactions) -> (Vec<Reaction>, bool) {
        let tl::enums::MessageReactions::Reactions(all) = all;
        let known = self.known.lock().unwrap();
        let list = all.results.iter().filter_map(|r| {
            let tl::enums::ReactionCount::Count(r) = r;
            let mut one = Reaction { emoji: String::new(), count: r.count, mine: r.chosen_order.is_some(), custom: None, paid: false };
            match &r.reaction {
                tl::enums::Reaction::Emoji(e) => one.emoji = e.emoticon.clone(),
                tl::enums::Reaction::CustomEmoji(c) => {
                    one.custom = Some(c.document_id);
                    one.emoji = known.customs.get(&c.document_id).cloned().unwrap_or_default();
                }
                tl::enums::Reaction::Paid => (one.emoji, one.paid) = ("⭐".into(), true),
                tl::enums::Reaction::Empty => return None,
            }
            Some(one)
        });
        (list.collect(), all.min)
    }

    /// Custom emoji are pictures; the plain emoji behind each one is enough for a reaction.
    async fn customs<'a>(&self, lists: impl Iterator<Item = &'a mut Vec<Reaction>>) {
        let mut empty: Vec<_> = lists.flatten().filter(|r| r.custom.is_some() && r.emoji.is_empty()).collect();
        let mut ids: Vec<i64> = empty.iter().filter_map(|r| r.custom).collect();
        ids.sort_unstable();
        ids.dedup();
        for part in ids.chunks(100) {
            let request = tl::functions::messages::GetCustomEmojiDocuments { document_id: part.to_vec() };
            for doc in self.client.invoke(&request).await.unwrap_or_default() {
                let tl::enums::Document::Document(doc) = doc else { continue };
                let alt = doc.attributes.iter().find_map(|a| match a {
                    tl::enums::DocumentAttribute::CustomEmoji(c) => Some(c.alt.clone()),
                    _ => None,
                });
                self.known.lock().unwrap().customs.insert(doc.id, alt.unwrap_or_default());
            }
        }
        let known = self.known.lock().unwrap();
        for r in &mut empty {
            r.emoji = r.custom.and_then(|id| known.customs.get(&id)).filter(|e| !e.is_empty()).cloned().unwrap_or("✨".into());
        }
    }

    /// Reactions come as updates, both by themselves and as the answer to a request.
    async fn reacted(&self, update: &tl::enums::Update) {
        if let tl::enums::Update::MessageReactions(u) = update {
            let (mut reactions, min) = self.reactions(&u.reactions);
            self.customs(std::iter::once(&mut reactions)).await;
            self.send(Event::Reactions { chat: dialog_id(u.peer.clone()), id: u.msg_id, reactions, min });
        }
    }

    async fn react(&self, chat: i64, id: i32, emoji: Option<String>) -> Res<()> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        let reaction = emoji.map(|emoticon| tl::types::ReactionEmoji { emoticon }.into()).into_iter().collect();
        let request =
            tl::functions::messages::SendReaction { big: false, add_to_recent: true, peer: peer.into(), msg_id: id, reaction: Some(reaction) };
        let result = self.client.invoke(&request).await;
        let answer = match &result {
            Ok(_) => None,
            // The window has already shown the click, so it needs the truth.
            Err(_) => self.client.invoke(&tl::functions::messages::GetMessagesReactions { peer: peer.into(), id: vec![id] }).await.ok(),
        };
        let updates = match answer.as_ref().or(result.as_ref().ok()) {
            Some(tl::enums::Updates::Updates(u)) => u.updates.as_slice(),
            Some(tl::enums::Updates::Combined(u)) => u.updates.as_slice(),
            _ => &[],
        };
        for u in updates {
            self.reacted(u).await;
        }
        result?;
        Ok(())
    }

    fn file(&self, d: &Document) -> Option<File> {
        use tl::enums::DocumentAttribute as A;
        let Some(tl::enums::Document::Document(raw)) = &d.raw.document else { return None };
        let mime = raw.mime_type.as_str();
        let mut f = File {
            id: raw.id,
            kind: if mime.starts_with("video/") {
                FileKind::Video
            } else if mime.starts_with("audio/") {
                FileKind::Music
            } else {
                FileKind::Other
            },
            w: 0,
            h: 0,
            secs: 0.,
            name: String::new(),
            size: raw.size.max(0) as u64,
            ext: String::new(),
            wave: vec![],
        };
        let (mut title, mut animated, mut sticker) = (None, false, false);
        for a in &raw.attributes {
            match a {
                A::Video(v) => {
                    (f.w, f.h, f.secs) = (v.w, v.h, v.duration);
                    if v.round_message {
                        f.kind = FileKind::Round;
                    }
                }
                A::ImageSize(s) => (f.w, f.h) = (s.w, s.h),
                A::Audio(v) => {
                    f.secs = v.duration as f64;
                    if v.voice {
                        f.kind = FileKind::Voice;
                        f.wave = v.waveform.as_deref().map(crate::media::unpack_wave).unwrap_or_default();
                    }
                    title = match (&v.performer, &v.title) {
                        (Some(p), Some(t)) => Some(format!("{p} — {t}")),
                        (None, Some(t)) => Some(t.clone()),
                        _ => None,
                    };
                }
                A::Animated => animated = true,
                A::Sticker(_) => sticker = true,
                A::Filename(n) => f.name = n.file_name.clone(),
                _ => {}
            }
        }
        // The kind of name a stranger gave must not decide where the file lands.
        let own: String = f.name.rsplit_once('.').map(|(_, e)| e).unwrap_or("").chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        f.ext = match mime {
            "video/mp4" => "mp4".into(),
            "video/webm" => "webm".into(),
            "video/quicktime" => "mov".into(),
            "audio/ogg" => "ogg".into(),
            "audio/mpeg" => "mp3".into(),
            "audio/mp4" | "audio/x-m4a" => "m4a".into(),
            "image/webp" => "webp".into(),
            "application/x-tgsticker" => "tgs".into(),
            _ if !own.is_empty() => own,
            _ => "bin".into(),
        };
        if sticker {
            f.kind = FileKind::Sticker;
        } else if animated && f.ext == "mp4" {
            f.kind = FileKind::Gif;
        } else if f.kind == FileKind::Video && f.ext == "webm" {
            f.kind = FileKind::Other; // macOS cannot play it
        }
        if let Some(title) = title {
            f.name = title;
        }
        let mut known = self.known.lock().unwrap();
        if let Some((size, w, h)) = best_size(&d.thumbs()) {
            known.thumbs.insert(f.id, size);
            if f.w == 0 {
                (f.w, f.h) = (w, h);
            }
        }
        known.docs.insert(f.id, d.clone());
        Some(f)
    }

    fn files(&self, docs: Vec<tl::enums::Document>) -> Vec<File> {
        docs.into_iter()
            .filter_map(|d| {
                let raw = tl::types::MessageMediaDocument {
                    nopremium: false,
                    spoiler: false,
                    video: false,
                    round: false,
                    voice: false,
                    document: Some(d),
                    alt_documents: None,
                    video_cover: None,
                    video_timestamp: None,
                    ttl_seconds: None,
                };
                self.file(&Document::from_raw_media(raw))
            })
            .collect()
    }

    async fn stickers(&self) -> Res<()> {
        use tl::enums::messages as M;
        let mut sets = Vec::new();
        if let M::FavedStickers::Stickers(s) = self.client.invoke(&tl::functions::messages::GetFavedStickers { hash: 0 }).await? {
            sets.push(("Избранные".to_string(), self.files(s.stickers)));
        }
        let recent = tl::functions::messages::GetRecentStickers { attached: false, hash: 0 };
        if let M::RecentStickers::Stickers(s) = self.client.invoke(&recent).await? {
            sets.push(("Недавние".to_string(), self.files(s.stickers)));
        }
        sets.retain(|(_, files)| !files.is_empty());
        self.send(Event::Stickers(sets.clone()));
        if let M::AllStickers::Stickers(all) = self.client.invoke(&tl::functions::messages::GetAllStickers { hash: 0 }).await? {
            for set in all.sets.into_iter().take(20) {
                let tl::enums::StickerSet::Set(set) = set;
                let request = tl::functions::messages::GetStickerSet {
                    stickerset: tl::types::InputStickerSetId { id: set.id, access_hash: set.access_hash }.into(),
                    hash: 0,
                };
                if let Ok(M::StickerSet::Set(full)) = self.client.invoke(&request).await {
                    sets.push((set.title, self.files(full.documents)));
                    self.send(Event::Stickers(sets.clone()));
                }
                tokio::time::sleep(Duration::from_millis(150)).await; // Telegram dislikes bursts
            }
        }
        Ok(())
    }

    async fn attach(&self, chat: i64, paths: Vec<PathBuf>, text: String, reply_to: Option<i32>) -> Res<Vec<Msg>> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        let (visual, other): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| is_photo(p) || is_video(p));
        let mut sent = Vec::new();
        let mut text = Some(text);
        for group in visual.chunks(10) {
            let mut album = Vec::new();
            for (n, path) in group.iter().enumerate() {
                let up = self.client.upload_file(path).await?;
                let media = InputMedia::new().reply_to(if n == 0 { reply_to } else { None }).caption(text.take().unwrap_or_default());
                album.push(if is_photo(path) {
                    media.photo(up)
                } else {
                    let (w, h, secs) = crate::media::probe(path).unwrap_or((0, 0, 0.));
                    media.document(up).attribute(Attribute::Video {
                        round_message: false,
                        supports_streaming: true,
                        duration: Duration::from_secs_f64(secs.max(0.)),
                        w,
                        h,
                    })
                });
            }
            let done = self.client.send_album(peer, album).await?;
            sent.extend(done.iter().flatten().map(|m| self.message(m)));
        }
        for path in other {
            let up = self.client.upload_file(&path).await?;
            let message = InputMessage::new().text(text.take().unwrap_or_default()).reply_to(reply_to).file(up);
            sent.push(self.message(&self.client.send_message(peer, message).await?));
        }
        Ok(sent)
    }

    async fn post(&self, chat: i64, message: InputMessage) -> Res<Vec<Msg>> {
        let peer = self.peer(chat).ok_or("чат не найден")?;
        Ok(vec![self.message(&self.client.send_message(peer, message).await?)])
    }

    fn sent(&self, chat: i64, temp: i32, result: Res<Vec<Msg>>) {
        let mut messages = match result {
            Ok(m) => m.into_iter(),
            Err(e) => return self.send(Event::Sent { chat, temp, result: Err(explain(&e.to_string())) }),
        };
        match messages.next() {
            Some(first) => self.send(Event::Sent { chat, temp, result: Ok(first) }),
            None => self.send(Event::Sent { chat, temp, result: Err("Telegram не подтвердил отправку. Проверь чат".into()) }),
        }
        for message in messages {
            self.send(Event::New { chat, message, info: None, silent: true });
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
                let mut message = self.message(&m);
                self.customs(std::iter::once(&mut message.reactions)).await;
                self.send(Event::New { chat, message, info, silent: m.silent() });
            }
            Update::MessageEdited(m) => {
                let mut message = self.message(&m);
                self.customs(std::iter::once(&mut message.reactions)).await;
                self.send(Event::Edited { chat: m.peer_id().bot_api_dialog_id_unchecked(), message });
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
                tl::enums::Update::DialogFilter(_) | tl::enums::Update::DialogFilters | tl::enums::Update::DialogFilterOrder(_) => {
                    self.folders().await
                }
                tl::enums::Update::FolderPeers(u) => {
                    for tl::enums::FolderPeer::Peer(p) in u.folder_peers {
                        self.send(Event::Archived { chat: dialog_id(p.peer), archived: p.folder_id == 1 });
                    }
                }
                tl::enums::Update::NotifySettings(u) => match u.peer {
                    tl::enums::NotifyPeer::Peer(p) => {
                        let chat = dialog_id(p.peer);
                        // Going back to the common setting is rare; until a restart it counts as sound on.
                        self.send(Event::Muted { chat, muted: muted(&u.notify_settings).unwrap_or(false) });
                    }
                    _ => {}
                },
                other => self.noticed(other).await,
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
        self.customs(messages.iter_mut().map(|m| &mut m.reactions)).await;
        messages.reverse();
        let end = messages.len() < PAGE;
        Ok((messages, end))
    }

    async fn handle(&self, cmd: Cmd) {
        match cmd {
            Cmd::Phone(_) | Cmd::Code(_) | Cmd::Password(_) => {}
            cmd @ (Cmd::Newer(..) | Cmd::Around(..) | Cmd::Profile(..) | Cmd::Shared { .. } | Cmd::Find { .. } | Cmd::Pins(_) | Cmd::Pin { .. }
            | Cmd::Typing(_) | Cmd::Here(_) | Cmd::Change(..) | Cmd::Draft { .. } | Cmd::Folder(_) | Cmd::DropFolder(_) | Cmd::Press { .. }
            | Cmd::Vote { .. } | Cmd::Go(..) | Cmd::Join(_) | Cmd::Group { .. } | Cmd::Stories | Cmd::StorySeen { .. }) => {
                self.failed(self.more(cmd).await)
            }
            Cmd::Open(chat) => self.load(chat, 0).await,
            Cmd::Older(chat, before) => self.load(chat, before).await,
            Cmd::Send { chat, temp, text, reply_to } => {
                self.say(chat, temp, text, reply_to).await;
            }
            Cmd::Forward { from, ids, to, comment } => {
                if let Some((temp, text)) = comment
                    && !self.say(to, temp, text, None).await
                {
                    return;
                }
                self.failed(self.forward(from, &ids, to).await);
            }
            Cmd::Edit { chat, id, text } => self.failed(self.edit(chat, id, text).await),
            Cmd::Delete { chat, ids, all } => self.failed(self.delete(chat, ids, all).await),
            Cmd::Attach { chat, temp, paths, text, reply_to } => {
                self.sent(chat, temp, self.attach(chat, paths, text, reply_to).await);
            }
            Cmd::Voice { chat, temp, path, secs, wave, reply_to } => {
                let result = match self.client.upload_file(&path).await {
                    Ok(up) => {
                        let voice = Attribute::Voice { duration: Duration::from_secs(secs.max(1) as u64), waveform: Some(wave) };
                        let message = InputMessage::new().reply_to(reply_to).mime_type("audio/ogg").document(up).attribute(voice);
                        self.post(chat, message).await
                    }
                    Err(e) => Err(e.into()),
                };
                let _ = tokio::fs::remove_file(path).await;
                self.sent(chat, temp, result);
            }
            Cmd::Round { chat, temp, path, reply_to } => {
                let (w, h, secs) = crate::media::probe(&path).unwrap_or((0, 0, 0.));
                let result = match self.client.upload_file(&path).await {
                    Ok(up) => {
                        let duration = Duration::from_secs_f64(secs.max(0.));
                        let round = Attribute::Video { round_message: true, supports_streaming: true, duration, w, h };
                        self.post(chat, InputMessage::new().reply_to(reply_to).mime_type("video/mp4").document(up).attribute(round)).await
                    }
                    Err(e) => Err(e.into()),
                };
                let _ = tokio::fs::remove_file(path).await;
                self.sent(chat, temp, result);
            }
            Cmd::React { chat, id, emoji } => {
                self.failed(self.react(chat, id, emoji).await);
            }
            Cmd::Tops => {
                let request = tl::functions::messages::GetTopReactions { limit: 40, hash: 0 };
                if let Ok(tl::enums::messages::Reactions::Reactions(r)) = self.client.invoke(&request).await {
                    let plain = r.reactions.into_iter().filter_map(|r| match r {
                        tl::enums::Reaction::Emoji(e) => Some(e.emoticon),
                        _ => None,
                    });
                    self.send(Event::Tops(plain.collect()));
                }
            }
            Cmd::Known { chat, temp, id, reply_to } => {
                let doc = self.known.lock().unwrap().docs.get(&id).cloned();
                let result = match doc {
                    Some(d) => self.post(chat, InputMessage::new().reply_to(reply_to).media(d.to_raw_input_media())).await,
                    None => Err("файл не найден".into()),
                };
                self.sent(chat, temp, result);
            }
            Cmd::Stickers => {
                if let Err(e) = self.stickers().await {
                    self.send(Event::Error(explain(&e.to_string())));
                }
            }
            Cmd::Gifs => match self.client.invoke(&tl::functions::messages::GetSavedGifs { hash: 0 }).await {
                Ok(tl::enums::messages::SavedGifs::Gifs(g)) => self.send(Event::Gifs(self.files(g.gifs))),
                Ok(_) => {}
                Err(e) => self.send(Event::Error(explain(&e.to_string()))),
            },
            Cmd::Thumb(id) => {
                let size = self.known.lock().unwrap().thumbs.get(&id).cloned();
                if let Some(size) = size
                    && self.download(&size, &self.store.thumb(id)).await
                {
                    self.send(Event::PhotoReady);
                }
            }
            Cmd::File(id) => {
                let doc = self.known.lock().unwrap().docs.get(&id).cloned();
                let ok = match doc.as_ref().and_then(|d| Some((d, self.file(d)?))) {
                    Some((d, f)) => self.download(d, &self.store.file(&f)).await,
                    None => false,
                };
                self.send(Event::File { id, ok });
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
                let messages = self.everywhere(&query).await;
                self.send(Event::Found { query, chats, messages });
            }
            Cmd::Avatar(chat) => {
                let (mut photo, face) = {
                    let known = self.known.lock().unwrap();
                    (known.avatars.get(&chat).cloned(), known.faces.get(&chat).cloned())
                };
                if photo.is_none()
                    && let Some(peer) = face
                {
                    photo = peer.photo(false).await.ok().flatten();
                }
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

    fn failed(&self, result: Res<()>) {
        if let Err(e) = result {
            self.send(Event::Error(explain(&e.to_string())));
        }
    }

    async fn load(&self, chat: i64, before: i32) {
        match self.history(chat, before).await {
            Ok((messages, end)) => {
                self.send(Event::History { chat, messages: messages.clone(), older: before != 0, end });
                self.authors(chat, messages).await;
            }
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

/// `None` means that the common setting for this kind of chats decides.
fn muted(s: &tl::enums::PeerNotifySettings) -> Option<bool> {
    let tl::enums::PeerNotifySettings::Settings(s) = s;
    s.mute_until.map(|t| t as i64 > chrono::Utc::now().timestamp())
}

fn quiet_ix(kind: Kind) -> usize {
    match kind {
        Kind::User | Kind::Bot => 0,
        Kind::Group => 1,
        Kind::Channel => 2,
    }
}

/// Moves formatting to its place in the edited text.
fn shifted(e: &tl::enums::MessageEntity, old: &str, new: &str) -> Option<tl::enums::MessageEntity> {
    use tl::enums::MessageEntity as E;
    let (offset, length) = moved(old, new, e.offset(), e.length())?;
    let mut e = e.clone();
    macro_rules! place {
        ($($kind:ident)*) => {
            match &mut e {
                $(E::$kind(x) => (x.offset, x.length) = (offset, length),)*
                _ => return None, // links, mentions and the like are found by the server itself
            }
        };
    }
    place!(Bold Italic Code Pre TextUrl MentionName Underline Strike Spoiler CustomEmoji Blockquote);
    Some(e)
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

fn has_ext(path: &std::path::Path, list: &[&str]) -> bool {
    path.extension().is_some_and(|e| list.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

pub fn is_photo(path: &std::path::Path) -> bool {
    has_ext(path, &["jpg", "jpeg", "png", "webp"]) && std::fs::metadata(path).is_ok_and(|m| m.len() < 10 << 20)
}

fn is_video(path: &std::path::Path) -> bool {
    has_ext(path, &["mp4", "mov", "m4v"])
}

fn label(f: &File) -> String {
    let time = format!("{}:{:02}", f.secs as i64 / 60, f.secs as i64 % 60);
    match f.kind {
        FileKind::Gif => "GIF".into(),
        FileKind::Video => format!("Видео {time}"),
        FileKind::Round => format!("Кружок {time}"),
        FileKind::Voice => format!("Голосовое {time}"),
        FileKind::Music => format!("Музыка: {}", f.name),
        FileKind::Sticker => "Стикер".into(),
        FileKind::Other => format!("Файл: {}", f.name),
    }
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
        ("MEDIA_CAPTION_TOO_LONG", "Подпись к файлу слишком длинная"),
        ("CHAT_SEND_", "В этом чате такое отправлять нельзя"),
        ("VOICE_MESSAGES_FORBIDDEN", "Этому человеку нельзя отправлять голосовые"),
        ("REACTION_INVALID", "В этом чате такая реакция не разрешена"),
        ("REACTIONS_TOO_MANY", "На этом сообщении уже слишком много разных реакций"),
        ("PREMIUM_ACCOUNT_REQUIRED", "Для этого нужен Telegram Premium"),
        ("CHAT_FORWARDS_RESTRICTED", "В этом чате запрещено пересылать сообщения"),
        ("MESSAGE_EDIT_TIME_EXPIRED", "Это сообщение уже поздно менять"),
        ("MESSAGE_AUTHOR_REQUIRED", "Менять можно только свои сообщения"),
        ("MESSAGE_DELETE_FORBIDDEN", "Это сообщение нельзя удалить"),
        ("CHAT_ADMIN_REQUIRED", "Для этого нужны права администратора"),
        ("PINNED_DIALOGS_TOO_MUCH", "Закреплено уже слишком много чатов"),
        ("USERNAME_NOT_OCCUPIED", "Такого имени в Telegram нет"),
        ("USERNAME_INVALID", "Такого имени в Telegram нет"),
        ("BOT_RESPONSE_TIMEOUT", "Бот не ответил"),
        ("INVITE_REQUEST_SENT", "Заявка отправлена. Ждём, когда её примут"),
        ("CHANNELS_TOO_MUCH", "Ты уже в слишком многих группах и каналах"),
        ("USERS_TOO_FEW", "Этих людей нельзя добавить в группу"),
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

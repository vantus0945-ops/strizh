//! The window: chats on the left, one conversation on the right.

use crate::backend::{Auth, Change, Cmd, Event};
use crate::extras::{Extras, fit, icon, round_button};
use crate::model::{Style, *};
use crate::notify::Notifier;
use crate::pages::{Pages, now, online, only_emoji, short_count, with_menu};
use crate::store::Store;
use chrono::{Datelike, Local, TimeZone};
use gpui_kit::component::{Disableable, Theme};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub const BG: u32 = 0x161c26;
pub const SIDE: u32 = 0x1b2330;
pub const LINE: u32 = 0x263142;
pub const HOVER: u32 = 0x222c3b;
const ACTIVE: u32 = 0x2d4a73;
pub const BUBBLE: u32 = 0x232e3e;
const MINE: u32 = 0x2f4d78;
pub const TEXT: u32 = 0xe6ebf2;
pub const DIM: u32 = 0x8b98aa;
pub const BLUE: u32 = 0x8fb8ff;
pub const RED: u32 = 0xf08a8a;
const PEOPLE: [u32; 7] = [0xe08a7a, 0xd9a35f, 0x8fbf7a, 0x6fbfb4, 0x7fb0ea, 0xb09ae6, 0xdd8fb8];

const ROW: f32 = 64.;
pub const PHOTO: f32 = 320.;
pub const ROUND: f32 = 240.;
const ALBUM: f32 = 400.;
const GAP: f32 = 4.;

actions!(strizh, [Quit, Find, Dismiss]);

pub fn bind(cx: &mut App) {
    let theme = Theme::global_mut(cx);
    let (rest, over): (Hsla, Hsla) = (rgb(MINE).into(), rgb(ACTIVE).into());
    theme.tokens.button_primary = rest.into();
    theme.tokens.button_primary_hover = over.into();
    theme.tokens.button_primary_active = over.into();
    theme.button_primary_foreground = rgb(TEXT).into();
    theme.ring = over;
    theme.popover = rgb(SIDE).into();
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-f", Find, None),
        KeyBinding::new("escape", Dismiss, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}

pub struct Conv {
    pub messages: Vec<Msg>,
    /// The first message of the chat is loaded.
    end: bool,
    /// The last one is loaded. Not so after a jump into the past.
    pub tail: bool,
    pub loading: bool,
    /// Telegram has answered, it is not only the copy from the disk.
    pub fresh: bool,
}

pub struct Strizh {
    pub cmds: UnboundedSender<Cmd>,
    pub store: Store,
    auth: Auth,
    pub chats: Vec<Chat>,
    found: Vec<Chat>,
    pub convs: HashMap<i64, Conv>,
    pub open: Option<i64>,
    pub list: ListState,
    search: Entity<InputState>,
    pub compose: Entity<TextareaState>,
    login: Entity<InputState>,
    busy: bool,
    pub reply: Option<i32>,
    error: Option<String>,
    error_ix: usize,
    asked: HashSet<i64>,
    pub temp: i32,
    pub active: bool,
    demo: bool,
    pub dirty: bool,
    pub x: Extras,
    pub p: Pages,
    /// The chat whose profile is open on the right.
    pub side: Option<i64>,
    /// Search inside of the chat.
    pub look: Entity<InputState>,
    /// The name of a folder or a group.
    pub name: Entity<InputState>,
    /// The text a moment ago: a draft is saved when the typing stops.
    rest: String,
    here: Instant,
    /// Search in the list for forwarding.
    pub pick: Entity<InputState>,
    pub chat_scroll: UniformListScrollHandle,
    notifier: Notifier,
    badge: i32,
    _subs: Vec<Subscription>,
}

impl Strizh {
    pub fn new(
        store: Store,
        chats: Vec<Chat>,
        cmds: UnboundedSender<Cmd>,
        mut events: UnboundedReceiver<Event>,
        demo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Поиск"));
        let compose = cx.new(|cx| TextareaState::new(window, cx).placeholder("Сообщение").auto_grow(1, 8).submit_on_enter(true));
        let login = cx.new(|cx| InputState::new(window, cx));
        let pick = cx.new(|cx| InputState::new(window, cx).placeholder("Поиск"));
        let look = cx.new(|cx| InputState::new(window, cx).placeholder("Поиск в этом чате"));
        let name = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![
            cx.subscribe_in(&look, window, |this, _, e: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { shift, .. } = e {
                    this.search_step(*shift, cx);
                }
            }),
            cx.subscribe_in(&search, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change) {
                    this.search_changed(cx);
                }
            }),
            cx.subscribe_in(&pick, window, |_, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&compose, window, |this, _, e: &InputEvent, window, cx| {
                match e {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        let text = this.compose.read(cx).value().trim().to_string();
                        let draft = this.open.and_then(|id| this.chat(id)).is_some_and(|c| c.draft == text);
                        if !text.is_empty() && !draft {
                            this.typed();
                        }
                    }
                    _ => {}
                }
            }),
            cx.subscribe_in(&login, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.sign_in(cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let was = std::mem::replace(&mut this.active, window.is_window_active());
                if was != this.active && this.auth == Auth::Ready {
                    this.here = Instant::now();
                    this.cmd(Cmd::Here(this.active));
                }
                if this.active {
                    this.animate(window, cx);
                } else {
                    this.keep_draft(cx);
                }
                this.mark_read(cx);
            }),
        ];
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                // Whatever has piled up is applied together and drawn once.
                let mut batch = vec![event];
                while let Ok(more) = events.try_recv() {
                    batch.push(more);
                }
                let done = this.update_in(cx, |this, window, cx| {
                    for event in batch {
                        this.apply(event, window, cx);
                    }
                    cx.notify();
                });
                if done.is_err() {
                    break;
                }
            }
        })
        .detach();
        let (clicks, mut clicked) = tokio::sync::mpsc::unbounded_channel();
        let notifier = Notifier::new(clicks, demo);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(id) = clicked.recv().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    cx.activate(true);
                    window.activate_window();
                    if let Some(chat) = this.chats.iter().find(|c| c.id == id).cloned() {
                        this.open_chat(chat, window, cx);
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let done = this.update(cx, |this, cx| {
                    let text = this.compose.read(cx).value().to_string();
                    if std::mem::replace(&mut this.rest, text.clone()) == text {
                        this.keep_draft(cx);
                    }
                    if this.active && this.auth == Auth::Ready && this.here.elapsed() > Duration::from_secs(100) {
                        this.here = Instant::now();
                        this.cmd(Cmd::Here(true));
                    }
                    this.save(cx);
                });
                if done.is_err() {
                    break;
                }
            }
        })
        .detach();

        let folders = store.folders();
        Self {
            cmds,
            store,
            auth: Auth::Connecting,
            chats,
            found: vec![],
            convs: HashMap::new(),
            open: None,
            list: ListState::new(0, ListAlignment::Bottom, px(600.)),
            search,
            compose,
            login,
            busy: false,
            reply: None,
            error: None,
            error_ix: 0,
            asked: HashSet::new(),
            temp: 0,
            active: true,
            demo,
            dirty: false,
            x: Extras { folders, ..Default::default() },
            p: Pages::default(),
            side: None,
            look,
            name,
            rest: String::new(),
            here: Instant::now(),
            pick,
            chat_scroll: UniformListScrollHandle::new(),
            notifier,
            badge: 0,
            _subs: subs,
        }
    }

    pub fn cmd(&self, cmd: Cmd) {
        let _ = self.cmds.send(cmd);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.dirty || self.demo {
            return;
        }
        self.dirty = false;
        let (store, chats) = (self.store.clone(), self.chats.clone());
        let open = self.open.and_then(|id| Some((id, self.convs.get(&id)?.messages.clone())));
        cx.background_executor()
            .spawn(async move {
                store.save_chats(&chats);
                if let Some((id, mut messages)) = open {
                    messages.retain(|m| m.sending == Sending::No);
                    store.save_messages(id, &messages);
                }
            })
            .detach();
    }

    // ------------------------------------------------------------- events

    pub fn apply(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Auth(auth) => {
                self.busy = false;
                self.error = None;
                if auth != Auth::Ready && auth != Auth::Connecting {
                    let (hint, masked) = match &auth {
                        Auth::Phone => ("+998 90 123 45 67".to_string(), false),
                        Auth::Code => ("Код из Telegram".into(), false),
                        Auth::Password(hint) => (hint.clone().map_or("Пароль".into(), |h| format!("Подсказка: {h}")), true),
                        _ => (String::new(), false),
                    };
                    self.login.update(cx, |s, cx| {
                        s.set_value("", window, cx);
                        s.set_placeholder(hint, window, cx);
                        s.set_masked(masked, window, cx);
                        s.focus(window, cx);
                    });
                }
                if auth == Auth::Ready
                    && let Some(id) = self.open
                {
                    self.cmd(Cmd::Open(id));
                }
                if auth == Auth::Ready {
                    self.cmd(Cmd::Tops);
                    self.cmd(Cmd::Stories);
                    self.cmd(Cmd::Here(self.active));
                }
                self.auth = auth;
            }
            Event::Chats(chats) => {
                // A channel that is only being looked at is not in the list.
                let guest = self.open.and_then(|id| self.chat(id)).filter(|c| chats.iter().all(|n| n.id != c.id)).cloned();
                self.chats = chats;
                self.chats.extend(guest);
                self.asked.clear();
                self.changed();
            }
            Event::History { chat, messages, older, end } => self.history(chat, messages, older, end, cx),
            Event::HistoryFailed(chat) => {
                let jumped = self.open == Some(chat) && self.p.jump.take().is_some();
                if let Some(c) = self.convs.get_mut(&chat) {
                    c.loading = jumped && !c.fresh;
                    if c.loading {
                        self.cmd(Cmd::Open(chat)); // its answer was put aside for the jump
                    }
                }
            }
            Event::Newer { chat, messages, end } => {
                if let Some(conv) = self.convs.get_mut(&chat).filter(|c| !c.tail) {
                    conv.loading = false;
                    conv.tail = end;
                    let last = conv.messages.iter().map(|m| m.id).max().unwrap_or(0);
                    let from = conv.messages.len();
                    conv.messages.extend(messages.into_iter().filter(|m| m.id > last));
                    let n = conv.messages.len();
                    if self.open == Some(chat) && n > from {
                        self.list.splice(from..from, n - from);
                        self.list.remeasure_items(album(&conv.messages, from.saturating_sub(1)));
                    }
                }
            }
            Event::Around { chat, id, messages, start, end } => {
                let current = self.open == Some(chat);
                if let Some(conv) = self.convs.get_mut(&chat).filter(|_| current && self.p.jump == Some(id)) {
                    conv.messages = messages;
                    (conv.end, conv.tail, conv.loading, conv.fresh) = (start, end, false, true);
                    self.list.reset(conv.messages.len());
                    self.p.jump = None;
                    self.jump(id, cx);
                }
            }
            Event::Profile(mut p) => {
                if self.open == Some(p.chat) {
                    if let Some(old) = self.p.profile.take().filter(|o| o.chat == p.chat && p.people.is_empty()) {
                        p.people = old.people;
                    }
                    self.p.profile = Some(p);
                }
            }
            Event::Shared { chat, kind, messages, more, end } => {
                if self.open == Some(chat) && self.p.tab == Some(kind) {
                    if !more {
                        self.p.shared.clear();
                    }
                    self.p.shared.extend(messages);
                    self.p.shared_end = end;
                    self.p.loading = false;
                }
            }
            Event::Hits { chat, text, messages } => {
                if self.open == Some(chat)
                    && let Some(s) = self.p.search.as_mut().filter(|s| s.done == text)
                {
                    (s.hits, s.at) = (messages, 0);
                    if let Some(id) = s.hits.first().map(|m| m.id) {
                        self.jump(id, cx);
                    }
                }
            }
            Event::Pins { chat, messages } => {
                if self.open == Some(chat) {
                    (self.p.pins, self.p.pin_at) = (messages, 0);
                }
            }
            Event::Repinned(chat) => {
                if self.open == Some(chat) {
                    self.cmd(Cmd::Pins(chat));
                }
            }
            Event::Typing { chat, who, what } => self.typing(chat, who, what, cx),
            Event::Seen { user, seen } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == user && !c.me && c.kind == Kind::User) {
                    c.seen = seen;
                }
            }
            Event::Pinned { chat, on } => {
                if let Some(ix) = self.chats.iter().position(|c| c.id == chat) {
                    // The newest pinned chat becomes the first one, as in the other apps.
                    let mut c = self.chats.remove(ix);
                    c.pinned = on;
                    self.chats.insert(0, c);
                    self.changed();
                }
            }
            Event::Marked { chat, on } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                    c.marked = on;
                    self.dirty = true;
                }
            }
            Event::Draft { chat, text } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                    let old = std::mem::replace(&mut c.draft, text.clone());
                    self.dirty = true;
                    // What is being written here is not replaced by what was written elsewhere.
                    if self.open == Some(chat) && self.x.editing.is_none() && self.compose.read(cx).value().trim() == old {
                        self.compose.update(cx, |s, cx| s.set_value(text, window, cx));
                    }
                }
            }
            Event::Left(chat) => {
                self.chats.retain(|c| c.id != chat);
                self.convs.remove(&chat);
                self.notifier.clear(chat);
                if self.open == Some(chat) {
                    self.leave_chat(window, cx);
                    (self.open, self.side) = (None, None);
                    self.compose.update(cx, |s, cx| s.set_value("", window, cx));
                }
                self.changed();
            }
            Event::Answer { text, url } => {
                if !text.is_empty() {
                    self.tell(text, cx);
                }
                if let Some(url) = url {
                    let then = crate::pages::Then::Link(url.clone());
                    self.p.ask = Some(crate::pages::Ask { title: "Открыть ссылку?".into(), text: url, yes: "Открыть", then });
                }
            }
            Event::Poll { poll, min } => {
                for (chat, conv) in &mut self.convs {
                    for (ix, m) in conv.messages.iter_mut().enumerate() {
                        if let Some(p) = m.poll.as_mut().filter(|p| p.id == poll.id) {
                            p.count(&poll, min);
                            if self.open == Some(*chat) {
                                self.list.remeasure_items(ix..ix + 1);
                            }
                        }
                    }
                }
            }
            Event::Go(mut chat, id) => {
                if let Some(old) = self.chats.iter_mut().find(|c| c.id == chat.id) {
                    // The name search knows less about a chat than the list does.
                    (chat.last, chat.unread, chat.read_out) = (old.last.take(), old.unread, old.read_out);
                    (chat.pinned, chat.archived, chat.muted) = (old.pinned, old.archived, old.muted);
                    (chat.avatar, chat.draft, chat.marked) = (old.avatar.take(), std::mem::take(&mut old.draft), old.marked);
                    *old = chat.clone();
                }
                self.dirty = true;
                self.open_chat(chat, window, cx);
                if let Some(id) = id {
                    self.jump(id, cx);
                }
            }
            Event::Stories(list) => self.p.stories = list,
            Event::New { chat, message, info, silent } => self.new_message(chat, message, info, silent, cx),
            Event::Reactions { chat, id, mut reactions, min } => {
                if let Some(mut m) = self.find(chat, id) {
                    if min {
                        for r in &mut reactions {
                            r.mine = m.reactions.iter().any(|o| o.mine && o.emoji == r.emoji && o.custom == r.custom && o.paid == r.paid);
                        }
                    }
                    m.reactions = reactions;
                    self.replace(chat, id, m);
                    self.dirty = true;
                }
            }
            Event::Folders(folders) => {
                if !self.demo {
                    self.store.save_folders(&folders);
                }
                if self.x.folder.is_some_and(|id| id > 0 && folders.iter().all(|f| f.id != id)) {
                    self.x.folder = None;
                }
                self.x.folders = folders;
            }
            Event::Archived { chat, archived } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                    c.archived = archived;
                    self.dirty = true;
                }
            }
            Event::Tops(tops) => self.x.tops = tops,
            Event::Muted { chat, muted } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                    c.muted = muted;
                    self.dirty = true;
                }
            }
            Event::Edited { chat, message } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat)
                    && c.last.as_ref().is_some_and(|l| l.id == message.id)
                {
                    c.last = Some(message.clone());
                }
                self.replace(chat, message.id, message);
                self.dirty = true;
            }
            Event::Deleted { channel, ids } => self.deleted(channel, &ids),
            Event::ReadOut { chat, max } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                    c.read_out = c.read_out.max(max);
                    self.dirty = true;
                }
            }
            Event::ReadIn { chat, unread } => {
                if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                    c.unread = unread;
                    self.dirty = true;
                    if unread == 0 {
                        self.notifier.clear(chat);
                    }
                }
            }
            Event::Sent { chat, temp, result } => match result {
                Ok(message) => {
                    if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                        c.last = Some(message.clone());
                    }
                    let known = self.convs.get(&chat).is_some_and(|c| c.messages.iter().any(|m| m.id == message.id));
                    if known {
                        self.remove(chat, &[temp]); // the update came first
                    } else {
                        self.replace(chat, temp, message);
                    }
                    self.changed();
                }
                Err(text) => {
                    if let Some(mut m) = self.convs.get(&chat).and_then(|c| c.messages.iter().find(|m| m.id == temp).cloned()) {
                        m.sending = Sending::Failed;
                        self.replace(chat, temp, m);
                    }
                    self.fail(text, cx);
                }
            },
            Event::Avatar { chat, path } => {
                for c in self.chats.iter_mut().chain(&mut self.found).filter(|c| c.id == chat) {
                    c.avatar = Some(path.clone());
                }
                if self.chat(chat).is_none() {
                    self.p.faces.insert(chat, path);
                }
                self.dirty = true;
            }
            Event::File { id, ok } => self.file_arrived(id, ok, window, cx),
            Event::Stickers(sets) => self.x.stickers = sets,
            Event::Gifs(gifs) => self.x.gifs = gifs,
            Event::PhotoReady => {} // drawing again is enough, the file is there
            Event::Found { query, chats, messages } => {
                if self.search.read(cx).value().trim() == query {
                    self.found = chats;
                    self.p.hits = messages.into_iter().filter(|(id, _)| self.chat(*id).is_some()).collect();
                }
            }
            Event::Error(text) => {
                self.busy = false;
                self.fail(text, cx);
            }
        }
    }

    pub fn fail(&mut self, text: String, cx: &mut Context<Self>) {
        self.error = Some(text);
        self.error_ix += 1;
        let ix = self.error_ix;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                if this.error_ix == ix {
                    this.error = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn changed(&mut self) {
        sort(&mut self.chats);
        self.dirty = true;
    }

    fn history(&mut self, chat: i64, page: Vec<Msg>, older: bool, end: bool, cx: &mut Context<Self>) {
        let current = self.open == Some(chat);
        let Some(conv) = self.convs.get_mut(&chat) else { return };
        conv.loading = false;
        for p in page.iter().filter_map(|m| m.photo.as_ref()) {
            self.asked.remove(&p.id);
        }
        if older {
            conv.end = end;
            let first = conv.messages.iter().map(|m| m.id).find(|id| *id > 0).unwrap_or(i32::MAX);
            let new: Vec<_> = page.into_iter().filter(|m| m.id < first).collect();
            let n = new.len();
            conv.messages.splice(0..0, new);
            if current {
                self.list.splice(0..0, n);
                if n > 0 {
                    self.list.remeasure_items(album(&conv.messages, n)); // it may lose the date above it
                }
            }
        } else {
            if !conv.tail || (current && self.p.jump.is_some()) {
                conv.loading = current && self.p.jump.is_some();
                return; // the window has gone to another part of the chat meanwhile
            }
            // The cache gives the first look, the server has the last word.
            let from = page.first().map_or(0, |m| m.id);
            let pending: Vec<_> = conv.messages.iter().filter(|m| m.id < 0).cloned().collect();
            conv.messages = page;
            conv.messages.extend(pending);
            conv.end = end || from == 0;
            conv.fresh = true;
            let n = conv.messages.len();
            if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                if c.last.is_none() {
                    c.last = conv.messages.last().cloned();
                }
                let new = conv.messages.iter().enumerate().filter(|(_, m)| !m.out).rev().take(c.unread.max(0) as usize).last();
                if current && c.unread > 0 {
                    self.p.news = new.map(|(ix, _)| conv.messages[album(&conv.messages, ix).start].id);
                }
            }
            if current {
                self.list.reset(n);
                let first = self.p.news.and_then(|id| conv.messages.iter().position(|m| m.id == id));
                if let Some(ix) = first {
                    self.list.scroll_to(ListOffset { item_ix: ix.saturating_sub(1), offset_in_item: px(0.) });
                }
            }
            self.dirty = true;
            self.mark_read(cx);
        }
    }

    fn new_message(&mut self, chat: i64, message: Msg, info: Option<Chat>, silent: bool, cx: &mut Context<Self>) {
        let seen = self.open == Some(chat) && self.active;
        if !message.out {
            self.p.typing.remove(&chat);
        }
        match self.chats.iter_mut().find(|c| c.id == chat) {
            Some(c) => {
                if c.last.as_ref().is_none_or(|l| l.id != message.id) && !message.out && !seen {
                    c.unread += 1;
                }
                if message.out {
                    c.unread = 0;
                }
                c.last = Some(message.clone());
            }
            None => {
                if let Some(mut c) = info {
                    c.unread = (!message.out && !seen) as i32;
                    c.last = Some(message.clone());
                    self.chats.push(c);
                }
            }
        }
        // After sleep old messages come in a heap: only fresh ones are worth a notification.
        let fresh = chrono::Utc::now().timestamp() - message.date < 120;
        if !message.out
            && !seen
            && fresh
            && let Some(c) = self.chats.iter().find(|c| c.id == chat && !c.muted && !c.me)
        {
            self.notifier.show(chat, &c.name, &preview(c, &message), !silent);
        }
        if let Some(conv) = self.convs.get_mut(&chat)
            && conv.tail
            && conv.messages.iter().all(|m| m.id != message.id)
        {
            conv.messages.push(message);
            if self.open == Some(chat) {
                let n = conv.messages.len();
                self.list.splice(n - 1..n - 1, 1);
                self.list.remeasure_items(album(&conv.messages, n - 1));
            }
        }
        self.changed();
        if seen {
            self.cmd(Cmd::Read(chat));
        }
        cx.notify();
    }

    pub fn find(&self, chat: i64, id: i32) -> Option<Msg> {
        self.convs.get(&chat)?.messages.iter().find(|m| m.id == id).cloned()
    }

    pub fn replace(&mut self, chat: i64, id: i32, message: Msg) {
        if let Some(conv) = self.convs.get_mut(&chat)
            && let Some(ix) = conv.messages.iter().position(|m| m.id == id)
        {
            conv.messages[ix] = message;
            if self.open == Some(chat) {
                self.list.remeasure_items(album(&conv.messages, ix));
            }
        }
    }

    fn remove(&mut self, chat: i64, ids: &[i32]) {
        let current = self.open == Some(chat);
        let Some(conv) = self.convs.get_mut(&chat) else { return };
        for id in ids {
            if let Some(ix) = conv.messages.iter().position(|m| m.id == *id) {
                conv.messages.remove(ix);
                if current {
                    self.list.splice(ix..ix + 1, 0);
                    for near in [ix.saturating_sub(1), ix] {
                        if near < conv.messages.len() {
                            self.list.remeasure_items(album(&conv.messages, near));
                        }
                    }
                }
            }
        }
    }

    fn deleted(&mut self, channel: Option<i64>, ids: &[i32]) {
        let targets: Vec<i64> = match channel {
            Some(id) => vec![id],
            // Supergroups and channels number their messages on their own.
            None => self.convs.keys().copied().filter(|id| !own_numbers(*id)).collect(),
        };
        for chat in targets {
            self.remove(chat, ids);
            let last = self.convs.get(&chat).and_then(|c| c.messages.last().cloned());
            if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat)
                && c.last.as_ref().is_some_and(|l| ids.contains(&l.id))
            {
                c.last = last;
            }
        }
        self.changed();
    }

    fn mark_read(&mut self, _: &mut Context<Self>) {
        if let Some(id) = self.open
            && self.active
            && self.convs.get(&id).is_some_and(|c| c.fresh)
            && let Some(c) = self.chats.iter_mut().find(|c| c.id == id)
            && (c.unread > 0 || c.marked)
        {
            if std::mem::take(&mut c.marked) {
                let _ = self.cmds.send(Cmd::Change(id, Change::Unread(false)));
            }
            c.unread = 0;
            self.dirty = true;
            self.notifier.clear(id);
            self.cmd(Cmd::Read(id));
        }
    }

    // ------------------------------------------------------------- actions

    pub fn open_chat(&mut self, chat: Chat, window: &mut Window, cx: &mut Context<Self>) {
        let id = chat.id;
        if self.open == Some(id) {
            return;
        }
        if self.chats.iter().all(|c| c.id != id) {
            self.chats.push(chat); // found by search
            self.changed();
        }
        self.keep_draft(cx);
        self.save(cx);
        self.leave_chat(window, cx);
        self.open = Some(id);
        let old = std::mem::take(&mut self.p);
        // These do not belong to one chat.
        self.p = Pages { typing: old.typing, stories: old.stories, hits: old.hits, answer: old.answer, faces: old.faces, asked: old.asked, ..Default::default() };
        self.reply = None;
        // A few recent conversations stay in memory, the rest are read from disk again.
        if self.convs.len() > 12 {
            self.convs.clear();
        }
        let conv = self.convs.entry(id).or_insert_with(|| Conv {
            messages: self.store.messages(id),
            end: false,
            tail: true,
            loading: false,
            fresh: false,
        });
        if !conv.tail {
            // It was left somewhere in the past. A chat always opens at its end.
            conv.messages = self.store.messages(id);
            (conv.end, conv.tail) = (false, true);
        }
        conv.fresh = false;
        conv.loading = true;
        self.list = ListState::new(conv.messages.len(), ListAlignment::Bottom, px(600.));
        let this = cx.weak_entity();
        self.list.set_scroll_handler(move |e, _, cx| {
            let (old, new, far) = (e.visible_range.start < 12, e.visible_range.end + 12 > e.count, e.visible_range.end + 6 < e.count);
            let this = this.clone();
            cx.defer(move |cx| {
                let _ = this.update(cx, |this, cx| {
                    if old {
                        this.load_older();
                    }
                    if new {
                        this.load_newer();
                    }
                    let far = far || this.open.and_then(|id| this.convs.get(&id)).is_some_and(|c| !c.tail);
                    if this.p.far != far {
                        this.p.far = far;
                        cx.notify();
                    }
                });
            });
        });
        self.cmd(Cmd::Open(id));
        self.cmd(Cmd::Pins(id));
        if self.side.is_some() {
            self.side = None;
            self.toggle_profile(cx);
        } else if id < 0 {
            self.cmd(Cmd::Profile(id, false)); // for the number of members
        }
        let draft = self.chat(id).map(|c| c.draft.clone()).unwrap_or_default();
        self.compose.update(cx, |s, cx| {
            s.set_value(draft, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn load_older(&mut self) {
        if let Some(id) = self.open
            && let Some(conv) = self.convs.get_mut(&id)
            && !conv.loading
            && !conv.end
            && conv.fresh
            && let Some(first) = conv.messages.iter().map(|m| m.id).find(|id| *id > 0)
        {
            conv.loading = true;
            self.cmd(Cmd::Older(id, first));
        }
    }

    fn load_newer(&mut self) {
        if let Some(id) = self.open
            && let Some(conv) = self.convs.get_mut(&id)
            && !conv.loading
            && !conv.tail
            && let Some(last) = conv.messages.iter().map(|m| m.id).max()
        {
            conv.loading = true;
            self.cmd(Cmd::Newer(id, last));
        }
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.compose.read(cx).value().trim().to_string();
        if !self.x.attached.is_empty() {
            if text.encode_utf16().count() > 1024 {
                return self.fail("Подпись к файлу длиннее 1024 знаков".into(), cx);
            }
            self.compose.update(cx, |s, cx| s.set_value("", window, cx));
            return self.send_attached(text, cx);
        }
        if text.encode_utf16().count() <= 4096 && self.submit_action(&text, window, cx) {
            return;
        }
        if text.is_empty() {
            return;
        }
        if text.encode_utf16().count() > 4096 {
            return self.fail("Сообщение длиннее 4096 знаков. Раздели его на части".into(), cx);
        }
        self.compose.update(cx, |s, cx| s.set_value("", window, cx));
        self.send_text(text, cx);
    }

    pub fn send_text(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(id) = self.open else { return };
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == id) {
            c.draft.clear(); // Telegram drops its copy together with sending
        }
        self.temp -= 1;
        let (shown, styles) = marks(&text);
        let mut message = crate::demo::message(self.temp, true, &shown, now());
        message.styles = styles;
        message.reply_to = self.reply.take();
        message.sending = Sending::Pending;
        let reply_to = message.reply_to;
        self.show_pending(id, message);
        self.cmd(Cmd::Send { chat: id, temp: self.temp, text, reply_to });
        cx.notify();
    }

    pub fn show_pending(&mut self, chat: i64, message: Msg) {
        self.p.news = None;
        if let Some(conv) = self.convs.get_mut(&chat) {
            if !conv.tail {
                (conv.tail, conv.loading) = (true, true); // back to the end of the chat
                let _ = self.cmds.send(Cmd::Open(chat));
            }
            conv.messages.push(message);
            let n = conv.messages.len();
            self.list.splice(n - 1..n - 1, 1);
            self.list.scroll_to_end();
        }
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let value = self.login.read(cx).value().to_string();
        if self.busy || value.trim().is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        self.cmd(match &self.auth {
            Auth::Phone => Cmd::Phone(value.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect()),
            Auth::Code => Cmd::Code(value.chars().filter(char::is_ascii_digit).collect()),
            Auth::Password(_) => Cmd::Password(value),
            _ => return,
        });
        cx.notify();
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.found.clear();
        self.p.hits.clear();
        let query = self.search.read(cx).value().trim().to_string();
        if query.chars().count() >= 3 && self.auth == Auth::Ready {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                let _ = this.update(cx, |this, cx| {
                    if this.search.read(cx).value().trim() == query {
                        this.cmd(Cmd::Search(query));
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.p.show.is_some() {
            self.close_story(window, cx);
        } else if self.p.ask.take().is_some() || self.p.editor.take().is_some() {
        } else if self.x.camera.is_some() {
            self.stop_camera(window, cx);
        } else if self.x.deleting.take().is_some() {
        } else if self.x.viewer.take().is_some() || self.x.panel.take().is_some() {
            // one step at a time
        } else if self.p.search.take().is_some() {
            self.compose.update(cx, |s, cx| s.focus(window, cx));
        } else if !self.p.chosen.is_empty() {
            self.p.chosen.clear();
        } else if !self.drop_action(window, cx) {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            self.found.clear();
            self.p.hits.clear();
            self.side = None;
            self.compose.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    /// The window plays by itself and writes 15 raw frames a second to stdout. See tools/gif.sh.
    #[cfg(feature = "tour")]
    pub fn tour(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = std::env::var_os("STRIZH_SHOTS") {
            return self.shots(dir.into(), window, cx);
        }
        cx.spawn_in(window, async move |_, cx| {
            use std::io::Write;
            cx.background_executor().timer(Duration::from_millis(900)).await; // the chats are there by then
            for frame in 0.. {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                // A window that nobody sees is not drawn by itself.
                let Ok(Ok(image)) = cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    window.render_to_image()
                }) else {
                    continue;
                };
                if frame == 0 {
                    eprintln!("{}x{}", image.width(), image.height());
                }
                if std::io::stdout().write_all(image.as_raw()).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let wait = |cx: &AsyncWindowContext, ms| cx.background_executor().timer(Duration::from_millis(ms));
            wait(cx, 1500).await;
            for (chat, turns) in [(4, 45), (6, 0)] {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(c) = this.chats.iter().find(|c| c.id == chat).cloned() {
                        this.open_chat(c, window, cx);
                    }
                });
                wait(cx, 900).await;
                for i in 0..turns * 2 {
                    let _ = this.update(cx, |this, cx| {
                        this.list.scroll_by(px(if i < turns { -28. } else { 28. }));
                        cx.notify();
                    });
                    wait(cx, 25).await;
                }
                wait(cx, 500).await;
                if chat == 4 {
                    for _ in 0..2 {
                        let _ = this.update(cx, |this, cx| this.toggle_profile(cx));
                        wait(cx, 1100).await;
                    }
                }
            }
            let text = "Пишу из Strizh, он на Rust 🦀";
            for (ix, c) in text.char_indices() {
                let part = text[..ix + c.len_utf8()].to_string();
                let _ = this.update_in(cx, |this, window, cx| this.compose.update(cx, |s, cx| s.set_value(part, window, cx)));
                wait(cx, 55).await;
            }
            wait(cx, 300).await;
            let _ = this.update_in(cx, |this, window, cx| this.submit(window, cx));
            wait(cx, 1000).await;
            for part in ["к", "ко", "кот", "коти", "котик"] {
                let _ = this.update_in(cx, |this, window, cx| this.search.update(cx, |s, cx| s.set_value(part, window, cx)));
                wait(cx, 130).await;
            }
            wait(cx, 1800).await;
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }

    /// `STRIZH_SHOTS=folder`: goes through every kind of message and saves what the window shows.
    #[cfg(feature = "tour")]
    fn shots(&self, dir: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        use crate::extras::Tab;
        cx.spawn_in(window, async move |this, cx| {
            // The system does not draw windows that nobody sees, so it is done by hand.
            async fn wait(cx: &mut AsyncWindowContext, ms: u64) {
                for _ in 0..ms / 33 {
                    cx.background_executor().timer(Duration::from_millis(33)).await;
                    let _ = cx.update(|window, cx| window.draw(cx).clear(cx));
                }
            }
            wait(cx, 1000).await;
            for (step, name) in ["round", "media", "album", "emoji", "stickers", "gifs", "attached", "viewer", "end", "menu", "reacted", "camera", "full-menu", "picker", "comment", "forwarded", "edit", "edited", "delete", "folder", "extras", "extras-end", "voted", "profile", "people", "files", "search", "past", "back", "choose", "chat-menu", "ask", "new-folder", "new-group", "story", "story-video", "found", "narrow", "story-next"].into_iter().enumerate() {
                if step < std::env::var("STRIZH_FROM").ok().and_then(|n| n.parse().ok()).unwrap_or(0) || step > std::env::var("STRIZH_TO").ok().and_then(|n| n.parse().ok()).unwrap_or(99) {
                    continue;
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    this.active = true;
                    let files: Vec<File> = this.open.map(|id| this.convs[&id].messages.iter().filter_map(|m| m.file.clone()).collect()).unwrap_or_default();
                    let mut play = |this: &mut Self, kind| {
                        if let Some(f) = files.iter().find(|f| f.kind == kind) {
                            this.open_file(f, window, cx);
                        }
                    };
                    match step {
                        0 => {
                            let chat = this.chats.iter().find(|c| c.id == 3).cloned().unwrap();
                            this.open_chat(chat, window, cx);
                        }
                        1 => {
                            this.list.scroll_to(ListOffset { item_ix: 21, offset_in_item: px(0.) });
                            play(this, FileKind::Voice);
                        }
                        2 => this.list.scroll_to(ListOffset { item_ix: 18, offset_in_item: px(0.) }),
                        3 => this.show_tab(Tab::Emoji, cx),
                        4 => this.show_tab(Tab::Stickers, cx),
                        5 => this.show_tab(Tab::Gifs, cx),
                        6 => {
                            this.x.panel = None;
                            let paths = [this.store.photo(1), this.store.photo(2), this.store.media("16.pdf")];
                            this.attach(paths, cx);
                        }
                        7 => this.x.viewer = Some(this.store.photo(1)),
                        9 => this.list.scroll_to(ListOffset { item_ix: 26, offset_in_item: px(0.) }),
                        10 => {}
                        12 => {
                            this.x.pretend = None;
                            let chat = this.chats.iter().find(|c| c.id == 6).cloned().unwrap();
                            this.open_chat(chat, window, cx);
                        }
                        13 => {
                            let m = this.convs[&6].messages.last().unwrap().clone();
                            this.start_forward(vec![m.id], m.preview(), window, cx);
                        }
                        14 => {
                            this.x.picking = false;
                            let chat = this.chats.iter().find(|c| c.id == 3).cloned().unwrap();
                            this.open_chat(chat, window, cx);
                            this.compose.update(cx, |s, cx| s.set_value("Глянь", window, cx));
                        }
                        15 | 17 => this.submit(window, cx),
                        16 => {
                            let m = this.convs[&3].messages.iter().rev().find(|m| m.out && m.forwarded.is_none()).unwrap().clone();
                            this.start_edit(m.id, format!("{}, срочно", m.text), window, cx);
                        }
                        18 => this.x.deleting = Some(vec![this.convs[&3].messages.last().unwrap().id]),
                        19 => {
                            this.x.deleting = None;
                            this.x.folder = Some(3);
                        }
                        20 => {
                            (this.x.folder, this.x.forward) = (None, None);
                            let chat = this.chats.iter().find(|c| c.id == 4).cloned().unwrap();
                            this.open_chat(chat, window, cx);
                            this.list.scroll_to(ListOffset { item_ix: 20, offset_in_item: px(0.) });
                        }
                        21 => this.list.scroll_to(ListOffset { item_ix: 20, offset_in_item: px(0.) }),
                        22 => {
                            let key = this.convs[&4].messages.iter().find_map(|m| m.buttons.first()).unwrap()[0].clone();
                            this.press(5204, &key, window, cx);
                            this.cmd(Cmd::Vote { chat: 4, id: 5201, options: vec![vec![1]] });
                            this.list.scroll_to(ListOffset { item_ix: 22, offset_in_item: px(0.) });
                        }
                        23 => this.toggle_profile(cx),
                        24 => this.show_shared(None, cx),
                        25 => this.show_shared(Some(Shared::Files), cx),
                        26 => {
                            this.side = None;
                            let chat = this.chats.iter().find(|c| c.id == 6).cloned().unwrap();
                            this.open_chat(chat, window, cx);
                            this.start_search(window, cx);
                            this.look.update(cx, |s, cx| s.set_value("палатку", window, cx));
                            this.search_step(false, cx);
                        }
                        27 => {
                            this.p.search = None;
                            this.jump(1500, cx);
                        }
                        28 => this.to_end(cx),
                        29 => {
                            let ids: Vec<i32> = this.convs[&6].messages.iter().rev().take(3).map(|m| m.id).collect();
                            this.choose(&ids, cx);
                        }
                        30 => this.p.chosen.clear(),
                        31 => {
                            let chat = this.chat(6).cloned().unwrap();
                            this.p.ask = Some(this.ask_leave(&chat));
                        }
                        32 => {
                            this.p.ask = None;
                            let f = this.x.folders[0].clone();
                            this.edit_folder(f, false, window, cx);
                        }
                        33 => this.edit_folder(Folder::default(), true, window, cx),
                        34 => {
                            this.p.editor = None;
                            this.show_story(0, 0, window, cx);
                        }
                        35 => this.show_story(1, 0, window, cx),
                        38 => this.show_story(0, 0, window, cx),
                        36 => {
                            this.close_story(window, cx);
                            this.search.update(cx, |s, cx| s.set_value("палатку", window, cx));
                            this.search_changed(cx);
                        }
                        37 => {
                            this.search.update(cx, |s, cx| s.set_value("", window, cx));
                            window.resize(size(px(760.), px(720.)));
                            this.toggle_profile(cx);
                        }
                        11 => {
                            let bytes = [0xd0, 0x90, 0x60, 0xff].repeat(400 * 400);
                            let image = image::RgbaImage::from_raw(400, 400, bytes).unwrap();
                            this.x.pretend = Some(std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(image)])));
                        }
                        _ => {
                            this.x.viewer = None;
                            this.send_attached("Три файла разом".into(), cx);
                            this.list.scroll_to_end();
                        }
                    }
                    cx.notify();
                });
                if step == 0 {
                    wait(cx, 600).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        let f = this.convs[&3].messages.iter().filter_map(|m| m.file.clone()).find(|f| f.kind == FileKind::Round);
                        f.inspect(|f| this.open_file(f, window, cx));
                    });
                }
                wait(cx, 200).await;
                let _ = cx.update(|window, cx| match step {
                    9 => click(window, cx, MouseButton::Right, 440., 170.),
                    10 => click(window, cx, MouseButton::Left, 465., 200.),
                    12 => click(window, cx, MouseButton::Right, 950., 560.),
                    30 => click(window, cx, MouseButton::Right, 150., 330.),
                    31 => click(window, cx, MouseButton::Left, 700., 20.),
                    _ => {}
                });
                wait(cx, if step == 38 { 7000 } else { 600 }).await; // a picture stays for six seconds
                let _ = this.update(cx, |this, _| {
                    let playing: Vec<_> = this.x.videos.iter().map(|(id, v)| (*id, v.frame.is_some())).collect();
                    eprintln!("{name}: story {:?}, videos {playing:?}, sound {:?}", this.p.show.as_ref().map(|s| (s.who, s.item)), this.x.sound.as_ref().map(|(s, _)| s.progress()));
                });
                if let Ok(Ok(image)) = cx.update(|window, _| window.render_to_image()) {
                    let _ = image.save(dir.join(format!("{step}-{name}.png")));
                }
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }

    // ------------------------------------------------------------- drawing

    fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut shown: Vec<Chat> = if query.is_empty() {
            self.in_folder()
        } else {
            let hit = |c: &&Chat| {
                c.name.to_lowercase().contains(&query) || c.username.as_ref().is_some_and(|u| u.to_lowercase().contains(query.trim_start_matches('@')))
            };
            self.chats.iter().filter(hit).cloned().collect()
        };
        for c in &self.found {
            if shown.iter().all(|s| s.id != c.id) {
                shown.push(c.clone());
            }
        }
        let empty = match (shown.is_empty(), query.is_empty()) {
            (true, true) if !self.chats.is_empty() => Some("В этой папке пусто"),
            (true, true) => Some("Загружаю чаты"),
            (true, false) => Some("Ничего не нашлось"),
            _ => None,
        };
        let chats = shown.len();
        let hits = if query.is_empty() { vec![] } else { self.p.hits.clone() };
        let count = chats + hits.len();
        let empty = empty.filter(|_| hits.is_empty());
        let this = cx.weak_entity();
        let new = Button::new("new").ghost().child(icon("plus", 18., DIM)).dropdown_menu(move |menu, _, _| {
            let (group, folder) = (this.clone(), this.clone());
            menu.item(PopupMenuItem::new("Новая группа").on_click(move |_, window, cx| {
                let _ = group.update(cx, |this, cx| this.edit_folder(Folder::default(), true, window, cx));
            }))
            .item(PopupMenuItem::new("Новая папка").on_click(move |_, window, cx| {
                let _ = folder.update(cx, |this, cx| this.edit_folder(Folder::default(), false, window, cx));
            }))
        });
        div()
            .w(px(320.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(SIDE))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .pt(px(38.))
                    .px_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.search).cleanable(true)))
                    .child(new),
            )
            .children(query.is_empty().then(|| self.stories_row(cx)).flatten())
            .children(query.is_empty().then(|| self.folder_tabs(cx)).flatten())
            .when_some(empty, |d, text| d.child(div().p_4().text_sm().text_color(rgb(DIM)).child(text)))
            .child(
                uniform_list(
                    "chats",
                    count,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        range
                            .map(|ix| match shown.get(ix) {
                                Some(chat) => this.chat_row(chat, None, cx),
                                None => {
                                    let (id, m) = &hits[ix - chats];
                                    let chat = this.chat(*id).cloned();
                                    chat.map_or(div().h(px(ROW)).into_any_element(), |c| this.chat_row(&c, Some(m), cx))
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.chat_scroll)
                .flex_1(),
            )
    }

    /// A chat, or a message found in it.
    fn chat_row(&mut self, chat: &Chat, hit: Option<&Msg>, cx: &mut Context<Self>) -> AnyElement {
        let active = self.open == Some(chat.id) && hit.is_none();
        let found = hit.map(|m| m.id);
        if chat.avatar.is_none() && chat.has_avatar && self.auth == Auth::Ready && self.asked.insert(chat.id) {
            self.cmd(Cmd::Avatar(chat.id));
        }
        let (time, preview) = hit.or(chat.last.as_ref()).map(|m| (short_date(m.date), preview(chat, m))).unwrap_or_default();
        let typing = self.typing_text(chat).filter(|_| hit.is_none());
        let draft = (!active && hit.is_none() && !chat.draft.is_empty()).then(|| chat.draft.clone());
        let color = if active { TEXT } else { DIM };
        let line = match (typing, draft) {
            (Some(text), _) => div().text_color(rgb(if active { TEXT } else { BLUE })).child(text),
            (_, Some(text)) => div().flex().gap_1().text_color(rgb(color)).child(div().text_color(rgb(RED)).child("Черновик:")).child(div().min_w_0().truncate().child(text)),
            _ => div().text_color(rgb(color)).child(preview),
        };
        let clicked = chat.clone();
        let menu = self.chat_menu(chat, cx);
        let row = div()
            .id(match found {
                Some(id) => ElementId::from(SharedString::from(format!("hit {} {id}", chat.id))),
                None => ("chat", chat.id as u64).into(),
            })
            .h(px(ROW))
            .w_full()
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .when(active, |d| d.bg(rgb(ACTIVE)))
            .when(!active, |d| d.hover(|s| s.bg(rgb(HOVER))))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_chat(clicked.clone(), window, cx);
                if let Some(id) = found {
                    this.jump(id, cx);
                }
            }))
            .child(div().relative().flex_none().child(avatar(chat, 44.)).when(online(chat.seen), |d| {
                d.child(div().absolute().right(px(0.)).bottom(px(0.)).size(px(12.)).rounded_full().border_2().border_color(rgb(if active { ACTIVE } else { SIDE })).bg(rgb(0x7fd18b)))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(chat.name.clone()))
                            .when(chat.muted, |d| d.child(icon("bell-off", 12., DIM)))
                            .child(div().flex_1())
                            .child(div().text_xs().text_color(rgb(DIM)).child(time)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(line.flex_1().min_w_0().truncate().text_sm())
                            .when(chat.pinned && chat.unread == 0 && !chat.marked && hit.is_none(), |d| d.child(icon("pin", 13., DIM)))
                            .when((chat.unread > 0 || chat.marked) && hit.is_none(), |d| {
                                d.child(
                                    div()
                                        .px_1p5()
                                        .min_w(px(20.))
                                        .h(px(20.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .bg(rgb(if chat.muted { 0x4a586c } else { BLUE }))
                                        .text_color(rgb(if chat.muted { TEXT } else { BG }))
                                        .child(match chat.unread {
                                            0 => String::new(),
                                            1000.. => "999+".into(),
                                            n => n.to_string(),
                                        }),
                                )
                            }),
                    ),
            );
        if found.is_some() { row.into_any_element() } else { with_menu(row, menu) }
    }

    fn conversation(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(chat) = self.open.and_then(|id| self.chats.iter().find(|c| c.id == id)).cloned() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(DIM))
                .child("Выбери чат слева")
                .into_any_element();
        };
        let conv = &self.convs[&chat.id];
        let empty = conv.messages.is_empty().then_some(if conv.loading { "Загружаю" } else { "Тут пока пусто" });
        let (about, about_color) = self.status(&chat);
        let text_of = |id: i32| conv.messages.iter().find(|m| m.id == id).map(|m| m.preview()).unwrap_or_default();
        let action = match (&self.x.editing, &self.x.forward, &self.reply) {
            (Some(id), ..) => Some(("Правка", text_of(*id))),
            (_, Some(f), _) if !self.x.picking => Some(("Переслать", f.text.clone())),
            (.., Some(id)) => Some(("Ответ", text_of(*id))),
            _ => None,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach(paths.paths().to_vec(), cx)))
            .child(
                div()
                    .id("header")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_profile(cx)))
                    .h(px(56.))
                    .flex_none()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(avatar(&chat, 34.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(chat.name.clone()))
                            .child(div().truncate().text_xs().text_color(rgb(about_color)).child(about)),
                    )
                    .child(round_button("find", "search").on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.start_search(window, cx);
                    }))),
            )
            .children(self.search_bar(cx))
            .children(self.pin_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    // Pictures leave memory together with the conversation.
                    .image_cache(retain_all(("photos", chat.id as u64)))
                    .when_some(empty, |d, text| {
                        d.child(div().absolute().inset_0().flex().items_center().justify_center().text_sm().text_color(rgb(DIM)).child(text))
                    })
                    .child(list(self.list.clone(), cx.processor(|this, ix, window, cx| this.message(ix, window, cx))).size_full())
                    .when(self.p.far && self.x.panel.is_none(), |d| {
                        d.child(
                            round_button("to-end", "chevron-down")
                                .absolute()
                                .right(px(16.))
                                .bottom(px(12.))
                                .bg(rgb(SIDE))
                                .border_1()
                                .border_color(rgb(LINE))
                                .on_click(cx.listener(|this, _, _, cx| this.to_end(cx))),
                        )
                    })
                    .when_some(self.x.panel.filter(|_| chat.can_write), |d, tab| d.child(self.panel(tab, cx)))
                    .when_some(self.filming(), |d, (frame, secs)| d.child(self.finder(frame, secs))),
            )
            .when_some(action, |d, (label, text)| {
                d.child(
                    div()
                        .px_4()
                        .pt_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(div().text_color(rgb(BLUE)).child(label))
                        .child(div().flex_1().min_w_0().truncate().text_color(rgb(DIM)).child(text))
                        .child(Button::new("no-reply").ghost().label("Убрать").on_click(cx.listener(|this, _, window, cx| {
                            this.drop_action(window, cx);
                        }))),
                )
            })
            .child(if !self.p.chosen.is_empty() {
                self.chosen_bar(cx)
            } else if chat.can_write && !chat.outside {
                let field = Textarea::new(&self.compose).into_any_element();
                let empty = self.compose.read(cx).value().trim().is_empty();
                div().capture_action(cx.listener(Self::paste)).child(self.composer(field, empty, cx)).children(self.keyboard(cx))
            } else {
                self.bottom_button(&chat, cx)
            })
            .into_any_element()
    }

    fn message(&mut self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some((chat, conv)) = self.open.and_then(|id| Some((self.chats.iter().find(|c| c.id == id)?, self.convs.get(&id)?))) else {
            return div().into_any_element();
        };
        let Some(m) = conv.messages.get(ix) else { return div().into_any_element() };
        let group = album(&conv.messages, ix);
        if ix != group.start {
            return div().into_any_element(); // drawn together with the first one
        }
        let group = &conv.messages[group];
        // The caption may belong to any picture of the album.
        let words = group.iter().find(|m| !m.text.is_empty()).unwrap_or(m);
        let before = ix.checked_sub(1).map(|i| &conv.messages[i]);
        let day = before.is_none_or(|b| day_of(b.date) != day_of(m.date)).then(|| long_date(m.date));
        let first = day.is_some() || before.is_none_or(|b| b.sender_id != m.sender_id || b.out != m.out || b.service || m.date - b.date > 600);
        let news = self.p.news == Some(m.id);
        let head = |d: Div| {
            let d = if news {
                d.child(div().w_full().my_2().py_1().flex().justify_center().bg(rgb(SIDE)).text_xs().text_color(rgb(BLUE)).child("Новые сообщения"))
            } else {
                d
            };
            d.when_some(day, |d, text| {
                d.child(div().w_full().py_3().flex().justify_center().child(pill(text)))
            })
        };
        if m.service {
            return head(div().w_full()).child(div().w_full().py_1().flex().justify_center().child(pill(m.text.clone()))).into_any_element();
        }
        let sender = (first && !m.out && chat.kind == Kind::Group).then(|| m.sender.clone()).flatten();
        let reply = m.reply_to.map(|id| (id, conv.messages.iter().find(|x| x.id == id).map_or("Сообщение выше".to_string(), |x| x.preview())));
        let state = match (&m.sending, m.out && !chat.me && chat.kind != Kind::Channel) {
            (Sending::Pending, _) => " · отправляю",
            (Sending::Failed, _) => " · не ушло",
            (_, true) if m.id <= chat.read_out => " ✓✓",
            (_, true) => " ✓",
            _ => "",
        };
        let time = Local.timestamp_opt(m.date, 0).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default();
        let views = m.views.map(|n| format!("{} просм. · ", short_count(n))).unwrap_or_default();
        let foot = format!("{views}{}{time}{state}", if m.edited { "изменено " } else { "" });
        let (id, text, media) = (m.id, words.text.clone(), m.media.clone());
        let shots: Vec<_> = group.iter().map(|m| (m.photo.clone(), m.file.clone())).collect();
        // In an album they belong to one of the pictures.
        let liked = group.iter().find(|m| !m.reactions.is_empty()).map_or((m.id, vec![]), |m| (m.id, m.reactions.clone()));
        let group_ids = group.iter().map(|m| m.id).collect();
        let whole = m.preview();
        let origin = m.forwarded.as_ref().map(|o| if o.name.is_empty() { "Переслано".to_string() } else { format!("Переслано от {}", o.name) });
        let own_text = m.file.as_ref().is_none_or(|f| !matches!(f.kind, FileKind::Sticker | FileKind::Round));
        let editable = (m.out && m.id > 0 && m.forwarded.is_none() && !words.text.is_empty() && own_text && m.poll.is_none()).then_some(words.id);
        let failed = m.sending == Sending::Failed;
        let (out, person) = (m.out, PEOPLE[m.sender_id.unsigned_abs() as usize % PEOPLE.len()]);
        let (poll, card, keys) = (m.poll.clone(), words.card.clone(), m.buttons.clone());
        let big = card.is_none() && shots.iter().all(|(p, f)| p.is_none() && f.is_none()) && words.styles.is_empty() && only_emoji(&text);
        let body = (!text.is_empty()).then(|| rich_text(id, &text, &words.styles, cx.weak_entity()));
        let link = chat.username.as_ref().filter(|_| own_numbers(chat.id) && id > 0).map(|name| format!("https://t.me/{name}/{id}"));
        let pinned = self.p.pins.iter().any(|p| p.id == id);
        // In groups there is a face next to the last words of each person.
        let face = (chat.kind == Kind::Group && !m.out).then(|| {
            first.then(|| self.face(m.sender_id, m.sender.as_deref().unwrap_or("")))
        });
        let who = m.sender_id;

        let bare = matches!(shots.as_slice(), [(_, Some(f))] if matches!(f.kind, FileKind::Sticker | FileKind::Round));
        let picture = match shots.as_slice() {
            [(Some(p), _)] => {
                let scale = (PHOTO / p.w.max(1) as f32).min(PHOTO / p.h.max(1) as f32).min(1.);
                Some(self.picture(p, p.w as f32 * scale, p.h as f32 * scale, cx).into_any_element())
            }
            [(None, Some(f))] => Some(match f.kind {
                FileKind::Sticker => self.sticker(f, 180., window, cx).into_any_element(),
                FileKind::Round => self.moving(f, ROUND, ROUND, window, cx).into_any_element(),
                FileKind::Video | FileKind::Gif => {
                    let (w, h) = fit(f.w, f.h, PHOTO);
                    self.moving(f, w, h, window, cx).into_any_element()
                }
                _ => self.file_row(f, cx).into_any_element(),
            }),
            [_] | [] => None,
            many => {
                // Two in a row; with an odd number the first one takes the whole width.
                let mut grid = div().w(px(ALBUM)).flex().flex_wrap().gap(px(GAP));
                for (n, shot) in many.iter().enumerate() {
                    let wide = n == 0 && many.len() % 2 == 1;
                    let (w, h) = if wide { (ALBUM, ALBUM * 0.66) } else { ((ALBUM - GAP) / 2., (ALBUM - GAP) / 2.) };
                    grid = match shot {
                        (Some(p), _) => grid.child(self.picture(p, w, h, cx)),
                        (_, Some(f)) => grid.child(self.moving(f, w, h, window, cx)),
                        _ => grid,
                    };
                }
                Some(grid.into_any_element())
            }
        };
        let ids: Vec<i32> = group_ids;
        let (choosing, chosen) = (!self.p.chosen.is_empty(), self.p.chosen.contains(&id));
        let flash = self.p.flash == Some(id);
        let page = card.map(|c| self.page(id, &c, cx));
        let poll = poll.map(|p| self.poll(id, &p, cx));
        let keys = (!keys.is_empty()).then(|| self.keys(id, &keys, cx));
        let (tap, pick) = (ids.clone(), ids.clone());
        let has_picture = picture.is_some();
        let reactions = (!liked.1.is_empty()).then(|| self.reactions(liked.0, &liked.1, cx));
        let tops: Vec<String> = if id > 0 { self.x.tops.iter().take(12).cloned().collect() } else { vec![] };
        let this = cx.weak_entity();
        let bubble = div()
            .id(("message", id as u32 as u64))
            .max_w(px(560.))
            .min_w_0()
            .rounded_xl()
            .when(!bare, |d| d.px_3().py_2().bg(rgb(if out { MINE } else { BUBBLE })))
            .flex()
            .flex_col()
            .gap_1()
            .text_sm()
            .when_some(sender, |d, name| {
                d.child(
                    div()
                        .id("sender")
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(person))
                        .cursor_pointer()
                        .child(name)
                        .on_click(cx.listener(move |this, _, window, cx| this.follow(&Press::Chat(who), window, cx))),
                )
            })
            .when_some(origin, |d, text| d.child(div().text_xs().text_color(rgb(BLUE)).truncate().child(text)))
            .when_some(reply, |d, (to, text)| {
                let go = cx.listener(move |this, _, _, cx| this.jump(to, cx));
                d.child(div().id("reply").cursor_pointer().on_click(go).pl_2().border_l_2().border_color(rgb(BLUE)).text_color(rgb(DIM)).truncate().child(text))
            })
            .children(picture)
            .when_some(media.filter(|_| !has_picture && poll.is_none() && page.is_none()), |d, label| d.child(div().text_color(rgb(BLUE)).child(label)))
            .children(body.map(|b| div().when(big, |d| d.text_size(px(40.)).line_height(px(48.))).child(b)))
            .children(poll)
            .children(page)
            .children(keys)
            .children(reactions)
            .child(div().text_xs().text_color(rgb(if failed { RED } else { DIM })).flex().justify_end().child(foot))
            .context_menu(move |menu, _, _| {
                let (me, this, text) = (this.clone(), this.clone(), text.clone());
                let menu = if tops.is_empty() {
                    menu
                } else {
                    let (this, tops) = (this.clone(), tops.clone());
                    menu.item(PopupMenuItem::element(move |_, _| {
                        div().w(px(216.)).py_1().flex().flex_wrap().children(tops.iter().map(|e| {
                            let (this, emoji) = (this.clone(), e.clone());
                            div()
                                .id(SharedString::from(e.clone()))
                                .size(px(36.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(20.))
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(MINE)))
                                .child(colored(e))
                                .on_click(move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| this.react(liked.0, emoji.clone(), cx));
                                })
                        }))
                    }))
                    .separator()
                };
                let menu = menu.item(PopupMenuItem::new("Ответить").on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.reply = (id > 0).then_some(id);
                        this.compose.update(cx, |s, cx| s.focus(window, cx));
                        cx.notify();
                    });
                }));
                let menu = if text.is_empty() {
                    menu
                } else {
                    let text = text.clone();
                    menu.item(PopupMenuItem::new("Скопировать").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))))
                };
                if id < 0 {
                    return menu;
                }
                let (this, that, last) = (me.clone(), me.clone(), me.clone());
                let (some, whole) = (ids.clone(), whole.clone());
                let menu = menu.item(PopupMenuItem::new("Переслать").on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.start_forward(some.clone(), whole.clone(), window, cx));
                }));
                let menu = match editable {
                    Some(id) => menu.item(PopupMenuItem::new("Изменить").on_click(move |_, window, cx| {
                        let _ = that.update(cx, |this, cx| this.start_edit(id, text.clone(), window, cx));
                    })),
                    None => menu,
                };
                let (pins, choose) = (last.clone(), last.clone());
                let chosen = pick.clone();
                let menu = match link.clone() {
                    Some(link) => menu.item(PopupMenuItem::new("Скопировать ссылку").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(link.clone())))),
                    None => menu,
                };
                let menu = menu
                    .item(PopupMenuItem::new(if pinned { "Открепить" } else { "Закрепить" }).on_click(move |_, _, cx| {
                        let _ = pins.update(cx, |this, _| {
                            if let Some(chat) = this.open {
                                this.cmd(Cmd::Pin { chat, id, on: !pinned });
                            }
                        });
                    }))
                    .item(PopupMenuItem::new("Выбрать").on_click(move |_, _, cx| {
                        let _ = choose.update(cx, |this, cx| this.choose(&chosen, cx));
                    }));
                let ids = ids.clone();
                menu.separator().item(PopupMenuItem::new("Удалить").on_click(move |_, _, cx| {
                    let _ = last.update(cx, |this, cx| {
                        this.x.deleting = Some(ids.clone());
                        cx.notify();
                    });
                }))
            });
        head(div().w_full())
            .child(
                div()
                    .id(("line", id as u32 as u64))
                    .relative()
                    .w_full()
                    .px_4()
                    .pt(px(if first { 8. } else { 2. }))
                    .flex()
                    .gap_2()
                    .when(flash || chosen, |d| d.bg(rgba(0x8fb8ff22)))
                    .when(choosing, |d| d.child(div().pt_2().child(icon(if chosen { "circle-check" } else { "circle" }, 18., if chosen { BLUE } else { DIM }))))
                    .when(out, |d| d.child(div().flex_1()))
                    .when_some(face, |d, face| {
                        d.child(div().w(px(32.)).flex_none().when_some(face, |d, c| d.child(avatar(&c, 32.))))
                    })
                    .child(bubble)
                    // While messages are being chosen a click anywhere on the line chooses it.
                    .when(choosing, |d| d.child(div().id("choose").absolute().inset_0().occlude().cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.choose(&tap, cx))))),
            )
            .into_any_element()
    }

    pub fn picture(&mut self, photo: &Photo, w: f32, h: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let path = self.store.photo(photo.id);
        let ready = path.exists();
        if !ready && self.auth == Auth::Ready && self.asked.insert(photo.id) {
            self.cmd(Cmd::Photo(photo.id));
        }
        let frame = div().id(("photo", photo.id as u64)).w(px(w)).h(px(h)).flex_none().rounded_md().overflow_hidden().bg(rgb(HOVER));
        if !ready {
            return frame;
        }
        let shown = path.clone();
        frame.cursor_pointer().child(img(path).size_full().rounded_md().object_fit(ObjectFit::Cover)).on_click(cx.listener(
            move |this, _, _, cx| {
                this.x.viewer = Some(shown.clone());
                cx.notify();
            },
        ))
    }

    fn sign_in_screen(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (title, text) = match &self.auth {
            Auth::Connecting => ("Strizh", "Соединяюсь с Telegram"),
            Auth::NoKeys => ("Нужны ключи", "Создай приложение на my.telegram.org и запиши api_id и api_hash в файл keys.json. Как это сделать, написано в README."),
            Auth::Phone => ("Вход", "Номер телефона с кодом страны"),
            Auth::Code => ("Код", "Telegram прислал код в чат «Telegram» на другом устройстве"),
            Auth::Password(_) => ("Пароль", "Включена двухэтапная проверка. Введи облачный пароль"),
            Auth::Ready => ("", ""),
        };
        let form = matches!(self.auth, Auth::Phone | Auth::Code | Auth::Password(_));
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(340.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(title))
                    .child(div().text_sm().text_color(rgb(DIM)).child(text))
                    .when(form, |d| {
                        d.child(Input::new(&self.login)).child(
                            Button::new("next")
                                .primary()
                                .label(if self.busy { "Проверяю" } else { "Дальше" })
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for Strizh {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::first_frame(window);
        // Saved chats are shown at once, before the connection is ready.
        let unread = self.chats.iter().filter(|c| !c.muted).map(|c| c.unread).sum();
        if self.badge != unread {
            self.badge = unread;
            self.notifier.badge(unread);
        }
        let ready = self.auth == Auth::Ready || (self.auth == Auth::Connecting && !self.chats.is_empty());
        div()
            .size_full()
            .relative()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.search.update(cx, |s, cx| s.focus(window, cx))))
            .map(|d| {
                if ready {
                    let side = self.sidebar(cx);
                    let open = self.side.and_then(|id| self.chat(id)).cloned();
                    // In a narrow window the profile lies over the conversation.
                    let over = window.viewport_size().width < px(1000.);
                    let profile = open.map(|c| self.profile(&c, window, cx).into_any_element());
                    let profile = profile.map(|p| if over { div().absolute().top_0().right_0().h_full().occlude().child(p) } else { div().flex_none().h_full().child(p) });
                    d.flex().child(side).child(div().flex_1().min_w_0().h_full().child(self.conversation(cx))).children(profile)
                } else {
                    d.child(self.sign_in_screen(cx))
                }
            })
            .when(self.x.picking, |d| d.child(self.picker(cx)))
            .when_some(self.x.deleting.clone(), |d, ids| d.child(self.confirm_delete(ids, cx)))
            .when_some(self.x.viewer.clone(), |d, path| d.child(self.viewer(path, cx)))
            .children(self.editor(cx))
            .children(self.story(window, cx))
            .when_some(self.p.ask.clone(), |d, ask| d.child(self.question(ask, cx)))
            .when_some(self.p.answer.clone(), |d, text| {
                d.child(
                    div().absolute().top(px(66.)).left(px(if ready { 320. } else { 0. })).right_0().flex().justify_center().child(
                        div().max_w(px(460.)).px_4().py_2().rounded_lg().bg(rgb(BUBBLE)).border_1().border_color(rgb(LINE)).text_sm().child(text),
                    ),
                )
            })
            .when_some(self.error.clone(), |d, text| {
                d.child(
                    div().absolute().top(px(66.)).left(px(if ready { 320. } else { 0. })).right_0().flex().justify_center().child(
                        div().max_w(px(460.)).px_4().py_2().rounded_lg().bg(rgb(0x3b2a33)).border_1().border_color(rgb(0x6b4250)).text_sm().child(text),
                    ),
                )
            })
    }
}

// ----------------------------------------------------------------- helpers

#[cfg(feature = "tour")]
fn click(window: &mut Window, cx: &mut App, button: MouseButton, x: f32, y: f32) {
    let (position, modifiers) = (point(px(x), px(y)), Modifiers::default());
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }), cx);
    window.draw(cx).clear(cx);
    window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }), cx);
    window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
}

pub fn sort(chats: &mut [Chat]) {
    // A stable sort keeps the order of pinned chats that Telegram gave.
    chats.sort_by_key(|c| (!c.pinned, if c.pinned { 0 } else { -c.date() }));
}

fn preview(chat: &Chat, m: &Msg) -> String {
    let text = m.preview();
    match &m.sender {
        _ if m.service || chat.me => text,
        _ if m.out => format!("Ты: {text}"),
        Some(name) if chat.kind == Kind::Group => format!("{}: {text}", name.split(' ').next().unwrap_or(name)),
        _ => text,
    }
}

pub fn avatar(chat: &Chat, size: f32) -> Div {
    let color = PEOPLE[chat.id.unsigned_abs() as usize % PEOPLE.len()];
    let letters: String = chat.name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphabetic())).take(2).collect();
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(color))
        .text_color(rgb(BG))
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(size * 0.36))
        .map(|d| match &chat.avatar {
            Some(path) => d.child(img(path.clone()).size_full().rounded_full()),
            None => d.child(letters.to_uppercase()),
        })
}

fn pill(text: String) -> Div {
    div().px_3().py_0p5().rounded_full().bg(rgb(SIDE)).text_xs().text_color(rgb(DIM)).child(text)
}

/// Overlapping styles are cut into pieces that do not overlap, which is what the text element wants.
fn pieces(len: usize, styles: &[(usize, usize, Style)]) -> Vec<(Range<usize>, Vec<&Style>)> {
    let mut cuts: Vec<usize> = styles.iter().flat_map(|(a, b, _)| [*a, *b]).filter(|c| *c <= len).collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .filter_map(|w| {
            let over: Vec<_> = styles.iter().filter(|(a, b, _)| *a <= w[0] && *b >= w[1]).map(|(_, _, s)| s).collect();
            (!over.is_empty()).then(|| (w[0]..w[1], over))
        })
        .collect()
}

fn rich_text(id: i32, text: &str, styles: &[(usize, usize, Style)], window: WeakEntity<Strizh>) -> AnyElement {
    if styles.is_empty() {
        return div().child(text.to_string()).into_any_element();
    }
    let mut links: Vec<(Range<usize>, String)> = vec![];
    let highlights: Vec<_> = pieces(text.len(), styles)
        .into_iter()
        .map(|(range, over)| {
            let mut h = HighlightStyle::default();
            for style in over {
                match style {
                    Style::Bold => h.font_weight = Some(FontWeight::BOLD),
                    Style::Italic => h.font_style = Some(FontStyle::Italic),
                    Style::Code => {
                        h.color = Some(rgb(0xf0c987).into());
                        h.background_color = Some(rgba(0x00000040).into());
                    }
                    Style::Strike => h.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None }),
                    Style::Underline => h.underline = Some(UnderlineStyle { thickness: px(1.), ..Default::default() }),
                    Style::Link(url) => {
                        h.color = Some(rgb(BLUE).into());
                        links.push((range.clone(), url.clone()));
                    }
                }
            }
            (range, h)
        })
        .collect();
    let text = StyledText::new(text.to_string()).with_highlights(highlights);
    let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
    InteractiveText::new(("text", id as u32 as u64), text)
        .on_click(ranges, move |ix, w, cx| {
            let _ = window.update(cx, |this, cx| this.follow(&Press::Url(urls[ix].clone()), w, cx));
        })
        .into_any_element()
}

/// Only web pages are opened: a message must not be able to start another program.
pub fn web_link(url: &str) -> Option<String> {
    let low = url.to_lowercase();
    if low.starts_with("https://") || low.starts_with("http://") {
        return Some(url.into());
    }
    // Without a scheme a colon may only introduce a port.
    let host = low.split(['/', '?', '#']).next()?;
    match host.split_once(':') {
        Some((_, port)) if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) => None,
        _ => Some(format!("https://{url}")),
    }
}

fn day_of(date: i64) -> i32 {
    Local.timestamp_opt(date, 0).single().map_or(0, |d| d.num_days_from_ce())
}

const MONTHS: [&str; 12] =
    ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];

fn long_date(date: i64) -> String {
    let Some(d) = Local.timestamp_opt(date, 0).single() else { return String::new() };
    let now = Local::now();
    match now.num_days_from_ce() - d.num_days_from_ce() {
        0 => "Сегодня".into(),
        1 => "Вчера".into(),
        _ if d.year() == now.year() => format!("{} {}", d.day(), MONTHS[d.month0() as usize]),
        _ => format!("{} {} {}", d.day(), MONTHS[d.month0() as usize], d.year()),
    }
}

/// The day and the time, for statuses and lists of files.
pub fn when(date: i64) -> String {
    let time = Local.timestamp_opt(date, 0).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default();
    format!("{} в {time}", long_date(date).to_lowercase())
}

fn short_date(date: i64) -> String {
    let Some(d) = Local.timestamp_opt(date, 0).single() else { return String::new() };
    match Local::now().num_days_from_ce() - d.num_days_from_ce() {
        0 => d.format("%H:%M").to_string(),
        1..=6 => ["пн", "вт", "ср", "чт", "пт", "сб", "вс"][d.weekday().num_days_from_monday() as usize].into(),
        _ => d.format("%d.%m.%y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{pieces, sort, web_link};
    use crate::model::Style;

    #[test]
    fn overlapping_styles_are_cut() {
        let s = vec![(0, 10, Style::Bold), (5, 15, Style::Italic)];
        let p = pieces(20, &s);
        assert_eq!(p.iter().map(|(r, o)| (r.clone(), o.len())).collect::<Vec<_>>(), vec![(0..5, 1), (5..10, 2), (10..15, 1)]);
    }

    #[test]
    fn opens_only_web_links() {
        assert_eq!(web_link("example.com/a").as_deref(), Some("https://example.com/a"));
        assert_eq!(web_link("http://a.b:80").as_deref(), Some("http://a.b:80"));
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "smb://a.b/c", "mailto:a@b.c", "x-apple.systempreferences:a"] {
            assert_eq!(web_link(bad), None, "{bad}");
        }
    }

    #[test]
    fn pinned_first_then_new() {
        let mut c = crate::demo::chats(1_000_000);
        c.reverse();
        sort(&mut c);
        assert!(c[0].pinned && c[1].pinned && !c[2].pinned);
        assert!(c[2].date() >= c[3].date());
    }
}

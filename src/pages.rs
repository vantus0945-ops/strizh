//! Everything around the conversation: profiles, search, pinned messages, folders, stories, bots.

use crate::backend::{Change, Cmd};
use crate::extras::{fit, icon, round_button};
use crate::model::{Button as Key, *};
use crate::ui::*;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const GREEN: u32 = 0x7fd18b;
const SIDE_WIDTH: f32 = 320.;

/// What the window asks before doing something that is hard to undo.
#[derive(Clone)]
pub struct Ask {
    pub title: String,
    pub text: String,
    pub yes: &'static str,
    pub then: Then,
}

#[derive(Clone)]
pub enum Then {
    Change(i64, Change),
    Link(String),
    DropFolder(i32),
}

/// A folder or a new group being made.
pub struct Editor {
    pub folder: Folder,
    pub group: bool,
}

pub struct Search {
    pub hits: Vec<Msg>,
    pub at: usize,
    pub done: String,
}

pub struct Show {
    pub who: usize,
    pub item: usize,
    pub video: i64,
    pub since: Instant,
}

#[derive(Default)]
pub struct Pages {
    pub profile: Option<Profile>,
    /// `None` shows the members.
    pub tab: Option<Shared>,
    pub shared: Vec<Msg>,
    pub shared_end: bool,
    pub loading: bool,
    pub search: Option<Search>,
    pub pins: Vec<Msg>,
    pub pin_at: usize,
    pub typing: HashMap<i64, HashMap<String, (&'static str, Instant)>>,
    pub typed: Option<Instant>,
    pub chosen: BTreeSet<i32>,
    pub flash: Option<i32>,
    pub jump: Option<i32>,
    /// The first message that was new when the chat was opened.
    pub news: Option<i32>,
    pub ask: Option<Ask>,
    pub editor: Option<Editor>,
    pub votes: HashMap<i64, HashSet<Vec<u8>>>,
    pub answer: Option<String>,
    pub stories: Vec<Stories>,
    pub show: Option<Show>,
    pub hits: Vec<(i64, Msg)>,
    pub far: bool,
    /// Pictures of people who have no chat in the list.
    pub faces: HashMap<i64, PathBuf>,
    pub asked: RefCell<HashSet<i64>>,
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn online(seen: Seen) -> bool {
    matches!(seen, Seen::Online(until) if until > now())
}

pub fn seen_text(seen: Seen) -> String {
    match seen {
        Seen::Unknown => "был(а) давно".into(),
        Seen::Online(until) if until > now() => "в сети".into(),
        Seen::Online(at) | Seen::At(at) => match now() - at {
            n if n < 60 => "был(а) только что".into(),
            n if n < 3600 => format!("был(а) {} мин. назад", n / 60),
            _ => format!("был(а) {}", when(at)),
        },
        Seen::Recently => "был(а) недавно".into(),
        Seen::Week => "был(а) на этой неделе".into(),
        Seen::Month => "был(а) в этом месяце".into(),
    }
}

/// 1 участник, 2 участника, 5 участников.
pub fn plural(n: i32, one: &str, few: &str, many: &str) -> String {
    let word = match (n % 10, n % 100) {
        (_, 11..=14) => many,
        (1, _) => one,
        (2..=4, _) => few,
        _ => many,
    };
    format!("{n} {word}")
}

pub fn short_count(n: i32) -> String {
    match n {
        ..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.1}K", n as f32 / 1000.).replace(".0K", "K"),
        _ => format!("{:.1}M", n as f32 / 1e6).replace(".0M", "M"),
    }
}

/// A link to a chat or to a message in it: these open here and not in the browser.
pub fn inner_link(url: &str) -> Option<(String, Option<i32>)> {
    let rest = url.trim_start_matches("https://").trim_start_matches("http://").strip_prefix("t.me/")?;
    if rest.contains(['?', '#']) {
        return None; // these ask a bot for something, the official app knows how
    }
    let mut parts = rest.trim_end_matches('/').split('/');
    let name = parts.next()?;
    let good = name.len() >= 4 && name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let service = ["addstickers", "addemoji", "addlist", "joinchat", "share", "proxy", "socks", "login", "invoice", "setlanguage", "confirmphone"];
    if !good || service.contains(&name) {
        return None;
    }
    match (parts.next(), parts.next()) {
        (None, _) => Some((name.into(), None)),
        (Some(id), None) => Some((name.into(), Some(id.parse().ok()?))),
        _ => None,
    }
}

/// Up to three emoji without words are shown large.
pub fn only_emoji(text: &str) -> bool {
    let (mut rest, mut n) = (text.trim(), 0);
    while !rest.is_empty() {
        let ends = rest.char_indices().map(|(i, c)| i + c.len_utf8()).take(12);
        let Some(end) = ends.filter(|e| emojis::get(&rest[..*e]).is_some()).last() else { return false };
        rest = rest[end..].trim_start();
        n += 1;
    }
    (1..=3).contains(&n)
}

impl Strizh {
    pub fn chat(&self, id: i64) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == id)
    }

    /// Somebody to draw: from the list of chats, or only a name and a picture.
    pub fn face(&self, id: i64, name: &str) -> Chat {
        if let Some(c) = self.chat(id) {
            return c.clone();
        }
        let mut c = crate::demo::nobody(id, name);
        c.avatar = self.p.faces.get(&id).cloned();
        if id != 0 && c.avatar.is_none() && self.p.asked.borrow_mut().insert(id) {
            self.cmd(Cmd::Avatar(id));
        }
        c
    }

    // -------------------------------------------------------------- links

    pub fn follow(&mut self, press: &Press, window: &mut Window, cx: &mut Context<Self>) {
        match press {
            Press::Url(url) => {
                if let Some((name, id)) = inner_link(url) {
                    self.cmd(Cmd::Go(name, id));
                } else if let Some(url) = web_link(url) {
                    cx.open_url(&url);
                }
            }
            Press::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                self.tell("Скопировано".into(), cx);
            }
            Press::Chat(id) => match self.chat(*id).cloned() {
                Some(chat) => self.open_chat(chat, window, cx),
                None => self.fail("Этого чата нет в списке. Найди человека через поиск".into(), cx),
            },
            Press::Data(_) => {}
            Press::Other => self.fail("Эта кнопка работает только в обычном Telegram".into(), cx),
        }
    }

    pub fn press(&mut self, id: i32, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.open else { return };
        match &key.press {
            Press::Data(data) => self.cmd(Cmd::Press { chat, id, data: data.clone() }),
            // The name on the button may say anything, so the real address is shown first.
            Press::Url(url) if inner_link(url).is_none() => {
                self.p.ask = Some(Ask { title: "Открыть ссылку?".into(), text: url.clone(), yes: "Открыть", then: Then::Link(url.clone()) });
            }
            other => self.follow(&other.clone(), window, cx),
        }
        cx.notify();
    }

    /// A short line at the bottom that is not an error.
    pub fn tell(&mut self, text: String, cx: &mut Context<Self>) {
        self.p.answer = Some(text.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                if this.p.answer.as_ref() == Some(&text) {
                    this.p.answer = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ------------------------------------------------------------- statuses

    pub fn typing(&mut self, chat: i64, who: String, what: &'static str, cx: &mut Context<Self>) {
        let all = self.p.typing.entry(chat).or_default();
        if what.is_empty() {
            all.remove(&who);
            return;
        }
        all.insert(who, (what, Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(6100)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub fn typing_text(&self, chat: &Chat) -> Option<String> {
        let all = self.p.typing.get(&chat.id)?;
        let fresh: Vec<_> = all.iter().filter(|(_, (_, at))| at.elapsed() < Duration::from_secs(6)).collect();
        match fresh.as_slice() {
            [] => None,
            [(who, (what, _))] if chat.kind == Kind::Group && !who.is_empty() => Some(format!("{who} {what}…")),
            [(_, (what, _))] => Some(format!("{what}…")),
            many => Some(format!("пишут {}…", many.len())),
        }
    }

    pub fn status(&self, chat: &Chat) -> (String, u32) {
        if let Some(text) = self.typing_text(chat) {
            return (text, BLUE);
        }
        let count = self.p.profile.as_ref().filter(|p| p.chat == chat.id).and_then(|p| p.count);
        match chat.kind {
            _ if chat.me => ("заметки для себя".into(), DIM),
            Kind::User => (seen_text(chat.seen), if online(chat.seen) { BLUE } else { DIM }),
            Kind::Bot => ("бот".into(), DIM),
            Kind::Group => {
                let here = self.p.profile.as_ref().filter(|p| p.chat == chat.id).and_then(|p| p.online).filter(|n| *n > 1);
                let here = here.map(|n| format!(", {n} в сети")).unwrap_or_default();
                (count.map_or("группа".into(), |n| plural(n, "участник", "участника", "участников") + &here), DIM)
            }
            Kind::Channel => (count.map_or("канал".into(), |n| plural(n, "подписчик", "подписчика", "подписчиков")), DIM),
        }
    }

    /// Tells the other side, but not more often than once in five seconds.
    pub fn typed(&mut self) {
        let Some(chat) = self.open.and_then(|id| self.chat(id)).filter(|c| !c.me && matches!(c.kind, Kind::User | Kind::Group)) else { return };
        let id = chat.id;
        if self.x.editing.is_none() && self.p.typed.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.p.typed = Some(Instant::now());
            self.cmd(Cmd::Typing(id));
        }
    }

    /// Keeps the unsent text of the open chat, here and on the other devices.
    pub fn keep_draft(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open.filter(|_| self.x.editing.is_none()) else { return };
        let text = self.compose.read(cx).value().trim().to_string();
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == id && c.can_write)
            && c.draft != text
        {
            c.draft = text.clone();
            self.dirty = true;
            self.cmd(Cmd::Draft { chat: id, text });
        }
    }

    // ------------------------------------------------------- moving around

    /// Shows a message: scrolls to it or asks Telegram for that part of the chat.
    pub fn jump(&mut self, id: i32, cx: &mut Context<Self>) {
        let Some(chat) = self.open else { return };
        let Some(conv) = self.convs.get_mut(&chat) else { return };
        match conv.messages.iter().position(|m| m.id == id) {
            Some(ix) => {
                let ix = album(&conv.messages, ix).start;
                self.list.scroll_to(ListOffset { item_ix: ix.saturating_sub(2), offset_in_item: px(0.) });
                self.p.flash = Some(conv.messages[ix].id);
                self.p.far = ix + 8 < conv.messages.len() || !conv.tail;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(1600)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.p.flash = None;
                        cx.notify();
                    });
                })
                .detach();
            }
            None if !conv.loading || !conv.fresh => {
                conv.loading = true;
                self.p.jump = Some(id);
                self.cmd(Cmd::Around(chat, id));
            }
            None => {}
        }
        cx.notify();
    }

    pub fn to_end(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = self.open else { return };
        if let Some(conv) = self.convs.get_mut(&chat)
            && !conv.tail
            && !conv.loading
        {
            (conv.loading, conv.tail) = (true, true);
            self.cmd(Cmd::Open(chat));
        }
        self.list.scroll_to_end();
        self.p.far = false;
        cx.notify();
    }

    pub fn start_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.p.search = Some(Search { hits: vec![], at: 0, done: String::new() });
        self.look.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn search_step(&mut self, back: bool, cx: &mut Context<Self>) {
        let text = self.look.read(cx).value().trim().to_string();
        let Some(chat) = self.open else { return };
        let Some(s) = &mut self.p.search else { return };
        if text.is_empty() {
            return;
        }
        if s.done != text {
            s.done = text.clone();
            s.hits.clear();
            return self.cmd(Cmd::Find { chat, text });
        }
        if s.hits.is_empty() {
            return;
        }
        s.at = if back { (s.at + s.hits.len() - 1) % s.hits.len() } else { (s.at + 1) % s.hits.len() };
        let id = s.hits[s.at].id;
        self.jump(id, cx);
    }

    pub fn search_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let s = self.p.search.as_ref()?;
        let text = match (s.done.is_empty(), s.hits.len()) {
            (true, _) => "Enter, чтобы найти".to_string(),
            (_, 0) => "Ничего не нашлось".into(),
            (_, n) => format!("{} из {n}", s.at + 1),
        };
        Some(
            div()
                .flex_none()
                .px_4()
                .py_2()
                .flex()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(rgb(LINE))
                .child(div().flex_1().child(Input::new(&self.look)))
                .child(div().text_xs().text_color(rgb(DIM)).child(text))
                .child(round_button("hit-up", "chevron-up").on_click(cx.listener(|this, _, _, cx| this.search_step(false, cx))))
                .child(round_button("hit-down", "chevron-down").on_click(cx.listener(|this, _, _, cx| this.search_step(true, cx))))
                .child(round_button("hit-close", "x").on_click(cx.listener(|this, _, _, cx| {
                    this.p.search = None;
                    cx.notify();
                }))),
        )
    }

    pub fn pin_bar(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let n = self.p.pins.len();
        let m = self.p.pins.get(self.p.pin_at % n.max(1))?;
        let id = m.id;
        let title = if n > 1 { format!("Закреплено {} из {n}", n - self.p.pin_at % n) } else { "Закреплённое сообщение".into() };
        Some(
            div()
                .id("pins")
                .flex_none()
                .px_4()
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .border_b_1()
                .border_color(rgb(LINE))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .child(icon("pin", 16., BLUE))
                .child(
                    div()
                        .min_w_0()
                        .child(div().text_xs().text_color(rgb(BLUE)).child(title))
                        .child(div().text_sm().truncate().child(m.preview())),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jump(id, cx);
                    this.p.pin_at += 1;
                })),
        )
    }

    // -------------------------------------------------------- many at once

    pub fn choose(&mut self, ids: &[i32], cx: &mut Context<Self>) {
        let all = ids.iter().all(|id| self.p.chosen.contains(id));
        for id in ids.iter().filter(|id| **id > 0) {
            if all { self.p.chosen.remove(id) } else { self.p.chosen.insert(*id) };
        }
        cx.notify();
    }

    pub fn chosen_bar(&self, cx: &mut Context<Self>) -> Div {
        let ids: Vec<i32> = self.p.chosen.iter().copied().collect();
        let (some, all) = (ids.clone(), ids.clone());
        let label = plural(ids.len() as i32, "сообщение", "сообщения", "сообщений");
        div()
            .p_3()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .child(div().flex_1().child(format!("Выбрано: {label}")))
            .child(Button::new("many-copy").ghost().label("Скопировать").on_click(cx.listener(move |this, _, _, cx| {
                let Some(chat) = this.open else { return };
                let lines: Vec<String> = this.p.chosen.iter().filter_map(|id| this.find(chat, *id)).map(|m| m.text).filter(|t| !t.is_empty()).collect();
                cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n\n")));
                this.p.chosen.clear();
                this.tell("Скопировано".into(), cx);
            })))
            .child(Button::new("many-forward").primary().label("Переслать").on_click(cx.listener(move |this, _, window, cx| {
                this.p.chosen.clear();
                this.start_forward(some.clone(), label.clone(), window, cx);
            })))
            .child(Button::new("many-delete").ghost().label("Удалить").on_click(cx.listener(move |this, _, _, cx| {
                this.p.chosen.clear();
                this.x.deleting = Some(all.clone());
                cx.notify();
            })))
            .child(Button::new("many-none").ghost().label("Отмена").on_click(cx.listener(|this, _, _, cx| {
                this.p.chosen.clear();
                cx.notify();
            })))
    }

    // ------------------------------------------------------- chats as a whole

    pub fn ask_leave(&self, chat: &Chat) -> Ask {
        let (title, text, yes) = match chat.kind {
            Kind::User | Kind::Bot => ("Удалить чат", "Переписка пропадёт у тебя на всех устройствах. У собеседника она останется.", "Удалить чат"),
            Kind::Group => ("Выйти из группы", "Чат пропадёт из списка. Чтобы вернуться, может понадобиться приглашение.", "Выйти"),
            Kind::Channel => ("Отписаться от канала", "Канал пропадёт из списка.", "Отписаться"),
        };
        Ask { title: format!("{title} «{}»?", chat.name), text: text.into(), yes, then: Then::Change(chat.id, Change::Leave) }
    }

    pub fn chat_menu(&self, chat: &Chat, cx: &mut Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (this, chat, ask) = (cx.weak_entity(), chat.clone(), self.ask_leave(chat));
        move |menu, _, _| {
            let id = chat.id;
            let unread = chat.unread > 0 || chat.marked;
            let mut menu = menu;
            for (label, what) in [
                (if chat.pinned { "Открепить" } else { "Закрепить" }, Change::Pin(!chat.pinned)),
                (if unread { "Пометить прочитанным" } else { "Пометить непрочитанным" }, Change::Unread(!unread)),
                (if chat.muted { "Включить звук" } else { "Выключить звук" }, Change::Mute(!chat.muted)),
                (if chat.archived { "Вернуть из архива" } else { "В архив" }, Change::Archive(!chat.archived)),
            ] {
                let this = this.clone();
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.change(id, what, cx));
                }));
            }
            let (this, ask) = (this.clone(), ask.clone());
            menu.separator().item(PopupMenuItem::new(ask.yes).on_click(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.p.ask = Some(ask.clone());
                    cx.notify();
                });
            }))
        }
    }

    pub fn change(&mut self, chat: i64, what: Change, cx: &mut Context<Self>) {
        if what == Change::Unread(false) {
            if let Some(c) = self.chats.iter_mut().find(|c| c.id == chat) {
                c.unread = 0;
            }
            self.cmd(Cmd::Read(chat));
        }
        self.cmd(Cmd::Change(chat, what));
        cx.notify();
    }

    pub fn question(&self, ask: Ask, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let then = ask.then.clone();
        let card = self
            .card("ask")
            .w(px(340.))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(ask.title))
            .child(div().pb_2().text_sm().text_color(rgb(DIM)).child(ask.text))
            .child(Button::new("ask-yes").primary().label(ask.yes).on_click(cx.listener(move |this, _, _, cx| {
                this.p.ask = None;
                match then.clone() {
                    Then::Change(chat, what) => this.change(chat, what, cx),
                    Then::DropFolder(id) => this.cmd(Cmd::DropFolder(id)),
                    Then::Link(url) => {
                        if let Some(url) = web_link(&url) {
                            cx.open_url(&url);
                        }
                    }
                }
                cx.notify();
            })))
            .child(Button::new("ask-no").ghost().label("Отмена").on_click(cx.listener(|this, _, _, cx| {
                this.p.ask = None;
                cx.notify();
            })));
        self.shade(card)
    }

    // ------------------------------------------------------ folders and groups

    pub fn edit_folder(&mut self, folder: Folder, group: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |s, cx| {
            s.set_placeholder(if group { "Название группы" } else { "Название папки" }, window, cx);
            s.set_value(folder.name.clone(), window, cx);
            s.focus(window, cx);
        });
        self.pick.update(cx, |s, cx| s.set_value("", window, cx));
        self.p.editor = Some(Editor { folder, group });
        cx.notify();
    }

    fn save_editor(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        let Some(e) = &self.p.editor else { return };
        let f = &e.folder;
        let kinds = f.contacts || f.strangers || f.groups || f.channels || f.bots;
        let problem = match () {
            _ if name.is_empty() => Some("Напиши название"),
            _ if !e.group && name.encode_utf16().count() > 12 => Some("Название папки длиннее 12 знаков"),
            _ if e.group && f.include.is_empty() => Some("Выбери хотя бы одного человека"),
            _ if !e.group && !kinds && f.include.is_empty() && f.pinned.is_empty() => Some("Выбери хотя бы один чат"),
            _ => None,
        };
        if let Some(text) = problem {
            return self.fail(text.into(), cx);
        }
        let e = self.p.editor.take().unwrap();
        self.cmd(if e.group {
            Cmd::Group { title: name, people: e.folder.include }
        } else {
            Cmd::Folder(Folder { name, ..e.folder })
        });
        cx.notify();
    }

    pub fn editor(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let e = self.p.editor.as_ref()?;
        let (group, f) = (e.group, e.folder.clone());
        let query = self.pick.read(cx).value().trim().to_lowercase();
        let mut shown: Vec<Chat> = self
            .chats
            .iter()
            .filter(|c| if group { c.kind == Kind::User && !c.me } else { true })
            .filter(|c| query.is_empty() || c.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let has = |f: &Folder, c: &Chat| f.include.contains(&c.id) || f.pinned.contains(&c.id) || (c.me && f.include.contains(&0));
        shown.sort_by_key(|c| !has(&f, c));
        let title = match (group, f.id) {
            (true, _) => "Новая группа",
            (_, 0) => "Новая папка",
            _ => "Папка",
        };
        let kinds = [("Контакты", f.contacts), ("Не контакты", f.strangers), ("Группы", f.groups), ("Каналы", f.channels), ("Боты", f.bots)];
        let rows = uniform_list(
            "editor",
            shown.len(),
            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        let c = &shown[ix];
                        let (on, id) = (has(&f, c), if c.me { 0 } else { c.id });
                        div()
                            .id(("member", c.id as u64))
                            .h(px(48.))
                            .px_4()
                            .flex()
                            .items_center()
                            .gap_3()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(icon(if on { "circle-check" } else { "circle" }, 20., if on { BLUE } else { DIM }))
                            .child(avatar(c, 32.))
                            .child(div().min_w_0().truncate().text_sm().child(c.name.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(e) = &mut this.p.editor {
                                    if on {
                                        e.folder.include.retain(|i| *i != id);
                                        e.folder.pinned.retain(|i| *i != id);
                                    } else {
                                        e.folder.include.push(id);
                                    }
                                }
                                cx.notify();
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        );
        let card = self
            .card("editor-card")
            .w(px(400.))
            .h(px(560.))
            .flex()
            .flex_col()
            .child(div().px_4().pt_4().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().px_4().pt_3().child(Input::new(&self.name)))
            .when(!group, |d| {
                d.child(div().px_4().pt_3().flex().flex_wrap().gap_1().children(kinds.into_iter().enumerate().map(|(n, (label, on))| {
                    div()
                        .id(("kind", n))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .text_xs()
                        .cursor_pointer()
                        .bg(rgb(if on { BLUE } else { BUBBLE }))
                        .text_color(rgb(if on { BG } else { TEXT }))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(e) = &mut this.p.editor {
                                let f = &mut e.folder;
                                let flag = [&mut f.contacts, &mut f.strangers, &mut f.groups, &mut f.channels, &mut f.bots].into_iter().nth(n).unwrap();
                                *flag = !*flag;
                            }
                            cx.notify();
                        }))
                })))
            })
            .child(div().px_4().py_3().child(Input::new(&self.pick)))
            .child(rows.flex_1())
            .child(
                div()
                    .p_3()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("editor-no").ghost().label("Отмена").on_click(cx.listener(|this, _, _, cx| {
                        this.p.editor = None;
                        cx.notify();
                    })))
                    .child(Button::new("editor-yes").primary().label(if group { "Создать" } else { "Сохранить" }).on_click(cx.listener(|this, _, _, cx| this.save_editor(cx)))),
            );
        Some(self.shade(card))
    }

    pub fn folder_menu(&self, folder: &Folder, cx: &mut Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (this, folder) = (cx.weak_entity(), folder.clone());
        move |menu, _, _| {
            let (edit, drop, folder, id, name) = (this.clone(), this.clone(), folder.clone(), folder.id, folder.name.clone());
            menu.item(PopupMenuItem::new("Изменить папку").on_click(move |_, window, cx| {
                let _ = edit.update(cx, |this, cx| this.edit_folder(folder.clone(), false, window, cx));
            }))
            .item(PopupMenuItem::new("Удалить папку").on_click(move |_, _, cx| {
                let _ = drop.update(cx, |this, cx| {
                    this.p.ask = Some(Ask {
                        title: format!("Удалить папку «{name}»?"),
                        text: "Чаты из неё останутся на месте.".into(),
                        yes: "Удалить папку",
                        then: Then::DropFolder(id),
                    });
                    cx.notify();
                });
            }))
        }
    }

    // ------------------------------------------------------------- profile

    pub fn toggle_profile(&mut self, cx: &mut Context<Self>) {
        if self.side.take().is_none()
            && let Some(id) = self.open
        {
            self.side = Some(id);
            self.show_shared(Some(Shared::Media), cx);
            self.cmd(Cmd::Profile(id, true));
        }
        cx.notify();
    }

    pub fn show_shared(&mut self, tab: Option<Shared>, cx: &mut Context<Self>) {
        let Some(chat) = self.open else { return };
        self.p.tab = tab;
        self.p.shared.clear();
        self.p.shared_end = false;
        self.p.loading = false;
        if let Some(kind) = tab {
            self.p.loading = true;
            self.cmd(Cmd::Shared { chat, kind, before: 0 });
        }
        cx.notify();
    }

    fn field(&self, id: &'static str, name: &'static str, value: String, label: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let copy = value.clone();
        div()
            .id(id)
            .px_4()
            .py_2()
            .flex()
            .gap_3()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)))
            .child(div().pt_0p5().child(icon(name, 16., DIM)))
            .child(div().min_w_0().text_sm().child(value).child(div().text_xs().text_color(rgb(DIM)).child(label)))
            .on_click(cx.listener(move |this, _, window, cx| this.follow(&Press::Copy(copy.clone()), window, cx)))
    }

    pub fn profile(&mut self, chat: &Chat, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.p.profile.clone().filter(|p| p.chat == chat.id).unwrap_or(Profile { chat: chat.id, ..Default::default() });
        let (status, color) = self.status(chat);
        let username = if p.username.is_empty() { chat.username.clone().unwrap_or_default() } else { p.username.clone() };
        let action = |id: &'static str, name: &'static str, label: &'static str| {
            div()
                .id(id)
                .w(px(76.))
                .py_2()
                .rounded_lg()
                .bg(rgb(BUBBLE))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .text_xs()
                .child(icon(name, 18., BLUE))
                .child(label)
        };
        let (id, muted, blocked) = (chat.id, chat.muted, p.blocked);
        let mut tabs = vec![(Some(Shared::Media), "Медиа"), (Some(Shared::Files), "Файлы"), (Some(Shared::Links), "Ссылки"), (Some(Shared::Music), "Музыка"), (Some(Shared::Voices), "Голос")];
        if !p.people.is_empty() {
            tabs.insert(0, (None, "Люди"));
        }
        let ask = self.ask_leave(chat);
        let body = self.shared(&p, window, cx);
        div()
            .id("profile")
            .w(px(SIDE_WIDTH))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(SIDE))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(div().h(px(48.)).px_2().flex().items_center().justify_end().child(round_button("profile-close", "x").on_click(cx.listener(|this, _, _, cx| {
                this.side = None;
                cx.notify();
            }))))
            .child(
                div()
                    .px_4()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(avatar(chat, 96.))
                    .child(div().pt_2().max_w_full().text_center().font_weight(FontWeight::SEMIBOLD).child(chat.name.clone()))
                    .child(div().text_xs().text_color(rgb(color)).child(status)),
            )
            .child(
                div()
                    .pb_3()
                    .flex()
                    .justify_center()
                    .gap_2()
                    .child(
                        action("p-mute", if muted { "bell-off" } else { "bell" }, if muted { "Без звука" } else { "Со звуком" })
                            .on_click(cx.listener(move |this, _, _, cx| this.change(id, Change::Mute(!muted), cx))),
                    )
                    .child(action("p-find", "search", "Поиск").on_click(cx.listener(|this, _, window, cx| this.start_search(window, cx))))
                    .child(action("p-leave", if id > 0 { "trash" } else { "log-out" }, if id > 0 { "Удалить" } else { "Выйти" }).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.p.ask = Some(ask.clone());
                            cx.notify();
                        },
                    ))),
            )
            .when(!p.phone.is_empty(), |d| d.child(self.field("p-phone", "phone", p.phone.clone(), "телефон", cx)))
            .when(!username.is_empty(), |d| d.child(self.field("p-name", "at-sign", format!("@{username}"), "имя пользователя", cx)))
            .when(!p.birthday.is_empty(), |d| d.child(self.field("p-born", "cake", p.birthday.clone(), "день рождения", cx)))
            .when(!p.about.is_empty(), |d| d.child(self.field("p-about", "info", p.about.clone(), if id > 0 { "о себе" } else { "описание" }, cx)))
            .when(chat.kind == Kind::User && !chat.me, |d| {
                d.child(
                    div()
                        .id("p-block")
                        .px_4()
                        .py_2()
                        .flex()
                        .gap_3()
                        .text_sm()
                        .text_color(rgb(RED))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(icon("ban", 16., RED))
                        .child(if blocked { "Разблокировать" } else { "Заблокировать" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let then = Then::Change(id, Change::Block(!blocked));
                            this.p.ask = Some(if blocked {
                                Ask { title: "Разблокировать?".into(), text: "Этот человек снова сможет тебе писать.".into(), yes: "Разблокировать", then }
                            } else {
                                Ask { title: "Заблокировать?".into(), text: "Этот человек больше не сможет тебе писать.".into(), yes: "Заблокировать", then }
                            });
                            cx.notify();
                        })),
                )
            })
            .child(div().mt_2().border_t_1().border_color(rgb(LINE)).px_1().py_2().flex().justify_between().children(tabs.into_iter().map(|(tab, name)| {
                let on = self.p.tab == tab;
                div()
                    .id(name)
                    .px(px(6.))
                    .py_1()
                    .rounded_md()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(rgb(if on { BLUE } else { DIM }))
                    .when(on, |d| d.bg(rgb(HOVER)))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_shared(tab, cx)))
            })))
            .child(body)
    }

    fn shared(&mut self, p: &Profile, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let _ = window;
        let Some(tab) = self.p.tab else {
            return div()
                .children(p.people.iter().map(|one| {
                    let mut face = self.face(one.id, &one.name);
                    if face.seen == Seen::Unknown {
                        face.seen = one.seen;
                    }
                    let seen = face.seen;
                    let open = face.clone();
                    div()
                        .id(("person", one.id as u64))
                        .px_4()
                        .py_1p5()
                        .flex()
                        .items_center()
                        .gap_3()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(avatar(&face, 36.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().truncate().child(one.name.clone()))
                                .child(div().text_xs().text_color(rgb(if online(seen) { BLUE } else { DIM })).child(seen_text(seen))),
                        )
                        .child(div().text_xs().text_color(rgb(DIM)).child(one.role.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_chat(open.clone(), window, cx)))
                }))
                .into_any_element();
        };
        let items = self.p.shared.clone();
        if items.is_empty() {
            let text = if self.p.loading { "Загружаю" } else { "Тут пока пусто" };
            return div().p_4().text_sm().text_color(rgb(DIM)).child(text).into_any_element();
        }
        let last = items.last().map_or(0, |m| m.id);
        let more = (!self.p.shared_end).then(|| {
            Button::new("shared-more").ghost().label(if self.p.loading { "Загружаю" } else { "Показать ещё" }).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(chat) = this.open.filter(|_| !this.p.loading) {
                    this.p.loading = true;
                    this.cmd(Cmd::Shared { chat, kind: tab, before: last });
                    cx.notify();
                }
            }))
        });
        let list = if tab == Shared::Media {
            let side = (SIDE_WIDTH - 12.) / 3.;
            div().px_1().flex().flex_wrap().gap(px(2.)).children(items.iter().map(|m| {
                let id = m.id;
                match (&m.photo, &m.file) {
                    (Some(p), _) => self.picture(p, side, side, cx).into_any_element(),
                    (_, Some(f)) => {
                        let still = self.still(f);
                        div()
                            .id(("clip", id as u64))
                            .size(px(side))
                            .rounded_md()
                            .overflow_hidden()
                            .relative()
                            .bg(rgb(HOVER))
                            .cursor_pointer()
                            .when_some(still, |d, path| d.child(img(path).size_full().object_fit(ObjectFit::Cover)))
                            .child(div().absolute().inset_0().flex().items_center().justify_center().child(icon("play", 24., TEXT)))
                            .on_click(cx.listener(move |this, _, _, cx| this.jump(id, cx)))
                            .into_any_element()
                    }
                    _ => div().into_any_element(),
                }
            }))
        } else {
            div().px_4().flex().flex_col().gap_3().children(items.iter().map(|m| {
                let id = m.id;
                let row = match (&m.file, &m.card) {
                    (Some(f), _) if f.kind != FileKind::Round => self.file_row(f, cx).into_any_element(),
                    (_, Some(c)) if tab == Shared::Links => self.page(id, c, cx).into_any_element(),
                    _ => div()
                        .id(("shared", id as u64))
                        .text_sm()
                        .cursor_pointer()
                        .child(m.preview())
                        .on_click(cx.listener(move |this, _, _, cx| this.jump(id, cx)))
                        .into_any_element(),
                };
                div().child(row).child(
                    div()
                        .id(("shared-date", id as u64))
                        .text_xs()
                        .text_color(rgb(DIM))
                        .cursor_pointer()
                        .child(when(m.date))
                        .on_click(cx.listener(move |this, _, _, cx| this.jump(id, cx))),
                )
            }))
        };
        div().pb_4().child(list).children(more).into_any_element()
    }

    // ------------------------------------------------- inside of a message

    pub fn page(&self, id: i32, card: &Card, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = card.open.clone();
        div()
            .id(("card", id as u32 as u64))
            .pl_2()
            .border_l_2()
            .border_color(rgb(BLUE))
            .cursor_pointer()
            .text_sm()
            .child(div().text_xs().text_color(rgb(BLUE)).child(card.site.clone()))
            .when(!card.title.is_empty(), |d| d.child(div().font_weight(FontWeight::SEMIBOLD).child(card.title.clone())))
            .when(!card.text.is_empty(), |d| d.child(card.text.clone()))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.p.chosen.is_empty() {
                    this.follow(&open, window, cx);
                }
            }))
    }

    pub fn keys(&self, id: i32, rows: &[Vec<Key>], cx: &mut Context<Self>) -> Div {
        div().pt_1().flex().flex_col().gap_1().children(rows.iter().enumerate().map(|(r, row)| {
            div().flex().gap_1().children(row.iter().enumerate().map(|(n, key)| {
                let pressed = key.clone();
                div()
                    .id(("key", (r * 100 + n) as u64))
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .bg(rgba(0xffffff1c))
                    .hover(|s| s.bg(rgba(0xffffff30)))
                    .cursor_pointer()
                    .flex()
                    .justify_center()
                    .child(div().truncate().child(key.text.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| this.press(id, &pressed, window, cx)))
            }))
        }))
    }

    /// Buttons that a bot offers instead of typing.
    pub fn keyboard(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let conv = self.convs.get(&self.open?)?;
        let rows = conv.messages.iter().rev().filter(|m| !m.out).find_map(|m| m.keyboard.clone()).filter(|r| !r.is_empty())?;
        Some(div().id("keyboard").px_3().pb_3().max_h(px(190.)).overflow_y_scroll().flex().flex_col().gap_1().text_sm().children(rows.into_iter().enumerate().map(
            |(r, row)| {
                div().flex().gap_1().children(row.into_iter().enumerate().map(|(n, text)| {
                    let send = text.clone();
                    div()
                        .id(("reply-key", (r * 100 + n) as u64))
                        .flex_1()
                        .min_w_0()
                        .py_2()
                        .rounded_md()
                        .bg(rgb(BUBBLE))
                        .hover(|s| s.bg(rgb(HOVER)))
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .child(div().truncate().child(text))
                        .on_click(cx.listener(move |this, _, _, cx| this.send_text(send.clone(), cx)))
                }))
            },
        )))
    }

    pub fn poll(&self, id: i32, p: &Poll, cx: &mut Context<Self>) -> Div {
        let open = !p.voted() && !p.closed;
        let picked = self.p.votes.get(&p.id).cloned().unwrap_or_default();
        let kind = match (p.closed, p.quiz, p.public) {
            (true, ..) => "Опрос закончен",
            (_, true, _) => "Викторина",
            (_, _, true) => "Открытый опрос",
            _ => "Анонимный опрос",
        };
        let ready = !picked.is_empty();
        let (poll, many) = (p.id, p.many);
        div()
            .min_w(px(280.))
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(p.question.clone()))
            .child(div().text_xs().text_color(rgb(DIM)).child(kind))
            .children(p.answers.iter().enumerate().map(|(n, a)| {
                let part = a.votes as f32 / p.total.max(1) as f32;
                let option = a.option.clone();
                let mark = match (p.quiz && !open, a.right, a.mine) {
                    (true, true, _) => Some(("check", GREEN)),
                    (true, false, true) => Some(("x", RED)),
                    (false, _, true) => Some(("check", BLUE)),
                    _ => None,
                };
                let on = picked.contains(&a.option);
                div()
                    .id(("answer", n))
                    .when(open, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            if many {
                                let set = this.p.votes.entry(poll).or_default();
                                if !set.remove(&option) {
                                    set.insert(option.clone());
                                }
                            } else if let Some(chat) = this.open {
                                this.cmd(Cmd::Vote { chat, id, options: vec![option.clone()] });
                            }
                            cx.notify();
                        }))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if open {
                                icon(if on { "circle-check" } else { "circle" }, 16., if on { BLUE } else { DIM }).into_any_element()
                            } else {
                                div().w(px(38.)).flex_none().text_xs().child(format!("{}%", (part * 100.).round())).into_any_element()
                            })
                            .child(div().flex_1().min_w_0().child(a.text.clone()))
                            .when_some(mark, |d, (name, color)| d.child(icon(name, 14., color))),
                    )
                    .when(!open, |d| {
                        d.child(div().ml(px(46.)).mt_1().h(px(4.)).rounded_full().bg(rgba(0xffffff1c)).child(div().h_full().rounded_full().w(relative(part)).bg(rgb(BLUE))))
                    })
            }))
            .when(open && many, |d| {
                d.child(Button::new("vote").primary().label("Голосовать").on_click(cx.listener(move |this, _, _, cx| {
                    let options: Vec<_> = this.p.votes.remove(&poll).unwrap_or_default().into_iter().collect();
                    if let Some(chat) = this.open.filter(|_| ready && !options.is_empty()) {
                        this.cmd(Cmd::Vote { chat, id, options });
                    }
                    cx.notify();
                })))
            })
            .child(div().text_xs().text_color(rgb(DIM)).child(if p.total == 0 { "Голосов пока нет".into() } else { plural(p.total, "голос", "голоса", "голосов") }))
    }

    /// Instead of the text field, where writing is not possible.
    pub fn bottom_button(&self, chat: &Chat, cx: &mut Context<Self>) -> Div {
        let (id, muted) = (chat.id, chat.muted);
        let button = if chat.outside {
            Button::new("join").primary().label(if chat.kind == Kind::Channel { "Подписаться" } else { "Вступить" }).on_click(cx.listener(move |this, _, _, _| this.cmd(Cmd::Join(id))))
        } else {
            Button::new("sound")
                .ghost()
                .label(if muted { "Включить звук" } else { "Выключить звук" })
                .on_click(cx.listener(move |this, _, _, cx| this.change(id, Change::Mute(!muted), cx)))
        };
        div().p_3().flex().justify_center().child(button)
    }

    // ------------------------------------------------------------- stories

    pub fn stories_row(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.p.stories.is_empty() {
            return None;
        }
        let faces: Vec<_> = self
            .p
            .stories
            .iter()
            .map(|s| {
                let chat = self.face(s.chat, &s.name);
                (chat, s.name.clone(), s.items.iter().any(|m| m.id > s.read))
            })
            .collect();
        Some(div().id("stories").w_full().flex_none().px_3().pb_2().flex().gap_3().overflow_x_scroll().children(faces.into_iter().enumerate().map(
            |(n, (chat, name, fresh))| {
                div()
                    .id(("story", n))
                    .flex_none()
                    .w(px(54.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .child(div().p(px(2.)).rounded_full().border_2().border_color(rgb(if fresh { BLUE } else { 0x4a586c })).child(avatar(&chat, 42.)))
                    .child(div().w_full().text_center().truncate().text_xs().text_color(rgb(if fresh { TEXT } else { DIM })).child(name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let s = &this.p.stories[n];
                        let item = s.items.iter().position(|m| m.id > s.read).unwrap_or(0);
                        this.show_story(n, item, window, cx);
                    }))
            },
        )))
    }

    pub fn show_story(&mut self, who: usize, item: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_story(window, cx);
        let Some(s) = self.p.stories.get_mut(who) else { return };
        let Some(m) = s.items.get(item) else { return };
        let (chat, id, file) = (s.chat, m.id, m.file.clone());
        if id > s.read {
            s.read = id;
            self.cmd(Cmd::StorySeen { chat, id });
        }
        self.p.show = Some(Show { who, item, video: file.as_ref().map_or(0, |f| f.id), since: Instant::now() });
        match file {
            Some(f) => self.open_file(&f, window, cx), // the next one comes when the video ends
            None => cx
                .spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(6)).await;
                        let wait = this.update_in(cx, |this, window, cx| {
                            let same = this.p.show.as_ref().is_some_and(|s| (s.who, s.item) == (who, item) && s.since.elapsed() >= Duration::from_secs(6));
                            if same && this.active {
                                this.step_story(false, window, cx);
                            }
                            same && !this.active
                        });
                        if !wait.unwrap_or(false) {
                            break;
                        }
                    }
                })
                .detach(),
        }
        cx.notify();
    }

    pub fn close_story(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(show) = self.p.show.take() {
            self.x.wanted = None;
            self.stop_video(show.video, window, cx);
        }
        cx.notify();
    }

    pub fn step_story(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(show) = &self.p.show else { return };
        let (who, item) = (show.who, show.item);
        let next = match back {
            true if item > 0 => Some((who, item - 1)),
            true => who.checked_sub(1).map(|w| (w, 0)),
            false if item + 1 < self.p.stories[who].items.len() => Some((who, item + 1)),
            false => (who + 1 < self.p.stories.len()).then_some((who + 1, 0)),
        };
        match next {
            Some((who, item)) => self.show_story(who, item, window, cx),
            None => self.close_story(window, cx),
        }
    }

    pub fn story(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let show = self.p.show.as_ref()?;
        let item = show.item;
        let s = self.p.stories.get(show.who)?;
        let (name, count, m) = (s.name.clone(), s.items.len(), s.items.get(item)?.clone());
        let tall = (f32::from(window.viewport_size().height) - 150.).max(200.);
        let picture = match (&m.photo, &m.file) {
            (Some(p), _) => {
                let (w, h) = fit(p.w, p.h, tall);
                Some(self.picture(p, w, h, cx).into_any_element())
            }
            (_, Some(f)) => {
                let (w, h) = fit(f.w, f.h, tall);
                Some(self.moving(f, w, h, window, cx).into_any_element())
            }
            _ => None,
        };
        let arrow = |id: &'static str, name: &'static str| round_button(id, name).bg(rgba(0xffffff1c));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x0a0d12f4))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .w(px(360.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(div().flex_1().text_color(rgb(DIM)).child(when(m.date)))
                        .child(arrow("story-close", "x").on_click(cx.listener(|this, _, window, cx| this.close_story(window, cx)))),
                )
                .child(div().w(px(360.)).flex().gap_1().children((0..count).map(|n| div().flex_1().h(px(3.)).rounded_full().bg(rgb(if n <= item { BLUE } else { LINE })))))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(arrow("story-back", "chevron-left").on_click(cx.listener(|this, _, window, cx| this.step_story(true, window, cx))))
                        .children(picture)
                        .child(arrow("story-next", "chevron-right").on_click(cx.listener(|this, _, window, cx| this.step_story(false, window, cx)))),
                )
                .when(!m.text.is_empty(), |d| d.child(div().max_w(px(420.)).text_sm().text_center().line_clamp(3).child(m.text))),
        )
    }
}

/// Adds the menu of a chat to its row in the list.
pub fn with_menu(row: Stateful<Div>, menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static) -> AnyElement {
    row.context_menu(menu).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{inner_link, only_emoji, plural, short_count};

    #[test]
    fn links_to_chats_stay_inside() {
        assert_eq!(inner_link("https://t.me/strizh"), Some(("strizh".into(), None)));
        assert_eq!(inner_link("t.me/strizh/15"), Some(("strizh".into(), Some(15))));
        for other in ["https://t.me/+abcdef", "https://t.me/joinchat/abc", "https://t.me/c/1/2", "https://t.me/bot_name?start=1", "https://example.com/t.me/abcd", "https://t.me/strizh/a"] {
            assert_eq!(inner_link(other), None, "{other}");
        }
    }

    #[test]
    fn few_emoji_are_large() {
        for yes in ["🔥", "👍🏽 ❤️", "👨‍👩‍👧😂😂"] {
            assert!(only_emoji(yes), "{yes}");
        }
        for no in ["", "ok", "🔥 да", "😂😂😂😂", "1"] {
            assert!(!only_emoji(no), "{no}");
        }
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(plural(21, "голос", "голоса", "голосов"), "21 голос");
        assert_eq!(plural(12, "голос", "голоса", "голосов"), "12 голосов");
        assert_eq!(plural(3, "голос", "голоса", "голосов"), "3 голоса");
        assert_eq!(short_count(1500), "1.5K");
        assert_eq!(short_count(2000), "2K");
    }
}

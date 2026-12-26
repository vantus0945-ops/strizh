//! What surrounds the text: pictures, videos, voice messages, stickers, attachments.

use crate::backend::{Cmd, Event, is_photo};
use crate::camera::{self, Camera};
use crate::media::{Recorder, Sound, Video, shrink};
use crate::model::*;
use crate::motion::Motion;
use crate::ui::*;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, Paste};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MOVING: usize = 12;
const STICKERS: usize = 24;
const EMOJI_ROW: usize = 9;
const PANEL: f32 = 396.;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Emoji,
    Stickers,
    Gifs,
}

pub struct Forward {
    pub from: i64,
    pub ids: Vec<i32>,
    pub text: String,
}

/// The tab of archived chats. Telegram numbers its folders from two.
pub const ARCHIVE: i32 = -1;

#[derive(Default)]
pub struct Extras {
    pub forward: Option<Forward>,
    /// The list where the chat for forwarding is chosen.
    pub picking: bool,
    pub editing: Option<i32>,
    pub deleting: Option<Vec<i32>>,
    pub folders: Vec<Folder>,
    pub folder: Option<i32>,
    pub attached: Vec<PathBuf>,
    pub panel: Option<Tab>,
    pub stickers: Vec<(String, Vec<File>)>,
    pub gifs: Vec<File>,
    pub videos: HashMap<i64, Video>,
    /// Living stickers by file and size.
    pub motions: HashMap<(i64, u32), Motion>,
    pub sound: Option<(Sound, bool)>,
    pub loading: HashSet<i64>,
    /// Played or saved as soon as the file arrives.
    pub wanted: Option<File>,
    pub recorder: Option<Recorder>,
    pub viewer: Option<PathBuf>,
    pub camera: Option<Camera>,
    /// The system is asking whether the camera may be used.
    pub waiting: bool,
    /// Reactions offered in the menu of a message.
    pub tops: Vec<String>,
    #[cfg(feature = "tour")]
    pub pretend: Option<std::sync::Arc<RenderImage>>,
    pub asked: HashSet<(i64, bool)>,
    pub ticking: bool,
}

pub fn icon(name: &str, size: f32, color: u32) -> Svg {
    svg().path(format!("icons/{name}.svg")).size(px(size)).flex_none().text_color(rgb(color))
}

pub fn round_button(id: impl Into<ElementId>, name: &str) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(36.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(HOVER)))
        .child(icon(name, 20., DIM))
}

fn clock(secs: f64) -> String {
    format!("{}:{:02}", secs as i64 / 60, secs as i64 % 60)
}

fn weight(size: u64) -> String {
    match size {
        s if s >= 1 << 20 => format!("{:.1} МБ", s as f64 / (1 << 20) as f64),
        s => format!("{} КБ", s.div_ceil(1024)),
    }
}

/// Puts a copy into Downloads under its own name, never over another file.
fn save(from: &Path, name: &str) -> std::io::Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads");
    // Only the last part of the name counts, whatever the sender wrote there.
    let name = Path::new(name).file_name().map(|n| n.to_string_lossy().trim_start_matches('.').to_string()).filter(|n| !n.is_empty());
    let name = name.unwrap_or_else(|| "файл".into());
    let (stem, ext) = name.rsplit_once('.').map_or((name.as_str(), String::new()), |(s, e)| (s, format!(".{e}")));
    for n in 0..1000 {
        let to = dir.join(if n == 0 { name.clone() } else { format!("{stem} {n}{ext}") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&to) {
            Ok(mut out) => {
                std::io::copy(&mut std::fs::File::open(from)?, &mut out)?;
                return Ok(to);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

impl Strizh {
    // ------------------------------------------------------------- playing

    /// Runs only while something moves, sounds or is being recorded.
    pub fn animate(&mut self, window: &Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.x.ticking, true) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            for beat in 0u64.. {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                let more = this.update_in(cx, |this, window, cx| {
                    let more = this.beat(beat, window, cx);
                    this.x.ticking = more;
                    more
                });
                if !more.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn beat(&mut self, beat: u64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut draw = false;
        let mut gone = vec![];
        for (id, v) in &mut self.x.videos {
            if !self.active && v.looped {
                v.seen = Instant::now(); // GIFs rest while the window is behind others
                continue;
            }
            if v.paused {
                v.seen = Instant::now();
                continue;
            }
            let (old, over) = v.tick();
            if let Some(old) = old {
                cx.drop_image(old, Some(window));
            }
            draw = true;
            // A hidden window is not drawn at all, but a video with sound goes on there.
            if over || (self.active && v.seen.elapsed() > Duration::from_secs(1)) {
                gone.push(*id);
            }
        }
        for id in gone {
            let story = self.p.show.as_ref().is_some_and(|s| s.video == id);
            self.stop_video(id, window, cx);
            if story {
                self.step_story(false, window, cx);
            }
        }
        let mut old = vec![];
        self.x.motions.retain(|_, m| {
            if !self.active {
                m.seen = Instant::now(); // they rest as well
                return true;
            }
            let (last, new) = m.tick();
            draw |= new;
            old.extend(last);
            let stays = m.seen.elapsed() < Duration::from_secs(1);
            if !stays {
                old.extend(m.frame.take());
            }
            stays
        });
        for frame in old {
            cx.drop_image(frame, Some(window));
        }
        if let Some((sound, paused)) = &self.x.sound {
            draw |= !paused && beat.is_multiple_of(3);
            if sound.over(*paused) {
                self.x.sound = None;
                draw = true;
            }
        }
        if let Some(r) = &mut self.x.recorder
            && beat.is_multiple_of(3)
        {
            r.tick();
            draw = true;
        }
        if self.x.waiting && beat.is_multiple_of(10) {
            match camera::allowed(false) {
                None => {}
                Some(true) => self.film(cx),
                Some(false) => self.no_camera(cx),
            }
        }
        if let Some(c) = &mut self.x.camera {
            if let Some(old) = c.tick() {
                cx.drop_image(old, Some(window));
            }
            draw = true;
        }
        if draw {
            cx.notify();
        }
        // Behind other windows only what sounds or records goes on; the rest wakes up with the window.
        let shown = self.active && !(self.x.videos.is_empty() && self.x.motions.is_empty());
        let moving = shown || self.x.videos.values().any(|v| !v.paused && !v.looped);
        moving || self.x.sound.as_ref().is_some_and(|(_, paused)| !paused) || self.x.recorder.is_some() || self.x.camera.is_some() || self.x.waiting
    }

    pub fn stop_video(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(frame) = self.x.videos.remove(&id).and_then(|mut v| v.frame.take()) {
            cx.drop_image(frame, Some(window));
        }
    }

    pub fn leave_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for id in self.x.videos.keys().copied().collect::<Vec<_>>() {
            self.stop_video(id, window, cx);
        }
        for frame in std::mem::take(&mut self.x.motions).into_values().filter_map(|mut m| m.frame.take()) {
            cx.drop_image(frame, Some(window));
        }
        if let Some(r) = self.x.recorder.take() {
            r.cancel();
        }
        self.stop_camera(window, cx);
        self.x.attached.clear();
        self.x.editing = None;
        self.x.deleting = None;
        self.x.asked.clear();
        self.x.wanted = None;
    }

    pub fn file_arrived(&mut self, id: i64, ok: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.x.loading.remove(&id);
        if self.x.wanted.as_ref().is_some_and(|f| f.id == id) {
            let file = self.x.wanted.take().unwrap();
            if ok {
                self.open_file(&file, window, cx);
            } else {
                self.fail("Не удалось загрузить файл. Открой чат заново и попробуй ещё раз".into(), cx);
            }
        }
    }

    pub fn open_file(&mut self, f: &File, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.store.file(f);
        if !path.exists() {
            if self.x.loading.insert(f.id) {
                self.cmd(Cmd::File(f.id));
            }
            self.x.wanted = Some(f.clone());
            return cx.notify();
        }
        match f.kind {
            FileKind::Video | FileKind::Round | FileKind::Gif => {
                if let Some(v) = self.x.videos.get_mut(&f.id) {
                    v.toggle();
                } else {
                    let (w, h) = fit(f.w, f.h, if f.kind == FileKind::Round { ROUND } else { PHOTO });
                    self.x.sound = None;
                    match Video::open(&path, w as u32 * 2, h as u32 * 2, false) {
                        Some(v) => drop(self.x.videos.insert(f.id, v)),
                        None => self.fail("Это видео не открывается".into(), cx),
                    }
                }
            }
            FileKind::Voice | FileKind::Music => match &mut self.x.sound {
                Some((sound, paused)) if sound.doc == f.id => {
                    *paused = !*paused;
                    sound.toggle();
                }
                _ => match Sound::play(&path, f.id) {
                    Some(sound) => self.x.sound = Some((sound, false)),
                    None => self.fail("Этот звук не открывается".into(), cx),
                },
            },
            FileKind::Other | FileKind::Sticker => match save(&path, &f.name) {
                Ok(to) => cx.reveal_path(&to), // shown in Finder, never opened: it came from a stranger
                Err(e) => self.fail(format!("Не удалось сохранить файл: {e}"), cx),
            },
        }
        self.animate(window, cx);
        cx.notify();
    }

    // ------------------------------------------------------------- sending

    fn pending(&mut self, label: String, text: String, cx: &mut Context<Self>) -> Option<(i64, i32, Option<i32>)> {
        let id = self.open?;
        self.temp -= 1;
        let mut m = crate::demo::message(self.temp, true, &text, chrono::Utc::now().timestamp());
        m.media = Some(label);
        m.sending = Sending::Pending;
        m.reply_to = self.reply.take();
        let reply_to = m.reply_to;
        self.show_pending(id, m);
        cx.notify();
        Some((id, self.temp, reply_to))
    }

    pub fn attach(&mut self, paths: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        let writable = self.open.and_then(|id| self.chats.iter().find(|c| c.id == id)).is_some_and(|c| c.can_write);
        if writable {
            self.x.attached.extend(paths.into_iter().filter(|p| p.is_file()));
            self.x.attached.truncate(30);
            cx.notify();
        }
    }

    pub fn send_attached(&mut self, text: String, cx: &mut Context<Self>) {
        let paths = std::mem::take(&mut self.x.attached);
        let label = match paths.as_slice() {
            [one] if is_photo(one) => "Фото".to_string(),
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into(),
            many => format!("Файлов: {}", many.len()),
        };
        if let Some((chat, temp, reply_to)) = self.pending(label, text.clone(), cx) {
            self.cmd(Cmd::Attach { chat, temp, paths, text, reply_to });
        }
    }

    fn choose_files(&mut self, window: &Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Прикрепить".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |this, cx| this.attach(paths, cx));
            }
        })
        .detach();
    }

    /// Pictures and files from the clipboard become attachments; text goes on to the field.
    pub fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let mut paths = vec![];
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(p) => paths.extend(p.paths().iter().cloned()),
                ClipboardEntry::Image(image) => {
                    // Screenshots may come as TIFF, which Telegram does not take as a photo.
                    let path = self.store.media(&format!("paste-{}.png", image.id));
                    let saved = image::load_from_memory(&image.bytes).ok().and_then(|i| i.save(&path).ok());
                    paths.extend(saved.map(|_| path));
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if !paths.is_empty() {
            self.attach(paths, cx);
            cx.stop_propagation();
        }
    }

    fn record(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.x.sound = None;
        let path = self.store.media(&format!("voice-{}.caf", chrono::Utc::now().timestamp_millis()));
        match Recorder::start(path) {
            Some(r) => {
                self.x.recorder = Some(r);
                self.animate(window, cx);
            }
            None => self.fail("Микрофон недоступен. Проверь доступ в Настройках: Конфиденциальность, Микрофон".into(), cx),
        }
        cx.notify();
    }

    fn send_voice(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.x.recorder.take() else { return };
        let secs = r.seconds();
        if secs < 1 {
            r.cancel();
            return self.fail("Слишком коротко".into(), cx);
        }
        match r.finish() {
            Ok((path, wave)) => {
                if let Some((chat, temp, reply_to)) = self.pending(format!("Голосовое {}", clock(secs as f64)), String::new(), cx) {
                    self.cmd(Cmd::Voice { chat, temp, path, secs, wave, reply_to });
                }
            }
            Err(e) => self.fail(format!("Запись не получилась: {e}"), cx),
        }
    }

    fn no_camera(&mut self, cx: &mut Context<Self>) {
        self.x.waiting = false;
        self.fail("Нет доступа. Включи Strizh в Настройках: Конфиденциальность, Камера и Микрофон".into(), cx);
    }

    fn start_camera(&mut self, window: &Window, cx: &mut Context<Self>) {
        for v in self.x.videos.values_mut().filter(|v| !v.looped && !v.paused) {
            v.toggle();
        }
        self.x.sound = None;
        self.x.panel = None;
        match camera::allowed(true) {
            Some(true) => self.film(cx),
            Some(false) => self.no_camera(cx),
            None => self.x.waiting = true,
        }
        self.animate(window, cx);
        cx.notify();
    }

    fn film(&mut self, cx: &mut Context<Self>) {
        self.x.waiting = false;
        let path = self.store.media(&format!("round-{}.mov", chrono::Utc::now().timestamp_millis()));
        match Camera::start(path) {
            Ok(c) => self.x.camera = Some(c),
            Err(e) => self.fail(e, cx),
        }
        cx.notify();
    }

    pub fn stop_camera(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.x.waiting = false;
        if let Some(mut c) = self.x.camera.take() {
            if let Some(frame) = c.frame.take() {
                cx.drop_image(frame, Some(window));
            }
            c.cancel();
        }
        cx.notify();
    }

    fn send_round(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.x.camera.as_ref().is_none_or(|c| c.seconds() < 1.) {
            return; // the camera needs a moment to wake up
        }
        let mut c = self.x.camera.take().unwrap();
        if let Some(frame) = c.frame.take() {
            cx.drop_image(frame, Some(window));
        }
        let Some((chat, temp, reply_to)) = self.pending(format!("Кружок {}", clock(c.seconds())), String::new(), cx) else {
            return c.cancel();
        };
        let ready = c.finish();
        cx.spawn_in(window, async move |this, cx| {
            let result = ready.await.unwrap_or_else(|_| Err("Запись прервалась".into()));
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(path) => this.cmd(Cmd::Round { chat, temp, path, reply_to }),
                Err(e) => this.apply(Event::Sent { chat, temp, result: Err(e) }, window, cx),
            });
        })
        .detach();
    }

    pub fn filming(&self) -> Option<(Option<std::sync::Arc<RenderImage>>, f64)> {
        #[cfg(feature = "tour")]
        if let Some(frame) = &self.x.pretend {
            return Some((Some(frame.clone()), 23.));
        }
        self.x.camera.as_ref().map(|c| (c.frame.clone(), c.seconds()))
    }

    /// What the camera sees, over the conversation.
    pub fn finder(&self, frame: Option<std::sync::Arc<RenderImage>>, secs: f64) -> impl IntoElement + use<> {
        let done = (secs / camera::LIMIT as f64).min(1.) as f32;
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x0d1118d0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                div()
                    .size(px(300.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(rgb(BUBBLE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|d| match frame {
                        Some(f) => d.child(img(f).size_full().rounded_full().object_fit(ObjectFit::Cover)),
                        None => d.child(div().text_sm().text_color(rgb(DIM)).child("Включаю камеру")),
                    }),
            )
            .child(div().w(px(200.)).h(px(3.)).rounded_full().bg(rgb(LINE)).child(div().h_full().rounded_full().w(relative(done)).bg(rgb(BLUE))))
    }

    // ------------------------------------------- forwarding, editing, deleting

    pub fn start_forward(&mut self, ids: Vec<i32>, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.open else { return };
        self.x.forward = Some(Forward { from, ids, text });
        self.x.picking = true;
        self.pick.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn start_edit(&mut self, id: i32, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.reply = None;
        self.x.forward = None;
        self.x.editing = Some(id);
        self.compose.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Leaves the text field as it was before editing, forwarding or replying.
    pub fn drop_action(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let editing = self.x.editing.take().is_some();
        if editing {
            self.compose.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.x.picking = false;
        let had = editing | self.x.forward.take().is_some() | self.reply.take().is_some();
        cx.notify();
        had
    }

    /// Finishes editing or forwarding. Says whether there was something to finish.
    pub fn submit_action(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chat) = self.open else { return false };
        if let Some(id) = self.x.editing {
            if text.is_empty() {
                return true;
            }
            self.x.editing = None;
            if let Some(mut m) = self.find(chat, id).filter(|m| m.text != text) {
                m.text = text.into();
                m.styles.clear(); // comes back with the answer of Telegram
                m.edited = true;
                self.replace(chat, id, m);
                self.cmd(Cmd::Edit { chat, id, text: text.into() });
            }
        } else if let Some(f) = self.x.forward.take() {
            let comment = (!text.is_empty()).then(|| {
                self.temp -= 1;
                let mut m = crate::demo::message(self.temp, true, text, chrono::Utc::now().timestamp());
                m.sending = Sending::Pending;
                self.show_pending(chat, m);
                (self.temp, text.to_string())
            });
            self.cmd(Cmd::Forward { from: f.from, ids: f.ids, to: chat, comment });
        } else {
            return false;
        }
        self.compose.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
        true
    }

    pub fn card(&self, id: &'static str) -> Stateful<Div> {
        div().id(id).occlude().rounded_xl().bg(rgb(SIDE)).border_1().border_color(rgb(LINE)).shadow_lg().overflow_hidden()
    }

    pub fn shade(&self, card: impl IntoElement) -> Div {
        div().absolute().inset_0().occlude().bg(rgba(0x0d1118b0)).flex().items_center().justify_center().child(card)
    }

    pub fn picker(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let query = self.pick.read(cx).value().trim().to_lowercase();
        let mut shown: Vec<Chat> =
            self.chats.iter().filter(|c| c.can_write && (query.is_empty() || c.name.to_lowercase().contains(&query))).cloned().collect();
        shown.sort_by_key(|c| (!c.me, c.archived));
        let count = shown.len();
        let rows = uniform_list(
            "targets",
            count,
            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        let chat = shown[ix].clone();
                        div()
                            .id(("target", chat.id as u64))
                            .h(px(52.))
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_3()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(avatar(&chat, 36.))
                            .child(div().min_w_0().truncate().text_sm().child(chat.name.clone()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.x.picking = false;
                                this.open_chat(chat.clone(), window, cx);
                                this.compose.update(cx, |s, cx| s.focus(window, cx));
                                cx.notify();
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        );
        self.shade(
            self.card("picker")
                .w(px(360.))
                .h(px(480.))
                .flex()
                .flex_col()
                .child(div().px_4().pt_4().font_weight(FontWeight::SEMIBOLD).child("Кому переслать"))
                .child(div().p_3().child(Input::new(&self.pick)))
                .child(rows.flex_1())
                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                    this.drop_action(window, cx);
                })),
        )
    }

    pub fn confirm_delete(&mut self, ids: Vec<i32>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let chat = self.open.unwrap_or(0);
        // In channels and big groups a message has one copy for everybody.
        let shared = own_numbers(chat);
        let alone = self.chats.iter().any(|c| c.id == chat && c.me);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.x.deleting = None;
            cx.notify();
        };
        let button = |id: &'static str, label: &'static str, all: bool, cx: &mut Context<Self>| {
            let ids = ids.clone();
            Button::new(id).primary().label(label).on_click(cx.listener(move |this, _, _, cx| {
                this.cmd(Cmd::Delete { chat, ids: ids.clone(), all });
                close(this, cx);
            }))
        };
        let title = if ids.len() > 1 { "Удалить эти сообщения?" } else { "Удалить это сообщение?" };
        let card = self
            .card("confirm")
            .w(px(320.))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().pb_2().text_sm().text_color(rgb(DIM)).child("Вернуть его будет нельзя."))
            .when(!shared && !alone, |d| d.child(button("for-me", "Удалить только у меня", false, cx)))
            .child(button("for-all", if alone { "Удалить" } else { "Удалить у всех" }, true, cx))
            .child(Button::new("keep").ghost().label("Отмена").on_click(cx.listener(move |this, _, _, cx| close(this, cx))));
        self.shade(card)
    }

    // ------------------------------------------------------------- folders

    pub fn in_folder(&self) -> Vec<Chat> {
        let chosen = self.x.folder.and_then(|id| self.x.folders.iter().find(|f| f.id == id));
        match (chosen, self.x.folder) {
            (Some(f), _) => {
                let mut list: Vec<_> = self.chats.iter().filter(|c| !c.outside && f.has(c)).cloned().collect();
                list.sort_by_key(|c| (f.place(c), -c.date()));
                list
            }
            (None, Some(ARCHIVE)) => self.chats.iter().filter(|c| c.archived).cloned().collect(),
            _ => self.chats.iter().filter(|c| !c.archived && !c.outside).cloned().collect(),
        }
    }

    pub fn folder_tabs(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let archive = self.chats.iter().any(|c| c.archived);
        if self.x.folders.is_empty() && !archive {
            return None;
        }
        let count = |has: &dyn Fn(&Chat) -> bool| self.chats.iter().filter(|c| (c.unread > 0 || c.marked) && !c.muted && has(c)).count();
        let mut tabs = vec![(None, "Все".to_string(), count(&|c| !c.archived))];
        tabs.extend(self.x.folders.iter().map(|f| (Some(f.id), f.name.clone(), count(&|c| f.has(c)))));
        if archive {
            tabs.push((Some(ARCHIVE), "Архив".into(), 0));
        }
        let row = div().id("folders").w_full().flex_none().px_2().pb_1().flex().gap_1().overflow_x_scroll();
        Some(row.children(tabs.into_iter().enumerate().map(|(n, (id, name, unread))| {
            let on = self.x.folder == id;
            let own = id.and_then(|id| self.x.folders.iter().find(|f| f.id == id));
            let tab = div()
                .id(("folder", n))
                .flex_none()
                .h(px(28.))
                .px_2()
                .rounded_md()
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(rgb(if on { BLUE } else { DIM }))
                .when(on, |d| d.bg(rgb(HOVER)))
                .hover(|s| s.bg(rgb(HOVER)))
                .child(name)
                .when(unread > 0, |d| d.child(div().text_xs().text_color(rgb(BLUE)).child(unread.to_string())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.x.folder = id;
                    this.chat_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }));
            match own {
                Some(f) => crate::pages::with_menu(tab, self.folder_menu(f, cx)),
                None => tab.into_any_element(),
            }
        })))
    }

    // ----------------------------------------------------------- reactions

    pub fn react(&mut self, id: i32, emoji: String, cx: &mut Context<Self>) {
        let Some(chat) = self.open.filter(|_| id > 0) else { return };
        let Some(mut m) = self.find(chat, id) else { return };
        let mine = m.reactions.iter().any(|r| r.mine && r.emoji == emoji && r.custom.is_none() && !r.paid);
        let emoji = (!mine).then_some(emoji);
        react(&mut m.reactions, emoji.as_deref());
        self.replace(chat, id, m);
        self.cmd(Cmd::React { chat, id, emoji });
        cx.notify();
    }

    pub fn reactions(&self, id: i32, list: &[Reaction], cx: &mut Context<Self>) -> Div {
        div().flex().flex_wrap().gap_1().children(list.iter().enumerate().map(|(n, r)| {
            let emoji = r.emoji.clone();
            let plain = r.custom.is_none() && !r.paid;
            div()
                .id(("reaction", n))
                .h(px(26.))
                .px_2()
                .rounded_full()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .bg(if r.mine { rgb(BLUE) } else { rgba(0xffffff1c) })
                .text_color(rgb(if r.mine { BG } else { TEXT }))
                .child(div().text_size(px(14.)).child(colored(&r.emoji)))
                .child(r.count.to_string())
                // Stars cost real money, so a paid reaction never answers to a click.
                .when(plain, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.react(id, emoji.clone(), cx))))
        }))
    }

    fn send_known(&mut self, f: &File, cx: &mut Context<Self>) {
        self.x.panel = None;
        let label = if f.kind == FileKind::Sticker { "Стикер" } else { "GIF" };
        if let Some((chat, temp, reply_to)) = self.pending(label.into(), String::new(), cx) {
            self.cmd(Cmd::Known { chat, temp, id: f.id, reply_to });
        }
    }

    // ------------------------------------------------------------- drawing

    /// The still picture of a file, asked for when it is first seen.
    pub fn still(&mut self, f: &File) -> Option<PathBuf> {
        let (path, whole) = if f.kind == FileKind::Sticker && f.ext == "webp" { (self.store.file(f), true) } else { (self.store.thumb(f.id), false) };
        if path.exists() {
            return Some(path);
        }
        if self.x.asked.insert((f.id, whole)) {
            self.cmd(if whole { Cmd::File(f.id) } else { Cmd::Thumb(f.id) });
        }
        None
    }

    /// A video, a GIF or a round message at the given size.
    pub fn moving(&mut self, f: &File, w: f32, h: f32, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let (gif, round) = (f.kind == FileKind::Gif, f.kind == FileKind::Round);
        let path = self.store.file(f);
        if gif && !self.x.videos.contains_key(&f.id) {
            if !path.exists() {
                if f.size < 12 << 20 && self.x.asked.insert((f.id, true)) {
                    self.cmd(Cmd::File(f.id));
                }
            } else if self.x.videos.len() < MOVING
                && let Some(v) = Video::open(&path, w as u32 * 2, h as u32 * 2, true)
            {
                self.x.videos.insert(f.id, v);
                self.animate(window, cx);
            }
        }
        let still = self.still(f);
        let video = self.x.videos.get_mut(&f.id);
        let running = video.as_ref().is_some_and(|v| !v.paused);
        let left = video.as_ref().map_or(f.secs, |v| v.left());
        let frame = video.and_then(|v| {
            v.seen = Instant::now();
            v.frame.clone()
        });
        let loading = self.x.loading.contains(&f.id);
        let file = f.clone();
        let picture = |i: Img| i.size_full().object_fit(ObjectFit::Cover).map(|i| if round { i.rounded_full() } else { i.rounded_md() });
        div()
            .id(("moving", f.id as u64))
            .relative()
            .w(px(w))
            .h(px(h))
            .flex_none()
            .overflow_hidden()
            .bg(rgb(HOVER))
            .map(|d| if round { d.rounded_full() } else { d.rounded_md() })
            .map(|d| match (frame, still) {
                (Some(frame), _) => d.child(picture(img(frame))),
                (None, Some(path)) => d.child(picture(img(path))),
                _ => d,
            })
            .when(!gif, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.open_file(&file, window, cx)))
                    .when(!running, |d| {
                        d.child(
                            div().absolute().inset_0().flex().items_center().justify_center().child(
                                div()
                                    .size(px(48.))
                                    .rounded_full()
                                    .bg(rgba(0x000000a0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(if loading { "download" } else { "play" }, 22., TEXT)),
                            ),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .bottom(px(8.))
                            .map(|d| if round { d.left(px(w / 2. - 20.)) } else { d.left(px(8.)) })
                            .px_1p5()
                            .rounded_md()
                            .bg(rgba(0x000000a0))
                            .text_xs()
                            .child(clock(left)),
                    )
            })
    }

    pub fn sticker(&mut self, f: &File, size: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let still = self.still(f);
        let mut frame = None;
        if f.ext == "tgs" || f.ext == "webm" {
            let key = (f.id, size as u32 * 2);
            let path = self.store.file(f);
            if !self.x.motions.contains_key(&key) && self.x.motions.len() < STICKERS {
                if path.exists() {
                    if let Some(m) = Motion::open(&path, key.1) {
                        self.x.motions.insert(key, m);
                        self.animate(window, cx);
                    }
                } else if self.x.asked.insert((f.id, true)) {
                    self.cmd(Cmd::File(f.id));
                }
            }
            if let Some(m) = self.x.motions.get_mut(&key) {
                m.seen = Instant::now();
                frame = m.frame.clone();
            }
        }
        div().size(px(size)).flex_none().map(|d| match (frame, still) {
            (Some(frame), _) => d.child(img(frame).size_full().object_fit(ObjectFit::Contain)),
            (_, Some(path)) => d.child(img(path).size_full().object_fit(ObjectFit::Contain)),
            _ => d,
        })
    }

    /// A voice message, a song or any other file: a button and a line about it.
    pub fn file_row(&mut self, f: &File, cx: &mut Context<Self>) -> Stateful<Div> {
        let (mut name, mut at) = (if f.kind == FileKind::Other { "download" } else { "play" }, 0.);
        if self.x.loading.contains(&f.id) {
            name = "ellipsis";
        }
        if let Some((sound, paused)) = self.x.sound.as_ref().filter(|(s, _)| s.doc == f.id) {
            at = sound.progress();
            name = if *paused { "play" } else { "pause" };
        }
        let file = f.clone();
        let about = match f.kind {
            FileKind::Other => weight(f.size),
            _ if at > 0. => clock(f.secs * at as f64),
            _ => clock(f.secs),
        };
        let bars = 44;
        div()
            .id(("file", f.id as u64))
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.open_file(&file, window, cx)))
            .child(div().size(px(40.)).flex_none().rounded_full().bg(rgb(BLUE)).flex().items_center().justify_center().child(icon(name, 18., BG)))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .map(|d| {
                        if f.kind == FileKind::Voice {
                            let wave = if f.wave.is_empty() { vec![3; bars] } else { shrink(&f.wave, bars) };
                            d.child(div().h(px(22.)).flex().items_end().gap(px(2.)).children(wave.into_iter().enumerate().map(|(i, v)| {
                                let played = (i as f32) < at * bars as f32;
                                div().w(px(2.)).h(px(3. + v as f32 * 0.6)).rounded_full().bg(rgb(if played { BLUE } else { 0x5f7089 }))
                            })))
                        } else {
                            let title = if f.name.is_empty() { "Без названия".to_string() } else { f.name.clone() };
                            d.child(div().max_w(px(340.)).truncate().child(title))
                        }
                    })
                    .child(div().text_xs().text_color(rgb(DIM)).child(about)),
            )
    }

    fn attachments(&self, cx: &mut Context<Self>) -> Div {
        div().px_3().pt_3().flex().flex_wrap().gap_2().children(self.x.attached.iter().enumerate().map(|(ix, path)| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            div()
                .id(("attached", ix))
                .h(px(64.))
                .max_w(px(200.))
                .rounded_md()
                .overflow_hidden()
                .bg(rgb(BUBBLE))
                .flex()
                .items_center()
                .gap_2()
                .pr_2()
                .text_xs()
                .map(|d| {
                    if is_photo(path) {
                        d.child(img(path.clone()).size(px(64.)).flex_none().object_fit(ObjectFit::Cover))
                    } else {
                        d.pl_2().child(icon("file", 18., BLUE)).child(div().min_w_0().truncate().child(name))
                    }
                })
                .child(
                    div()
                        .id(("detach", ix))
                        .cursor_pointer()
                        .child(icon("x", 14., DIM))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if ix < this.x.attached.len() {
                                this.x.attached.remove(ix);
                            }
                            cx.notify();
                        })),
                )
        }))
    }

    /// The line under the conversation.
    pub fn composer(&mut self, field: AnyElement, empty: bool, cx: &mut Context<Self>) -> Div {
        if let Some(r) = &self.x.recorder {
            return div()
                .p_3()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .child(div().size(px(10.)).rounded_full().bg(rgb(RED)))
                .child(div().flex_1().child(format!("Записываю {}", clock(r.seconds() as f64))))
                .child(round_button("cancel-voice", "trash").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(r) = this.x.recorder.take() {
                        r.cancel();
                    }
                    cx.notify();
                })))
                .child(round_button("send-voice", "send").on_click(cx.listener(|this, _, _, cx| this.send_voice(cx))));
        }
        if self.x.waiting || self.x.camera.is_some() {
            let text = match &self.x.camera {
                None => "Разреши доступ к камере и микрофону в окне системы".to_string(),
                Some(c) if c.seconds() >= camera::LIMIT as f64 - 0.1 => "Минута вышла, можно отправлять".into(),
                Some(c) => format!("Снимаю кружок {}", clock(c.seconds())),
            };
            return div()
                .p_3()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .child(div().size(px(10.)).rounded_full().bg(rgb(RED)))
                .child(div().flex_1().child(text))
                .child(round_button("cancel-round", "trash").on_click(cx.listener(|this, _, window, cx| this.stop_camera(window, cx))))
                .when(self.x.camera.is_some(), |d| {
                    d.child(round_button("send-round", "send").on_click(cx.listener(|this, _, window, cx| this.send_round(window, cx))))
                });
        }
        let voice = empty && self.x.attached.is_empty() && self.x.forward.is_none() && self.x.editing.is_none();
        div().when(!self.x.attached.is_empty(), |d| d.child(self.attachments(cx))).child(
            div()
                .p_3()
                .flex()
                .items_end()
                .gap_1()
                .child(round_button("attach", "paperclip").on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx))))
                .child(div().flex_1().min_w_0().child(field))
                .child(round_button("panel", "face-slightly-smiling").on_click(cx.listener(|this, _, _, cx| {
                    this.x.panel = if this.x.panel.is_some() { None } else { Some(Tab::Emoji) };
                    cx.notify();
                })))
                .when(voice, |d| {
                    d.child(round_button("round", "video").on_click(cx.listener(|this, _, window, cx| this.start_camera(window, cx))))
                })
                .child(if voice {
                    round_button("record", "mic").on_click(cx.listener(|this, _, window, cx| this.record(window, cx)))
                } else {
                    round_button("send", "send").on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                }),
        )
    }

    pub fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.x.panel = Some(tab);
        match tab {
            Tab::Stickers if self.x.stickers.is_empty() => self.cmd(Cmd::Stickers),
            Tab::Gifs => self.cmd(Cmd::Gifs),
            _ => {}
        }
        cx.notify();
    }

    pub fn panel(&mut self, tab: Tab, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = [(Tab::Emoji, "Эмодзи"), (Tab::Stickers, "Стикеры"), (Tab::Gifs, "Гифки")];
        let body = match tab {
            Tab::Emoji => {
                static ALL: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| emojis::iter().filter(|e| e.unicode_version() < emojis::UnicodeVersion::new(17, 0)).map(|e| e.as_str()).collect());
                uniform_list(
                    "emoji",
                    ALL.len().div_ceil(EMOJI_ROW),
                    cx.processor(|_, rows: std::ops::Range<usize>, _, cx| {
                        rows.map(|row| {
                            let from = row * EMOJI_ROW;
                            div().h(px(42.)).flex().children(ALL[from..(from + EMOJI_ROW).min(ALL.len())].iter().map(|e| {
                                let e: &'static str = e;
                                div()
                                    .id(e)
                                    .size(px(42.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(24.))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(HOVER)))
                                    .child(e)
                                    .on_click(cx.listener(move |this, _, window, cx| this.compose.update(cx, |s, cx| s.insert(e, window, cx))))
                            }))
                        })
                        .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .into_any_element()
            }
            Tab::Stickers => self.grid(&self.x.stickers.clone(), 4, 90., cx),
            Tab::Gifs => self.grid(&[(String::new(), self.x.gifs.clone())], 2, 120., cx),
        };
        div()
            .absolute()
            .right(px(12.))
            .bottom(px(8.))
            .w(px(PANEL))
            .h(px(420.))
            .occlude()
            .rounded_xl()
            .overflow_hidden()
            .bg(rgb(SIDE))
            .border_1()
            .border_color(rgb(LINE))
            .shadow_lg()
            .flex()
            .flex_col()
            .image_cache(retain_all("panel"))
            .child(div().flex_1().min_h_0().p_2().child(body))
            .child(div().flex().border_t_1().border_color(rgb(LINE)).children(tabs.map(|(t, name)| {
                div()
                    .id(name)
                    .flex_1()
                    .py_2()
                    .flex()
                    .justify_center()
                    .text_sm()
                    .cursor_pointer()
                    .text_color(rgb(if t == tab { BLUE } else { DIM }))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_tab(t, cx)))
            })))
    }

    /// Rows of one height, so only what is on the screen is drawn and downloaded.
    fn grid(&mut self, groups: &[(String, Vec<File>)], columns: usize, height: f32, cx: &mut Context<Self>) -> AnyElement {
        enum Row {
            Title(String),
            Files(Vec<File>),
        }
        let mut rows = vec![];
        for (title, files) in groups {
            if !title.is_empty() {
                rows.push(Row::Title(title.clone()));
            }
            rows.extend(files.chunks(columns).map(|c| Row::Files(c.to_vec())));
        }
        if rows.is_empty() {
            let text = if columns == 2 { "Тут будут сохранённые гифки" } else { "Загружаю стикеры" };
            return div().p_3().text_sm().text_color(rgb(DIM)).child(text).into_any_element();
        }
        let width = (PANEL - 18.) / columns as f32;
        uniform_list(
            if columns == 2 { "gifs" } else { "stickers" },
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                range
                    .map(|ix| match &rows[ix] {
                        Row::Title(t) => {
                            div().h(px(height)).pb_2().flex().items_end().text_sm().font_weight(FontWeight::SEMIBOLD).child(t.clone())
                        }
                        Row::Files(files) => div().h(px(height)).flex().children(files.iter().map(|f| {
                            let picture = if f.kind == FileKind::Sticker {
                                this.sticker(f, height - 12., window, cx).into_any_element()
                            } else {
                                this.moving(f, width - 6., height - 6., window, cx).into_any_element()
                            };
                            let file = f.clone();
                            div()
                                .id(("pick", f.id as u64))
                                .w(px(width))
                                .h(px(height))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(picture)
                                .on_click(cx.listener(move |this, _, _, cx| this.send_known(&file, cx)))
                        })),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .into_any_element()
    }

    pub fn viewer(&self, path: PathBuf, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("viewer")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x000000d8))
            .p_8()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(img(path).size_full().object_fit(ObjectFit::Contain))
            .on_click(cx.listener(|this, _, _, cx| {
                this.x.viewer = None;
                cx.notify();
            }))
    }
}

/// The size that fits into a square and keeps the proportions.
pub fn fit(w: i32, h: i32, side: f32) -> (f32, f32) {
    if w <= 0 || h <= 0 {
        return (side, side * 0.6);
    }
    let scale = side / w.max(h) as f32;
    ((w as f32 * scale).max(60.), (h as f32 * scale).max(60.))
}

#[cfg(test)]
mod tests {
    use super::{clock, fit, weight};

    #[test]
    fn sizes_and_times_are_readable() {
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(weight(1), "1 КБ");
        assert_eq!(weight(3 << 20), "3.0 МБ");
        assert_eq!(fit(1000, 500, 320.), (320., 160.));
        assert_eq!(fit(0, 0, 320.).0, 320.);
        assert_eq!(fit(10, 4000, 320.), (60., 320.));
    }
}

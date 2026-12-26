#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod camera;
mod demo;
mod extras;
mod media;
mod model;
mod motion;
mod notify;
mod pages;
mod store;
mod ui;

use gpui_kit::component::{Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use std::sync::OnceLock;
use std::time::Instant;
use store::Store;
use tokio::sync::mpsc::unbounded_channel;

static START: OnceLock<Instant> = OnceLock::new();
static SHOWN: OnceLock<()> = OnceLock::new();

/// `STRIZH_TIME=1` prints how long the first picture took.
pub fn first_frame(window: &mut Window) {
    if SHOWN.set(()).is_ok() && std::env::var_os("STRIZH_TIME").is_some() {
        window.on_next_frame(|_, _| println!("first frame: {} ms", START.get().unwrap().elapsed().as_millis()));
    }
}

fn main() {
    let _ = START.set(Instant::now());
    let demo = std::env::args().any(|a| a == "--demo");
    let dir = if demo { std::env::temp_dir().join("strizh-demo") } else { Store::default_dir() };
    let store = Store::open(dir).expect("cannot create the folder for data");
    let mut chats = store.chats();
    ui::sort(&mut chats);

    let (cmds, cmd_rx) = unbounded_channel();
    let (event_tx, events) = unbounded_channel();
    let cached = chats.iter().map(|c| (c.id, c.auth)).collect();
    let net = store.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("no threads");
        runtime.block_on(async {
            if demo { demo::run(net, cmd_rx, event_tx).await } else { backend::run(net, cached, cmd_rx, event_tx).await }
        });
    });

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        ui::bind(cx);
        cx.set_menus(vec![Menu::new("Strizh").items([MenuItem::action("Завершить Strizh", ui::Quit)])]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1080.), px(720.)), cx))),
            window_min_size: Some(size(px(720.), px(460.))),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            // The red button only hides the window, so that messages keep coming. ⌘Q quits.
            window.on_window_should_close(cx, |_, cx| {
                cx.hide();
                false
            });
            cx.new(|cx| {
                let view = ui::Strizh::new(store, chats, cmds, events, demo, window, cx);
                #[cfg(feature = "tour")]
                view.tour(window, cx);
                view
            })
        })
        .detach_and_log_err(cx);
        #[cfg(not(feature = "tour"))]
        cx.activate(true);
    });
}

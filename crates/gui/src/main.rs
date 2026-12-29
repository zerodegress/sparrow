mod app;
mod client;

use std::sync::Arc;

use gpui::{AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_component::{Root, Theme, ThemeMode};

use crate::app::SparrowApp;
use crate::client::LocalDaemonSupervisor;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "sparrow_gui=info".into()))
        .init();

    let rt = Arc::new(tokio::runtime::Runtime::new().expect("tokio runtime"));
    let supervisor = Arc::new(LocalDaemonSupervisor::new());
    let sup_exit = supervisor.clone();

    gpui_platform::application().run(move |cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);

        let bounds = Bounds::centered(None, size(px(1180.0), px(780.0)), cx);
        let rt_win = rt.clone();
        let sup_win = supervisor.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Sparrow — LLM Gateway".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let app = cx.new(|cx| SparrowApp::new(rt_win, sup_win, window, cx));
                cx.new(|cx| Root::new(app, window, cx))
            },
        )
        .detach();
    });

    sup_exit.stop();
}

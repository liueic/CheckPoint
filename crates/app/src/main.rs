use checkpoint::{CheckpointApp, init_app};
use checkpoint_core::LocalStore;
use checkpoint_ui::CheckpointAssets;
use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
use std::path::PathBuf;

fn main() {
    gpui_kit::application()
        .with_assets(CheckpointAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            init_app(cx);

            let store = if let Ok(dir) = std::env::var("CHECKPOINT_DATA_DIR") {
                LocalStore::open_at(PathBuf::from(dir)).expect("open custom checkpoint data dir")
            } else {
                LocalStore::open_default().expect("open local checkpoint store")
            };

            let flush_store = store.clone();
            cx.on_app_quit(move |_cx| {
                let s = flush_store.clone();
                async move {
                    let _ = s.flush();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(860.), px(600.))),
                ..TitleBar::window_options()
            };

            let open_task = gpui_kit::open_window(options, cx, move |window, cx| {
                let app_store = store.clone();
                cx.new(|cx| CheckpointApp::new_with_store(app_store, window, cx))
            });

            cx.spawn(async move |cx| {
                let Ok((handle, view)) = open_task.await else {
                    return;
                };
                if let Ok(path) = std::env::var("CHECKPOINT_IMPORT_JSON") {
                    let p = PathBuf::from(path);
                    if p.exists() {
                        let _ = handle.update(cx, |_, window, cx| {
                            view.update(cx, |app, cx| {
                                if app.active_bank_count() == 0 {
                                    app.import_bank_from_path(&p, window, cx);
                                }
                            });
                        });
                    }
                }
            })
            .detach();
        });
}

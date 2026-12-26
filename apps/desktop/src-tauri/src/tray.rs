use std::sync::atomic::{AtomicI64, Ordering};

use knote_core::RecordingState;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

const TRAY_ID: &str = "knote-tray";
const MENU_OPEN: &str = "open_main";
const MENU_CHECK_UPDATE: &str = "check_update";
const MENU_STOP_RECORDING: &str = "stop_recording";
const MENU_QUIT: &str = "quit_app";

static LAST_RENDERED_SECOND: AtomicI64 = AtomicI64::new(-1);

fn build_menu(app: &AppHandle, recording: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, MENU_OPEN, "打开 Knote", true, None::<&str>)?;
    let update_item = MenuItem::with_id(app, MENU_CHECK_UPDATE, "检查更新…", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, "退出 Knote", true, None::<&str>)?;
    if recording {
        let stop_item = MenuItem::with_id(
            app,
            MENU_STOP_RECORDING,
            "停止录音并转写",
            true,
            None::<&str>,
        )?;
        Menu::with_items(app, &[&stop_item, &open_item, &update_item, &quit_item])
    } else {
        Menu::with_items(app, &[&open_item, &update_item, &quit_item])
    }
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_menu(app, false)?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("Knote — 个人知识工作台")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            MENU_OPEN => show_main_window(app),
            MENU_CHECK_UPDATE => {
                show_main_window(app);
                let _ = app.emit("knote://open-update-check", ());
            }
            MENU_STOP_RECORDING => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let core = handle.state::<crate::AppState>().host.active_app();
                    if let Err(err) = core.capture().stop_active_and_transcribe(None).await {
                        tracing::warn!(error = %err, "tray stop recording failed");
                    }
                    show_main_window(&handle);
                });
            }
            MENU_QUIT => {
                crate::shutdown_runtime(app);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

pub fn update_recording_tray(app: &AppHandle, state: RecordingState, elapsed_sec: Option<f64>) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };

    match state {
        RecordingState::Idle => {
            LAST_RENDERED_SECOND.store(-1, Ordering::Relaxed);
            let _ = tray.set_title(Some(""));
            let _ = tray.set_tooltip(Some("Knote — 个人知识工作台"));
            if let Ok(menu) = build_menu(app, false) {
                let _ = tray.set_menu(Some(menu));
            }
        }
        RecordingState::Stopping => {
            LAST_RENDERED_SECOND.store(-1, Ordering::Relaxed);
            let _ = tray.set_title(Some("保存录音…"));
            let _ = tray.set_tooltip(Some("Knote — 正在保存录音并启动转写"));
            if let Ok(menu) = build_menu(app, false) {
                let _ = tray.set_menu(Some(menu));
            }
        }
        RecordingState::Recording => {
            let secs_total = elapsed_sec.unwrap_or(0.0).max(0.0).floor() as i64;
            let prev = LAST_RENDERED_SECOND.swap(secs_total, Ordering::Relaxed);
            if prev == secs_total && elapsed_sec.is_some() {
                return;
            }
            let mins = secs_total / 60;
            let secs = secs_total % 60;
            let title = format!("● {mins:02}:{secs:02}");
            let tip = format!("Knote — 正在录音 {mins:02}:{secs:02}");
            let _ = tray.set_title(Some(title));
            let _ = tray.set_tooltip(Some(tip));
            if prev < 0 {
                if let Ok(menu) = build_menu(app, true) {
                    let _ = tray.set_menu(Some(menu));
                }
            }
        }
    }
}

pub fn attach_hide_on_close(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let win_clone = window.clone();
        window.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = win_clone.hide();
            }
        });
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

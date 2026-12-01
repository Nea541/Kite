use std::time::Duration;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::*;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{
    Icon, MouseButton as TrayMouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
};

use crate::capture_window;

const CAPTURE_MENU_ID: &str = "kite.capture";

pub(crate) fn install(cx: &mut App) -> Result<(), String> {
    let manager =
        GlobalHotKeyManager::new().map_err(|error| format!("全局快捷键初始化失败：{error}"))?;
    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyS);
    manager
        .register(hotkey)
        .map_err(|error| format!("Ctrl+Alt+S 注册失败（可能已被其它应用占用）：{error}"))?;
    Box::leak(Box::new(manager));

    let menu = Menu::new();
    let capture_item = MenuItem::with_id(CAPTURE_MENU_ID, "截图…", true, None);
    menu.append(&capture_item)
        .map_err(|error| format!("托盘菜单创建失败：{error}"))?;
    let icon = Icon::from_rgba(tray_icon_rgba(), 32, 32)
        .map_err(|error| format!("托盘图标创建失败：{error}"))?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("Kite 截图 · Ctrl+Alt+S")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_icon(icon)
        .build()
        .map_err(|error| format!("系统托盘初始化失败：{error}"))?;
    Box::leak(Box::new(tray));

    cx.spawn(async move |cx| {
        loop {
            let mut requested = false;
            while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
                if event.id == hotkey.id() && event.state == HotKeyState::Pressed {
                    requested = true;
                }
            }
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if event.id().0 == CAPTURE_MENU_ID {
                    requested = true;
                }
            }
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: TrayMouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    requested = true;
                }
            }
            if requested {
                cx.update(capture_window::open_capture_overlay);
            }
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
        }
    })
    .detach();
    Ok(())
}

fn tray_icon_rgba() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u8 {
        for x in 0..32u8 {
            let inside = (6..=25).contains(&x) && (6..=25).contains(&y);
            let corner = inside && ((x as i16 - 16).abs() + (y as i16 - 16).abs() < 15);
            rgba.extend_from_slice(if corner {
                &[0x38, 0x8b, 0xfd, 0xff]
            } else {
                &[0, 0, 0, 0]
            });
        }
    }
    rgba
}

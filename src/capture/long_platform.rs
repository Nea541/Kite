use super::long::LongCaptureDirection;
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};

pub(crate) fn scroll(direction: LongCaptureDirection, amount: u32) -> CaptureResult<()> {
    #[cfg(target_os = "windows")]
    {
        scroll_windows(direction, amount)
    }
    #[cfg(target_os = "macos")]
    {
        super::macos::scroll(direction, amount)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (direction, amount);
        Err(CaptureError::new(
            CaptureErrorKind::Unsupported,
            "unsupported_platform_backend",
            format!(
                "automatic long-capture scrolling is unavailable on {}",
                std::env::consts::OS
            ),
        )
        .with_recovery("Use mode=manual and provide captured frames through the Core API."))
    }
}

#[cfg(target_os = "windows")]
fn scroll_windows(direction: LongCaptureDirection, amount: u32) -> CaptureResult<()> {
    use std::mem::size_of;

    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL,
        MOUSEINPUT, SendInput,
    };

    let amount = amount.clamp(1, 100) as i32;
    let (flags, delta) = match direction {
        LongCaptureDirection::Vertical => (MOUSEEVENTF_WHEEL, -(120i32).saturating_mul(amount)),
        LongCaptureDirection::Horizontal => (MOUSEEVENTF_HWHEEL, (120i32).saturating_mul(amount)),
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                mouseData: delta as u32,
                dwFlags: MOUSE_EVENT_FLAGS(flags.0),
                ..MOUSEINPUT::default()
            },
        },
    };
    let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    if sent == 1 {
        Ok(())
    } else {
        Err(CaptureError::new(
            CaptureErrorKind::External,
            "long_capture_scroll_failed",
            "Windows SendInput did not deliver the long-capture scroll event",
        )
        .retryable(true)
        .with_recovery("Keep the target window focused and retry, or switch to manual mode."))
    }
}

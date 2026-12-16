//! Windows 11 system backdrops (Acrylic / Mica) behind the transparent window.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::Controls::MARGINS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backdrop {
    /// Frosted blur of whatever is behind the window.
    Acrylic,
    /// Tinted by the desktop wallpaper; stays on when the window is inactive.
    Mica,
    /// Opaque, no system backdrop.
    Solid,
}

impl Backdrop {
    pub const ALL: [Backdrop; 3] = [Backdrop::Acrylic, Backdrop::Mica, Backdrop::Solid];

    pub fn label(self) -> &'static str {
        match self {
            Backdrop::Acrylic => "Liquid glass (blur)",
            Backdrop::Mica => "Mica (wallpaper tint)",
            Backdrop::Solid => "Solid",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Backdrop::Acrylic => "acrylic",
            Backdrop::Mica => "mica",
            Backdrop::Solid => "solid",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "mica" => Backdrop::Mica,
            "solid" => Backdrop::Solid,
            _ => Backdrop::Acrylic,
        }
    }
}

fn set<T>(hwnd: HWND, attr: DWMWINDOWATTRIBUTE, value: &T) -> bool {
    unsafe { DwmSetWindowAttribute(hwnd, attr, (value as *const T).cast(), size_of::<T>() as u32).is_ok() }
}

/// Apply the backdrop. Returns false if this Windows version doesn't support
/// system backdrops (before Windows 11 22H2), in which case the caller should
/// fall back to the solid look.
pub fn apply(hwnd: HWND, mode: Backdrop) -> bool {
    // Dark title bar and dark-tinted backdrop.
    let dark: i32 = 1;
    set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark);
    set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND);

    let kind = match mode {
        Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
        Backdrop::Mica => DWMSBT_MAINWINDOW,
        Backdrop::Solid => DWMSBT_NONE,
    };
    let ok = set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind);
    // The backdrop only shows through the client area if the frame is extended over it.
    let m = if mode == Backdrop::Solid || !ok {
        MARGINS::default()
    } else {
        MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 }
    };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
    ok || mode == Backdrop::Solid
}

/// Gadget windows are borderless, but still carry caption/system-menu styles,
/// and DWM draws faint caption buttons once the frame is extended over them.
/// Strip those styles so only our content shows.
pub fn strip_caption(hwnd: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let cleaned = style & !(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0 | WS_THICKFRAME.0);
        if cleaned != style {
            SetWindowLongPtrW(hwnd, GWL_STYLE, cleaned as isize);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

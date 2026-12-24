//! The icon beside the clock.

use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateBitmap,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FW_NORMAL, GdiFlush,
    OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, HICON, ICONINFO, WM_APP,
};
use windows::core::{Result, w};

/// What the icon sends when it is clicked.
pub const CLICKED: u32 = WM_APP + 3;
const ID: u32 = 1;

pub struct Tray {
    window: HWND,
    shown: Option<(Look, HICON)>,
}

/// What the icon looks like, so that it is made again only when that changes.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub symbol: char,
    pub dark: bool,
    pub size: i32,
    pub tip: String,
}

impl Tray {
    pub fn new(window: HWND) -> Self {
        Self {
            window,
            shown: None,
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ID,
            ..Default::default()
        }
    }

    pub fn show(&mut self, look: Look) {
        if self.shown.as_ref().is_some_and(|(shown, _)| *shown == look) {
            return;
        }
        let Ok(icon) = make(look.symbol, look.dark, look.size) else {
            return;
        };
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CLICKED;
        data.hIcon = icon;
        copy(&look.tip, &mut data.szTip);
        // SAFETY: the record is live, and the old icon is destroyed once, when Windows has
        // the new one.
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                    // The taskbar is not there yet. The next status tries again.
                    let _ = DestroyIcon(icon);
                    return;
                }
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            if let Some((_, old)) = self.shown.replace((look, icon)) {
                let _ = DestroyIcon(old);
            }
        }
    }

    /// The taskbar was started again, and has forgotten the icon.
    pub fn forget(&mut self) {
        if let Some((_, icon)) = self.shown.take() {
            // SAFETY: the icon is destroyed once.
            let _ = unsafe { DestroyIcon(icon) };
        }
    }

    pub fn notify(&self, title: &str) {
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_NONE;
        copy("Pivot", &mut data.szInfoTitle);
        copy(title, &mut data.szInfo);
        // SAFETY: the record is live.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    /// Where it is on the screen, unless Windows does not say.
    pub fn place(&self) -> Option<RECT> {
        let wanted = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.window,
            uID: ID,
            ..Default::default()
        };
        // SAFETY: the record is live.
        unsafe { Shell_NotifyIconGetRect(&wanted) }.ok()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: the record is live.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
        self.forget();
    }
}

/// Cuts the text where it does not fit, and leaves the zero at the end.
fn copy(text: &str, to: &mut [u16]) {
    let room = to.len() - 1;
    for (place, unit) in to[..room].iter_mut().zip(text.encode_utf16()) {
        *place = unit;
    }
}

/// An icon with a symbol of the system's icon font, in white or black.
fn make(symbol: char, white: bool, size: i32) -> Result<HICON> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            // From the top down.
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: each object is selected out before it is deleted, and deleted once. The pixels
    // are `size` rows of `size` times four bytes, and are read after drawing has finished.
    unsafe {
        let canvas = CreateCompatibleDC(None);
        let image = match CreateDIBSection(Some(canvas), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            Ok(image) => image,
            Err(error) => {
                let _ = DeleteDC(canvas);
                return Err(error);
            }
        };
        // Both have the symbols in the same places.
        let family = if has_fluent_icons() {
            w!("Segoe Fluent Icons")
        } else {
            w!("Segoe MDL2 Assets")
        };
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            family,
        );
        let old_image = SelectObject(canvas, image.into());
        let old_font = SelectObject(canvas, font.into());
        SetBkMode(canvas, TRANSPARENT);
        SetTextColor(canvas, COLORREF(0x00FF_FFFF));
        let mut text = [0u16; 2];
        let text = symbol.encode_utf16(&mut text);
        let mut area = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        DrawTextW(
            canvas,
            text,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        let _ = GdiFlush();
        // White on black: how bright a pixel is, is how much of it the symbol covers.
        let count = (size * size) as usize;
        for pixel in std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), count) {
            let covered = pixel[1];
            let shade = if white { covered } else { 0 };
            *pixel = [shade, shade, shade, covered];
        }
        SelectObject(canvas, old_font);
        SelectObject(canvas, old_image);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(canvas);
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: image,
            ..Default::default()
        });
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(image.into());
        icon
    }
}

/// The font came with Windows 11, whose first build is this one.
fn has_fluent_icons() -> bool {
    pivot_windows::windows_build() >= 22000
}

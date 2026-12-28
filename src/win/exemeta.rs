//! Per-executable metadata: friendly name (FileDescription) and a small icon.

use super::wide;
use std::path::Path;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::PCWSTR;

#[derive(Clone)]
pub struct Icon {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct ExeMeta {
    pub description: Option<String>,
    pub company: Option<String>,
    pub icon: Option<Icon>,
}

pub fn load(path: &Path) -> ExeMeta {
    let (description, company) = version_strings(path);
    ExeMeta { description, company, icon: small_icon(path) }
}

/// FileDescription and CompanyName.
pub fn version_strings(path: &Path) -> (Option<String>, Option<String>) {
    let [description, company] = version_info(path, ["FileDescription", "CompanyName"]);
    (description, company)
}

pub fn file_version(path: &Path) -> Option<String> {
    let [version] = version_info(path, ["FileVersion"]);
    version
}

fn version_info<const N: usize>(path: &Path, keys: [&str; N]) -> [Option<String>; N] {
    let p = wide(&path.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(p.as_ptr()), None);
        if size == 0 {
            return [const { None }; N];
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(PCWSTR(p.as_ptr()), None, size, buf.as_mut_ptr().cast()).is_err() {
            return [const { None }; N];
        }
        // Find the first language/codepage pair.
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let q = wide("\\VarFileInfo\\Translation");
        let lang = if VerQueryValueW(buf.as_ptr().cast(), PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool()
            && len >= 4
        {
            let pair = std::slice::from_raw_parts(ptr as *const u16, 2);
            format!("{:04x}{:04x}", pair[0], pair[1])
        } else {
            "040904b0".to_string()
        };
        let get = |key: &str| -> Option<String> {
            let q = wide(&format!("\\StringFileInfo\\{lang}\\{key}"));
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            if VerQueryValueW(buf.as_ptr().cast(), PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool() && len > 1 {
                let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
                let s = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
                (!s.is_empty()).then_some(s)
            } else {
                None
            }
        };
        keys.map(get)
    }
}

fn small_icon(path: &Path) -> Option<Icon> {
    let p = wide(&path.to_string_lossy());
    unsafe {
        let mut small = HICON::default();
        let n = ExtractIconExW(PCWSTR(p.as_ptr()), 0, None, Some(&mut small), 1);
        if n == 0 || small.is_invalid() {
            return None;
        }
        let icon = hicon_to_rgba(small);
        let _ = DestroyIcon(small);
        icon
    }
}

unsafe fn hicon_to_rgba(hicon: HICON) -> Option<Icon> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;
        let cleanup = |info: &ICONINFO| {
            if !info.hbmColor.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
            }
            if !info.hbmMask.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
            }
        };
        if info.hbmColor.is_invalid() {
            cleanup(&info);
            return None;
        }
        let mut bm = BITMAP::default();
        if GetObjectW(HGDIOBJ(info.hbmColor.0), size_of::<BITMAP>() as i32, Some((&mut bm as *mut BITMAP).cast()))
            == 0
        {
            cleanup(&info);
            return None;
        }
        let (w, h) = (bm.bmWidth.max(1) as usize, bm.bmHeight.unsigned_abs().max(1) as usize);
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; w * h * 4];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, info.hbmColor, 0, h as u32, Some(bgra.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS);
        // Icons without an alpha channel need the AND mask to know what is transparent.
        let mut mask = Vec::new();
        if lines != 0 && bgra.chunks_exact(4).all(|px| px[3] == 0) && !info.hbmMask.is_invalid() {
            mask = vec![0u8; w * h * 4];
            let mut mbmi = bmi;
            GetDIBits(dc, info.hbmMask, 0, h as u32, Some(mask.as_mut_ptr().cast()), &mut mbmi, DIB_RGB_COLORS);
        }
        ReleaseDC(None, dc);
        cleanup(&info);
        if lines == 0 {
            return None;
        }
        let no_alpha = bgra.chunks_exact(4).all(|px| px[3] == 0);
        let mut rgba = Vec::with_capacity(w * h * 4);
        for (i, px) in bgra.chunks_exact(4).enumerate() {
            let a = if no_alpha {
                if mask.is_empty() || mask[i * 4] == 0 { 255 } else { 0 }
            } else {
                px[3]
            };
            rgba.extend_from_slice(&[px[2], px[1], px[0], a]);
        }
        Some(Icon { size: [w, h], rgba })
    }
}

use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHParseDisplayName,
    SHFILEINFOW, SHGFI_ICON, SHGFI_PIDL, SHGFI_SHELLICONSIZE, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;

#[derive(Clone)]
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

pub fn fit(b: Bitmap, px: u32) -> Bitmap {
    if b.w <= px && b.h <= px {
        return b;
    }
    let k = (px as f32 / b.w.max(b.h) as f32).min(1.0);
    let (ow, oh) = (
        ((b.w as f32 * k).round() as u32).max(1),
        ((b.h as f32 * k).round() as u32).max(1),
    );
    let (sx, sy) = (b.w as f32 / ow as f32, b.h as f32 / oh as f32);
    let mut out = vec![0u8; (ow * oh * 4) as usize];
    for y in 0..oh {
        let (y0, y1) = (y as f32 * sy, (y + 1) as f32 * sy);
        for x in 0..ow {
            let (x0, x1) = (x as f32 * sx, (x + 1) as f32 * sx);
            let mut acc = [0f32; 4];
            let mut wsum = 0f32;
            let mut yy = y0.floor() as u32;
            while (yy as f32) < y1 && yy < b.h {
                let wy = ((yy + 1) as f32).min(y1) - (yy as f32).max(y0);
                let mut xx = x0.floor() as u32;
                while (xx as f32) < x1 && xx < b.w {
                    let wx = ((xx + 1) as f32).min(x1) - (xx as f32).max(x0);
                    let w = wx * wy;
                    let i = ((yy * b.w + xx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += b.bgra[i + c] as f32 * w;
                    }
                    wsum += w;
                    xx += 1;
                }
                yy += 1;
            }
            let o = ((y * ow + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (acc[c] / wsum.max(1e-6)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Bitmap {
        w: ow,
        h: oh,
        bgra: out,
    }
}

static OVERRIDES: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> =
    std::sync::Mutex::new(None);

fn key(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

pub fn set_override(path: &str, image: Option<String>) {
    let mut g = OVERRIDES.lock().unwrap();
    let m = g.get_or_insert_with(Default::default);
    match image {
        Some(i) => {
            m.insert(key(path), i);
        }
        None => {
            m.remove(&key(path));
        }
    }
}

pub fn override_for(path: &str) -> Option<String> {
    OVERRIDES
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&key(path)).cloned())
}

pub fn is_themed(path: &str) -> bool {
    override_for(path).is_some() || crate::iconpack::lookup(path).is_some()
}

pub fn load(path: &str, px: i32) -> Option<Bitmap> {
    if let Some(img) = override_for(path) {
        if let Some(b) = crate::wic::decode_file_fit(&img, px as u32) {
            return Some(b);
        }
    }
    if let Some(img) = crate::iconpack::lookup(path) {
        if let Some(b) = crate::wic::decode_file_fit(&img, px as u32) {
            return Some(b);
        }
    }
    let target = path.split('?').next().unwrap_or(path);
    if let Some(id) = target.strip_prefix("shell:AppsFolder\\") {
        let absolute = format!("::{{4234D49B-0245-4DF3-B780-3893943456E1}}\\{id}");
        load_shell(&absolute, px)
            .or_else(|| load_shell(target, px))
            .or_else(|| load_shell_icon(&absolute, px))
            .or_else(|| load_shell_icon(target, px))
    } else {
        load_shell(target, px).or_else(|| load_shell_icon(target, px))
    }
}

/// Pixels of an icon handle owned by any process in this session (tray icons
/// arrive as 32-bit handles, sign-extended per WOW64 rules).
pub fn from_hicon(handle: u32, px: i32) -> Option<Bitmap> {
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO};
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(HICON(handle as i32 as isize as *mut _), &mut ii).ok()?;
        let dib = |hbmp: windows::Win32::Graphics::Gdi::HBITMAP| -> Option<(u32, u32, Vec<u8>)> {
            if hbmp.is_invalid() {
                return None;
            }
            let mut bm = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(hbmp.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut _ as *mut _),
            );
            if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
                return None;
            }
            let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut buf = vec![0u8; (w * h * 4) as usize];
            let dc = GetDC(None);
            let lines = GetDIBits(
                dc,
                hbmp,
                0,
                h,
                Some(buf.as_mut_ptr() as *mut _),
                &mut info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, dc);
            (lines != 0).then_some((w, h, buf))
        };
        let color = dib(ii.hbmColor);
        let mask = dib(ii.hbmMask);
        let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
        let (w, h, mut buf) = color?;
        if buf.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            // Legacy icon without alpha: opaque where the AND mask is black.
            let m = mask.filter(|(mw, mh, _)| *mw == w && *mh >= h);
            for (i, p) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                p[3] = match &m {
                    Some((_, _, mb)) if mb[i * 4] != 0 => 0,
                    _ => 255,
                };
                if p[3] == 0 {
                    p[0] = 0;
                    p[1] = 0;
                    p[2] = 0;
                }
            }
        }
        Some(fit(Bitmap { w, h, bgra: buf }, px.max(1) as u32))
    }
}

/// True when every visible pixel is grey (white/black template icons made for
/// a dark or light taskbar), i.e. the picture carries no brand colour.
pub fn is_monochrome(b: &Bitmap) -> bool {
    b.bgra
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 32)
        .all(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) < 24)
}

pub fn thumbnail(path: &str, px: i32) -> Option<Bitmap> {
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let hbmp = factory
            .GetImage(
                SIZE { cx: px, cy: px },
                SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(hbmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut _),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            return None;
        }
        let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            hbmp,
            0,
            h,
            Some(buf.as_mut_ptr() as *mut _),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        if lines == 0 {
            return None;
        }
        if buf.chunks_exact(4).all(|p| p[3] == 0) {
            for p in buf.chunks_exact_mut(4) {
                p[3] = 255;
            }
        }
        Some(Bitmap { w, h, bgra: buf })
    }
}

fn load_shell(path: &str, px: i32) -> Option<Bitmap> {
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let req = (px * 2).clamp(128, 256);
        let hbmp = factory
            .GetImage(
                SIZE { cx: req, cy: req },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;

        let mut bm = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(hbmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut _),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            return None;
        }
        let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            hbmp,
            0,
            h,
            Some(buf.as_mut_ptr() as *mut _),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        if lines == 0 || !buf.chunks_exact(4).any(|pixel| pixel[3] != 0) {
            return None;
        }
        Some(fit(Bitmap { w, h, bgra: buf }, px.max(1) as u32))
    }
}

fn load_shell_icon(path: &str, px: i32) -> Option<Bitmap> {
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;

    unsafe {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path), None, &mut pidl, 0, None).ok()?;
        let mut info = SHFILEINFOW::default();
        let result = SHGetFileInfoW(
            PCWSTR(pidl.cast()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_ICON | SHGFI_SHELLICONSIZE,
        );
        CoTaskMemFree(Some(pidl.cast()));
        if result == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let bitmap = (|| {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let source = factory.CreateBitmapFromHICON(info.hIcon).ok()?;
            let converter = factory.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &source,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
            let (mut w, mut h) = (0, 0);
            source.GetSize(&mut w, &mut h).ok()?;
            if w == 0 || h == 0 || w > 1024 || h > 1024 {
                return None;
            }
            let mut bgra = vec![0; (w * h * 4) as usize];
            converter
                .CopyPixels(std::ptr::null(), w * 4, &mut bgra)
                .ok()?;
            bgra.chunks_exact(4)
                .any(|pixel| pixel[3] != 0)
                .then(|| fit(Bitmap { w, h, bgra }, px.max(1) as u32))
        })();
        let _ = DestroyIcon(info.hIcon);
        bitmap
    }
}

pub struct Worker {
    pub requests: Sender<String>,
    pub results: Receiver<(String, Option<Bitmap>)>,
}

pub fn spawn_worker(px: i32, notify: impl Fn() + Send + 'static) -> Worker {
    let (req_tx, req_rx) = channel::<String>();
    let (res_tx, res_rx) = channel();
    std::thread::spawn(move || {
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
        while let Ok(path) = req_rx.recv() {
            let bmp = load(&path, px);
            if res_tx.send((path, bmp)).is_err() {
                break;
            }
            notify();
        }
        if com {
            unsafe { CoUninitialize() };
        }
    });
    Worker {
        requests: req_tx,
        results: res_rx,
    }
}

#[cfg(test)]
mod hicon_tests {
    #[test]
    fn system_icon_converts_to_visible_pixels() {
        use windows::Win32::UI::WindowsAndMessaging::{LoadIconW, IDI_APPLICATION};
        let h = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap();
        let b = super::from_hicon(h.0 as usize as u32, 24).expect("bitmap");
        assert!(b.w > 0 && b.w <= 24 && b.h <= 24);
        assert!(b.bgra.chunks(4).any(|p| p[3] > 0), "some pixels opaque");
        assert!(b.bgra.chunks(4).any(|p| p[3] == 0), "corners transparent");
        assert!(super::from_hicon(0, 24).is_none());
        let px = |c: [u8; 4]| super::Bitmap {
            w: 2,
            h: 1,
            bgra: [c, [0, 0, 0, 0]].concat(),
        };
        assert!(super::is_monochrome(&px([240, 240, 240, 255])));
        assert!(!super::is_monochrome(&px([40, 90, 220, 255])));
    }
}

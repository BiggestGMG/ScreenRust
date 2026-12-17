//! Capture, drawing, encoding and clipboard. No window state in here.
use std::{path::Path, ptr::null, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, Graphics::GdiPlus::*, System::DataExchange::*,
};
use windows_sys::core::GUID;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// An owned GDI bitmap.
pub struct Bitmap {
    pub h: HBITMAP,
    pub w: i32,
    pub ht: i32,
}

// SAFETY: GDI bitmap handles are valid on every thread, and `Bitmap` owns its handle.
unsafe impl Send for Bitmap {}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.h) };
    }
}

impl Bitmap {
    pub fn new(w: i32, ht: i32) -> Bitmap {
        unsafe {
            let screen = GetDC(null_mut());
            let h = CreateCompatibleBitmap(screen, w, ht);
            ReleaseDC(null_mut(), screen);
            Bitmap { h, w, ht }
        }
    }

    /// Run `f` with a memory DC that has this bitmap selected.
    pub fn draw<R>(&self, f: impl FnOnce(HDC) -> R) -> R {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let old = SelectObject(dc, self.h);
            let r = f(dc);
            SelectObject(dc, old);
            DeleteDC(dc);
            r
        }
    }

    pub fn blit_to(&self, dst: HDC, x: i32, y: i32, src: RECT) {
        self.draw(|dc| unsafe {
            BitBlt(dst, x, y, src.right - src.left, src.bottom - src.top, dc, src.left, src.top, SRCCOPY);
        });
    }

    pub fn crop(&self, r: RECT) -> Bitmap {
        let out = Bitmap::new(r.right - r.left, r.bottom - r.top);
        out.draw(|dc| self.blit_to(dc, 0, 0, r));
        out
    }

    pub fn copy(&self) -> Bitmap {
        self.crop(RECT { left: 0, top: 0, right: self.w, bottom: self.ht })
    }

    /// Crop to the lasso's bounding box; pixels outside the lasso become white.
    pub fn crop_polygon(&self, pts: &[POINT]) -> Option<Bitmap> {
        let r = clamp(bounds(pts)?, self.w, self.ht)?;
        let out = Bitmap::new(r.right - r.left, r.bottom - r.top);
        let local: Vec<POINT> = pts.iter().map(|p| POINT { x: p.x - r.left, y: p.y - r.top }).collect();
        out.draw(|dc| unsafe {
            PatBlt(dc, 0, 0, out.w, out.ht, WHITENESS);
            let rgn = CreatePolygonRgn(local.as_ptr(), local.len() as i32, WINDING);
            SelectClipRgn(dc, rgn);
            self.blit_to(dc, 0, 0, r);
            SelectClipRgn(dc, null_mut());
            DeleteObject(rgn);
        });
        Some(out)
    }
}

pub fn bounds(pts: &[POINT]) -> Option<RECT> {
    let first = pts.first()?;
    let mut r = RECT { left: first.x, top: first.y, right: first.x, bottom: first.y };
    for p in pts {
        r.left = r.left.min(p.x);
        r.top = r.top.min(p.y);
        r.right = r.right.max(p.x);
        r.bottom = r.bottom.max(p.y);
    }
    Some(r)
}

/// Intersect with (0,0,w,h); None when nothing is left.
pub fn clamp(r: RECT, w: i32, h: i32) -> Option<RECT> {
    let c = RECT { left: r.left.max(0), top: r.top.max(0), right: r.right.min(w), bottom: r.bottom.min(h) };
    (c.right > c.left && c.bottom > c.top).then_some(c)
}

pub fn capture(x: i32, y: i32, w: i32, h: i32) -> Bitmap {
    let out = Bitmap::new(w, h);
    out.draw(|dc| unsafe {
        let screen = GetDC(null_mut());
        BitBlt(dc, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT);
        ReleaseDC(null_mut(), screen);
    });
    out
}

pub fn gdiplus_start() {
    unsafe {
        let mut token = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..std::mem::zeroed() };
        GdiplusStartup(&mut token, &input, null_mut());
    }
}

/// Save as PNG, JPEG or GIF, chosen by the file extension.
pub fn save(bmp: &Bitmap, path: &Path) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    // Built-in GDI+ encoder CLSIDs differ only in the first field.
    let id = match ext.as_deref() {
        Some("jpg" | "jpeg") => 0x557cf401,
        Some("gif") => 0x557cf402,
        _ => 0x557cf406,
    };
    let clsid = GUID { data1: id, data2: 0x1a04, data3: 0x11d3, data4: [0x9a, 0x73, 0, 0, 0xf8, 0x1e, 0xf3, 0x2e] };
    let file = wide(&path.to_string_lossy());
    unsafe {
        let mut img = null_mut();
        let made = GdipCreateBitmapFromHBITMAP(bmp.h, null_mut(), &mut img);
        if made != Ok {
            return Err(format!("GDI+ error {made}"));
        }
        let saved = GdipSaveImageToFile(img.cast(), file.as_ptr(), &clsid, null());
        GdipDisposeImage(img.cast());
        if saved != Ok {
            return Err(format!("Could not write {} (GDI+ error {saved})", path.display()));
        }
    }
    Result::Ok(())
}

/// Read an image file (PNG, JPEG, GIF, BMP or TIFF).
pub fn load(path: &Path) -> Result<Bitmap, String> {
    let file = wide(&path.to_string_lossy());
    let fail = || format!("Could not open {}", path.display());
    unsafe {
        let mut img = null_mut();
        if GdipCreateBitmapFromFile(file.as_ptr(), &mut img) != Ok {
            return Err(fail());
        }
        let (mut w, mut h, mut bmp) = (0, 0, null_mut());
        GdipGetImageWidth(img.cast(), &mut w);
        GdipGetImageHeight(img.cast(), &mut h);
        // Transparent areas come out white.
        let made = GdipCreateHBITMAPFromBitmap(img, &mut bmp, 0xFFFF_FFFF);
        GdipDisposeImage(img.cast());
        if made != Ok {
            return Err(fail());
        }
        Result::Ok(Bitmap { h: bmp, w: w as i32, ht: h as i32 })
    }
}

pub fn to_clipboard(owner: HWND, bmp: &Bitmap) -> bool {
    const CF_BITMAP: u32 = 2;
    let copy = bmp.copy();
    unsafe {
        // Another program can hold the clipboard for a moment.
        for _ in 0..10 {
            if OpenClipboard(owner) != 0 {
                EmptyClipboard();
                let ok = !SetClipboardData(CF_BITMAP, copy.h).is_null();
                CloseClipboard();
                if ok {
                    std::mem::forget(copy); // the clipboard owns it now
                }
                return ok;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    #[test]
    fn clamp_to_the_image() {
        let r = clamp(bounds(&[pt(-5, 10), pt(50, 500)]).unwrap(), 40, 100).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 10, 40, 100));
        assert!(clamp(bounds(&[pt(3, 3)]).unwrap(), 40, 40).is_none());
    }

    #[test]
    fn capture_lasso_encode_and_reload() {
        gdiplus_start();
        let shot = capture(0, 0, 64, 48);
        let tri = shot.crop_polygon(&[pt(0, 0), pt(40, 0), pt(0, 30)]).unwrap();
        assert_eq!((tri.w, tri.ht), (40, 30));
        assert_eq!(tri.draw(|dc| unsafe { GetPixel(dc, 39, 29) }), 0xFF_FF_FF);
        for (name, magic) in [("t.png", &b"\x89PNG"[..]), ("t.jpg", b"\xff\xd8"), ("t.gif", b"GIF8")] {
            let path = std::env::temp_dir().join(format!("screenrust-{}-{name}", std::process::id()));
            save(&tri, &path).unwrap();
            assert!(std::fs::read(&path).unwrap().starts_with(magic), "{name}");
            let back = load(&path).unwrap();
            assert_eq!((back.w, back.ht), (40, 30), "{name}");
            std::fs::remove_file(path).unwrap();
        }
        assert!(load(Path::new("no-such-file.png")).is_err());
    }
}

//! Capture a la demande via GDI : BitBlt de l'ecran, BitBlt de fenetre,
//! PrintWindow.
//!
//! Limites connues :
//! - BitBlt/GetWindowDC d'une fenetre NOREDIRECTIONBITMAP (gpui, DirectComposition)
//!   renvoie du noir ou du contenu perime : la fenetre n'a pas de surface
//!   redirigee a copier. DXGI duplication est alors obligatoire.
//! - PrintWindow avec PW_RENDERFULLCONTENT (2) demande a la fenetre de se
//!   redrawer elle-meme : marche sur la plupart des apps classiques, coute
//!   plus cher qu'un BitBlt.
//! - GetDC(NULL) couvre tout le bureau virtuel : coordinates physiques,
//!   origine possible negative (moniteurs a gauche du primaire).
//!
//! NB : PrintWindow n'est pas dans les bindings windows 0.101 -> declaration
//! manuelle en extern "system" (signature winuser.h).

use anyhow::{Context, Result};
use windows::Win32::Foundation::{GetLastError, HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

/// Grab reutilisable d'une region de l'ecran (BitBlt + GetDIBits, BGRA 32 bits).
pub struct ScreenGrab {
    screen_dc: HDC,
    mem_dc: HDC,
    bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bmpinfo: BITMAPINFO,
    buffer: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl ScreenGrab {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let screen_dc = unsafe { GetDC(None) };
        let mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
        if mem_dc == HDC::default() {
            return Err(gdi_err("CreateCompatibleDC"));
        }
        let bmp = unsafe { CreateCompatibleBitmap(screen_dc, width as i32, height as i32) };
        if bmp == HBITMAP::default() {
            return Err(gdi_err("CreateCompatibleBitmap"));
        }
        let old_bmp = unsafe { SelectObject(mem_dc, HGDIOBJ(bmp.0)) };

        Ok(Self {
            screen_dc,
            mem_dc,
            bmp,
            old_bmp,
            bmpinfo: make_bmpinfo(width, height),
            buffer: vec![0u8; width as usize * 4 * height as usize],
            width,
            height,
        })
    }

    /// BitBlt de la region (x, y) de l'ecran (coordinates physiques du bureau
    /// virtuel) puis GetDIBits vers le buffer interne. Renvoie une copie BGRA.
    pub fn grab_region(&mut self, x: i32, y: i32) -> Result<Vec<u8>> {
        unsafe {
            BitBlt(
                self.mem_dc, 0, 0, self.width as i32, self.height as i32,
                Some(self.screen_dc), x, y, SRCCOPY,
            ).context("BitBlt")?;
            let lines = GetDIBits(
                self.mem_dc, self.bmp, 0, self.height,
                Some(self.buffer.as_mut_ptr() as *mut core::ffi::c_void),
                &mut self.bmpinfo, DIB_RGB_COLORS,
            );
            if lines == 0 {
                return Err(gdi_err("GetDIBits"));
            }
        }
        Ok(self.buffer.clone())
    }
}

impl Drop for ScreenGrab {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.old_bmp);
            DeleteObject(HGDIOBJ(self.bmp.0));
            DeleteDC(self.mem_dc);
            ReleaseDC(None, self.screen_dc);
        }
    }
}

/// Grab d'une fenetre via BitBlt de son DC fenetre (rectentree incluse).
/// Renvoie du noir/perime pour les fenetres NOREDIRECTIONBITMAP.
pub fn bitblt_window(hwnd: HWND) -> Result<Vec<u8>> {
    unsafe {
        let (w, h) = window_size(hwnd)?;
        let screen_dc = GetDC(None);
        let wdc = GetWindowDC(Some(hwnd));
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmp = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
        let old = SelectObject(mem_dc, HGDIOBJ(bmp.0));
        let mut buffer = vec![0u8; w as usize * 4 * h as usize];
        let mut bmpinfo = make_bmpinfo(w, h);

        BitBlt(mem_dc, 0, 0, w as i32, h as i32, Some(wdc), 0, 0, SRCCOPY)?;
        GetDIBits(
            mem_dc, bmp, 0, h,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmpinfo, DIB_RGB_COLORS,
        );

        SelectObject(mem_dc, old);
        DeleteObject(HGDIOBJ(bmp.0));
        DeleteDC(mem_dc);
        ReleaseDC(Some(hwnd), wdc);
        ReleaseDC(None, screen_dc);
        Ok(buffer)
    }
}

/// Grab d'une fenetre via PrintWindow. `render_full_content` = PW_RENDERFULLCONTENT
/// (2) : force le redraw complet, necessaire pour les apps DWM-compositees.
pub fn print_window(hwnd: HWND, render_full_content: bool) -> Result<Vec<u8>> {
    unsafe {
        let (w, h) = window_size(hwnd)?;
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmp = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
        let old = SelectObject(mem_dc, HGDIOBJ(bmp.0));
        let mut buffer = vec![0u8; w as usize * 4 * h as usize];
        let mut bmpinfo = make_bmpinfo(w, h);

        let flags = if render_full_content { 2u32 } else { 0u32 };
        let ok = PrintWindow(hwnd, mem_dc, flags);
        if !ok.as_bool() {
            return Err(gdi_err("PrintWindow"));
        }
        GetDIBits(
            mem_dc, bmp, 0, h,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmpinfo, DIB_RGB_COLORS,
        );

        SelectObject(mem_dc, old);
        DeleteObject(HGDIOBJ(bmp.0));
        DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        Ok(buffer)
    }
}

#[link(name = "User32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> windows::core::BOOL;
}

fn window_size(hwnd: HWND) -> Result<(u32, u32)> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.context("GetWindowRect")?;
    let w = (rect.right - rect.left).max(0) as u32;
    let h = (rect.bottom - rect.top).max(0) as u32;
    if w == 0 || h == 0 {
        anyhow::bail!("fenetre de taille nulle");
    }
    Ok((w, h))
}

fn make_bmpinfo(w: u32, h: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [RGBQUAD::default(); 1],
    }
}

fn gdi_err(what: &str) -> anyhow::Error {
    anyhow::anyhow!("{what} a echoue (GetLastError={})", unsafe { GetLastError() })
}

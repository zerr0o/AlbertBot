//! Bench capture a la demande : DXGI desktop duplication vs GDI BitBlt.
//!
//! Usage :
//!   cargo run --release --bin bench-capture -- --frames 30 --out ../../spikes/io/capture_dxgi.json
//!
//! Protocole :
//! - DXGI : une fenetre "blink" 32x32 topmost change de contenu a chaque
//!   iteration (present DWM garanti) ; on mesure acquire -> copie staging
//!   (region rognee) -> Map + copie lignes CPU -> ReleaseFrame.
//! - GDI : BitBlt d'une region de l'ecran + GetDIBits, buffer reutilise.
//! - Capture fenetre : BitBlt vs PrintWindow sur une fenetre de test.
//!
//! Regions mesurees : 1920x1080 et 1280x720 (tailles produit), rognees en
//! (0,0) du moniteur primaire.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use spike_io::capture_dxgi::{self, DesktopDup};
use spike_io::capture_gdi::{self, ScreenGrab};
use spike_io::Timer;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_PAINT_C: u32 = 0x000F;
const WM_ERASEBKGND_C: u32 = 0x0014;
const WM_PRINT_C: u32 = 0x031C;

// ---------------------------------------------------------------------------
// Fenetre blink (declenche un present DWM pour la duplication DXGI)
// ---------------------------------------------------------------------------

static BLINK_DARK: AtomicBool = AtomicBool::new(true);
static BLINK_HWND: std::sync::atomic::AtomicPtr<core::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

unsafe extern "system" fn blink_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT_C => {
            let mut ps = core::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);
            let dark = BLINK_DARK.load(Ordering::Relaxed);
            let mut rect = RECT::default();
            GetClientRect(hwnd, &mut rect);
            let brush = CreateSolidBrush(COLORREF(if dark { 0x00000000 } else { 0x00FFFFFF }));
            FillRect(hdc, &rect, brush);
            DeleteObject(HGDIOBJ(brush.0));
            EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND_C => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn create_blink_window(x: i32, y: i32) -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("SpikeIoBlink");
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(blink_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: HINSTANCE(hinstance.0),
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: Default::default(),
            lpszClassName: class_name,
            hIconSm: Default::default(),
        };
        if RegisterClassExW(&wc) == 0 {
            anyhow::bail!("RegisterClassExW blink");
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name,
            w!(""),
            WS_POPUP,
            x, y, 32, 32,
            None, None, Some(HINSTANCE(hinstance.0)), None,
        )?;
        ShowWindow(hwnd, SW_SHOWNORMAL);
        BLINK_HWND.store(hwnd.0, std::sync::atomic::Ordering::Relaxed);
        Ok(hwnd)
    }
}

fn trigger_blink() {
    unsafe {
        BLINK_DARK.store(!BLINK_DARK.load(Ordering::Relaxed), Ordering::Relaxed);
        let hwnd = HWND(BLINK_HWND.load(std::sync::atomic::Ordering::Relaxed));
        if !hwnd.0.is_null() {
            InvalidateRect(Some(hwnd), None, true);
            UpdateWindow(hwnd);
        }
    }
}

// ---------------------------------------------------------------------------
// Fenetre de test pour la capture fenetre (BitBlt / PrintWindow)
// ---------------------------------------------------------------------------

unsafe extern "system" fn target_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT_C => {
            let mut ps = core::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);
            paint_content(hdc, hwnd);
            EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_PRINT_C => {
            // PrintWindow dessine dans le DC fourni en LPARAM.
            let hdc = HDC(lp.0 as *mut _);
            paint_content(hdc, hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND_C => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn paint_content(hdc: HDC, hwnd: HWND) {
    let mut rect = RECT::default();
    GetClientRect(hwnd, &mut rect);
    let white = CreateSolidBrush(COLORREF(0x00FFFFFF));
    FillRect(hdc, &rect, white);
    let blue = CreateSolidBrush(COLORREF(0x00AA5500)); // orange BGR
    let half_w = (rect.right / 2).max(1);
    let half_h = (rect.bottom / 2).max(1);
    FillRect(hdc, &RECT { left: 0, top: 0, right: half_w, bottom: half_h }, blue);
    let green = CreateSolidBrush(COLORREF(0x0000AA00));
    FillRect(hdc, &RECT { left: half_w, top: half_h, right: rect.right, bottom: rect.bottom }, green);
    DeleteObject(HGDIOBJ(white.0));
    DeleteObject(HGDIOBJ(blue.0));
    DeleteObject(HGDIOBJ(green.0));
}

fn create_target_window(x: i32, y: i32, w: i32, h: i32) -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("SpikeIoTarget");
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(target_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: HINSTANCE(hinstance.0),
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: Default::default(),
            lpszClassName: class_name,
            hIconSm: Default::default(),
        };
        if RegisterClassExW(&wc) == 0 {
            anyhow::bail!("RegisterClassExW target");
        }
        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!("spike-io capture target"),
            WS_OVERLAPPEDWINDOW,
            x, y, w, h,
            None, None, Some(HINSTANCE(hinstance.0)), None,
        )?;
        ShowWindow(hwnd, SW_SHOWNORMAL);
        UpdateWindow(hwnd);
        Ok(hwnd)
    }
}


/// Echappement minimal pour chaines embarquees dans le JSON.
fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Statistiques
// ---------------------------------------------------------------------------

fn stats_us(samples: &mut [u64]) -> String {
    if samples.is_empty() {
        return "{}".into();
    }
    samples.sort_unstable();
    let n = samples.len();
    let p = |q: f64| -> u64 {
        let idx = ((q * (n as f64 - 1.0)).round()) as usize;
        samples[idx.min(n - 1)]
    };
    let mean: f64 = samples.iter().map(|&v| v as f64).sum::<f64>() / n as f64;
    format!(
        "{{\"p50_us\": {:.1}, \"p95_us\": {:.1}, \"min_us\": {:.1}, \"max_us\": {:.1}, \"mean_us\": {:.1}, \"n\": {}}}",
        p(0.50) as f64 / 1000.0,
        p(0.95) as f64 / 1000.0,
        samples[0] as f64 / 1000.0,
        samples[n - 1] as f64 / 1000.0,
        mean / 1000.0,
        n
    )
}

fn non_black_ratio(buf: &[u8]) -> f64 {
    if buf.is_empty() {
        return 0.0;
    }
    let mut nonblack = 0usize;
    for px in buf.chunks_exact(4) {
        if px[0] != 0 || px[1] != 0 || px[2] != 0 {
            nonblack += 1;
        }
    }
    nonblack as f64 / (buf.len() / 4) as f64
}

// ---------------------------------------------------------------------------
// Benchs
// ---------------------------------------------------------------------------

fn bench_dxgi(frames: usize, sizes: &[(u32, u32)], primary: &capture_dxgi::OutputInfo) -> Result<String> {
    let mut out = String::new();
    let timer = Timer::new();
    let mut dup = DesktopDup::new(primary.output_index).context("DesktopDup::new")?;
    let blink = create_blink_window(primary.left + 8, primary.top + 8)?;
    println!("blink hwnd={:?}", blink);

    // Warmup : 3 cycles.
    for _ in 0..3 {
        trigger_blink();
        if dup.acquire(1000).is_ok() {
            let _ = dup.copy_region(None);
            let _ = dup.read_staging(None);
            let _ = dup.release_frame();
        }
    }

    for &(w, h) in sizes {
        let mut acquire_s = Vec::new();
        let mut copy_s = Vec::new();
        let mut map_s = Vec::new();
        let mut total_s = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut black_frames = 0;

        for i in 0..frames {
            trigger_blink();
            let region = Some((0, 0, w, h));
            let t0 = timer.now_ns();
            match dup.acquire(1000) {
                Ok(_) => {}
                Err(e) => {
                    errors.push(format!("frame {i}: acquire: {e}"));
                    let _ = dup.release_frame();
                    continue;
                }
            }
            let t1 = timer.now_ns();
            if let Err(e) = dup.copy_region(region) {
                errors.push(format!("frame {i}: copy: {e}"));
                let _ = dup.release_frame();
                continue;
            }
            let t2 = timer.now_ns();
            let buf = match dup.read_staging(region) {
                Ok(b) => b,
                Err(e) => {
                    errors.push(format!("frame {i}: map: {e}"));
                    let _ = dup.release_frame();
                    continue;
                }
            };
            let t3 = timer.now_ns();
            let _ = dup.release_frame();

            acquire_s.push(t1 - t0);
            copy_s.push(t2 - t1);
            map_s.push(t3 - t2);
            total_s.push(t3 - t0);
            if non_black_ratio(&buf) < 0.01 {
                black_frames += 1;
            }
        }

        out.push_str(&format!(
            "    {{\"w\": {w}, \"h\": {h}, \"frames\": {frames}, \"black_frames\": {black_frames},\n\
             \"acquire\": {a},\n\"copy_to_staging\": {c},\n\"map_readback\": {m},\n\"total\": {t},\n\
             \"errors\": [{errs}]\n}}",
            a = stats_us(&mut acquire_s),
            c = stats_us(&mut copy_s),
            m = stats_us(&mut map_s),
            t = stats_us(&mut total_s),
            errs = errors.iter().map(|e| format!("\"{}\"", json_escape(e))).collect::<Vec<_>>().join(", ")
        ));
        if (w, h) != *sizes.last().unwrap() {
            out.push_str(",\n");
        } else {
            out.push('\n');
        }
    }
    unsafe { DestroyWindow(blink) };
    Ok(out)
}

fn bench_gdi(frames: usize, sizes: &[(u32, u32)]) -> Result<String> {
    let mut out = String::new();
    let timer = Timer::new();
    for &(w, h) in sizes {
        let t_new = timer.now_ns();
        let mut grab = ScreenGrab::new(w, h).context("ScreenGrab::new")?;
        let creation_ns = timer.now_ns() - t_new;

        // Warmup.
        for _ in 0..2 {
            grab.grab_region(0, 0)?;
        }

        let mut total_s = Vec::new();
        let mut black_frames = 0;
        for _ in 0..frames {
            let t0 = timer.now_ns();
            let buf = grab.grab_region(0, 0)?;
            let t1 = timer.now_ns();
            total_s.push(t1 - t0);
            if non_black_ratio(&buf) < 0.01 {
                black_frames += 1;
            }
        }
        drop(grab);

        out.push_str(&format!(
            "    {{\"w\": {w}, \"h\": {h}, \"frames\": {frames}, \"black_frames\": {black_frames},\n\
             \"creation_once\": {{\"us\": {:.1}}},\n\"bitblt_getdibits\": {t}}}\n",
            creation_ns as f64 / 1000.0,
            t = stats_us(&mut total_s)
        ));
        if (w, h) != *sizes.last().unwrap() {
            out.push_str(",\n");
        }
    }
    Ok(out)
}

fn bench_window(frames: usize) -> Result<String> {
    let hwnd = create_target_window(200, 200, 480, 320)?;
    let timer = Timer::new();
    let mut bitblt_s = Vec::new();
    let mut pw_full_s = Vec::new();
    let mut pw_plain_s = Vec::new();
    let mut ratio_bitblt = 0.0;
    let mut ratio_pw = 0.0;

    for _ in 0..frames {
        let t0 = timer.now_ns();
        let buf = capture_gdi::bitblt_window(hwnd)?;
        let t1 = timer.now_ns();
        bitblt_s.push(t1 - t0);
        ratio_bitblt = non_black_ratio(&buf);

        let t2 = timer.now_ns();
        let buf2 = capture_gdi::print_window(hwnd, true)?;
        let t3 = timer.now_ns();
        pw_full_s.push(t3 - t2);
        ratio_pw = non_black_ratio(&buf2);

        let t4 = timer.now_ns();
        let _ = capture_gdi::print_window(hwnd, false)?;
        let t5 = timer.now_ns();
        pw_plain_s.push(t5 - t4);
    }

    unsafe { DestroyWindow(hwnd) };
    Ok(format!(
        "  \"window_capture\": {{\"frames\": {frames},\n\
         \"bitblt_window\": {b}, \"bitblt_nonblack\": {rb:.3},\n\
         \"printwindow_fullcontent\": {p}, \"printwindow_nonblack\": {rp:.3},\n\
         \"printwindow_plain\": {pp}}}",
        b = stats_us(&mut bitblt_s),
        rb = ratio_bitblt,
        p = stats_us(&mut pw_full_s),
        rp = ratio_pw,
        pp = stats_us(&mut pw_plain_s),
    ))
}

// ---------------------------------------------------------------------------

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str, default: &str| -> String {
        args.iter().position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
            .unwrap_or_else(|| default.into())
    };
    let frames: usize = arg("--frames", "30").parse().unwrap();
    let out_path = arg("--out", "../../spikes/io/capture_bench.json");
    let monitor_arg: Option<u32> = arg("--monitor", "").parse().ok();

    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
        .ok();

    let outputs = capture_dxgi::list_outputs().expect("list_outputs");
    println!("outputs enumerés :");
    for o in &outputs {
        println!("  [{}] {} {}x{} @({},{}) attached={}", o.output_index, o.device_name,
                 o.width, o.height, o.left, o.top, o.attached);
    }
    let primary = monitor_arg
        .and_then(|i| outputs.iter().find(|o| o.output_index == i).cloned())
        .or_else(|| outputs.iter().find(|o| o.left == 0 && o.top == 0 && o.attached).cloned())
        .expect("moniteur primaire introuvable");
    println!("primaire choisi : [{}] {}", primary.output_index, primary.device_name);

    let sizes: [(u32, u32); 2] = [(1920, 1080), (1280, 720)];

    let mut json = String::new();
    json.push_str("{\n");
    json.push_str(&format!(
        "  \"spike\": \"capture_latency_on_demand\",\n  \"frames_per_mode\": {frames},\n\
         \"monitor\": {{\"index\": {}, \"device_name\": \"{}\", \"width\": {}, \"height\": {}}},\n",
        primary.output_index, json_escape(&primary.device_name), primary.width, primary.height
    ));

    match bench_dxgi(frames, &sizes, &primary) {
        Ok(s) => json.push_str(&format!("  \"dxgi_desktop_duplication\": [\n{s}  ],\n")),
        Err(e) => json.push_str(&format!("  \"dxgi_desktop_duplication\": {{\"error\": \"{e}\"}},\n")),
    }

    match bench_gdi(frames, &sizes) {
        Ok(s) => json.push_str(&format!("  \"gdi_bitblt_screen\": [\n{s}  ],\n")),
        Err(e) => json.push_str(&format!("  \"gdi_bitblt_screen\": {{\"error\": \"{e}\"}},\n")),
    }

    match bench_window(frames / 3) {
        Ok(s) => json.push_str(&s),
        Err(e) => json.push_str(&format!("  \"window_capture\": {{\"error\": \"{e}\"}}")),
    }
    json.push_str("\n}\n");

    if let Some(dir) = std::path::Path::new(&out_path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&out_path, &json).expect("ecrit JSON");
    println!("JSON ecrit : {out_path}");
    println!("{json}");
}

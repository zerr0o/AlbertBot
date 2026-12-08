//! Dump d'une frame DXGI complete (ou rognee) en BGRA brut + meta JSON.
//!
//! Usage :
//!   cargo run --release --bin dump-frame -- --out ../../spikes/io/frames/primary.bgra
//!        [--monitor 0] [--crop x,y,w,h]
//!
//! Pour le grounding : capture de l'ecran reel, conversion/resize cote Python
//! (PIL), puis appel vision basalt.

use anyhow::{Context, Result};
use spike_io::capture_dxgi::DesktopDup;
use spike_io::Timer;
use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;

static NUDGE_DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

unsafe extern "system" fn nudge_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Alterne noir/blanc : chaque bascule force un present DWM pour que
    // AcquireNextFrame renvoie une frame non vide meme si l'ecran est statique.
    match msg {
        0x000F => {
            let mut ps = unsafe { core::mem::zeroed::<PAINTSTRUCT>() };
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rect = core::mem::zeroed::<RECT>();
            GetClientRect(hwnd, &mut rect);
            let color = if NUDGE_DARK.load(std::sync::atomic::Ordering::Relaxed) {
                0x00000000
            } else {
                0x00FFFFFF
            };
            let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(color));
            FillRect(hdc, &rect, brush);
            DeleteObject(HGDIOBJ(brush.0));
            EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        0x0014 => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn nudge_toggle(hwnd: HWND) {
    unsafe {
        NUDGE_DARK.store(!NUDGE_DARK.load(std::sync::atomic::Ordering::Relaxed),
                       std::sync::atomic::Ordering::Relaxed);
        InvalidateRect(Some(hwnd), None, true);
        UpdateWindow(hwnd);
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dump-frame: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str, default: &str| -> String {
        args.iter().position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
            .unwrap_or_else(|| default.into())
    };
    let out_path = arg("--out", "../../spikes/io/frames/dump.bgra");
    let monitor: u32 = arg("--monitor", "0").parse().unwrap();
    let crop: Option<(u32, u32, u32, u32)> = {
        let s = arg("--crop", "");
        if s.is_empty() {
            None
        } else {
            let parts: Vec<u32> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            if parts.len() != 4 {
                eprintln!("--crop attend x,y,w,h");
                std::process::exit(2);
            }
            Some((parts[0], parts[1], parts[2], parts[3]))
        }
    };

    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.ok();

    // position de la sortie choisie (pour que l'appelant sache sur quel
    // moniteur physical se trouve la frame)
    let outputs = spike_io::capture_dxgi::list_outputs().unwrap_or_default();
    let (mon_left, mon_top) = outputs
        .iter()
        .find(|o| o.output_index == monitor)
        .map(|o| (o.left, o.top))
        .unwrap_or((0, 0));

    let mut dup = DesktopDup::new(monitor).context("DesktopDup::new")?;
    let (w_out, h_out) = (dup.width, dup.height);

    // Fenetre 1x1 pour forcer un present (coin haut-gauche, a peine visible).
    let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    let class_name = w!("SpikeIoNudge");
    let wc = WNDCLASSEXW {
        cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
        style: Default::default(),
        lpfnWndProc: Some(nudge_proc),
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
    unsafe {
        RegisterClassExW(&wc);
        let nudge = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name,
            w!(""),
            WS_POPUP,
            8, 8, 32, 32,
            None, None, Some(windows::Win32::Foundation::HINSTANCE(hinstance.0)), None,
        )?;
        ShowWindow(nudge, SW_SHOWNORMAL);
        nudge_toggle(nudge);

        // Acquire avec retry : une frame "vide" (LastPresentTime == 0) se
        // copie en noir ; on bascule la fenetre et on re-acquiere.
        let timer = Timer::new();
        let t0 = timer.now_ns();
        let mut info = dup.acquire(2000).context("acquire frame (ecran statique ?)")?;
        let mut tries = 0;
        while info.LastPresentTime == 0 && tries < 10 {
            dup.release_frame()?;
            std::thread::sleep(std::time::Duration::from_millis(20));
            nudge_toggle(nudge);
            info = dup.acquire(1000).context("re-acquire")?;
            tries += 1;
        }
        let t1 = timer.now_ns();
        dup.copy_region(crop)?;
        let buf = dup.read_staging(crop)?;
        dup.release_frame()?;
        let t2 = timer.now_ns();
        DestroyWindow(nudge);

        if let Some(dir) = std::path::Path::new(&out_path).parent() {
            std::fs::create_dir_all(dir).ok();
        }
        std::fs::write(&out_path, &buf).context("ecrit BGRA")?;

        let (cw, ch) = match crop {
            Some((_, _, cw, ch)) => (cw, ch),
            None => (w_out, h_out),
        };
        let meta = format!(
            "{{\"source\": \"dxgi_desktop_duplication\", \"monitor_index\": {monitor},\n\
             \"output_size\": [{w_out}, {h_out}], \"monitor_origin\": [{mon_left}, {mon_top}],\n\
             \"crop\": [{}, {}, {}, {}],\n\
             \"format\": \"BGRA32 top-down\", \"acquire_ms\": {:.3}, \"read_ms\": {:.3}, \"empty_frame_retries\": {tries}}}\n",
            cw, ch, cw, ch,
            (t1 - t0) as f64 / 1e6, (t2 - t1) as f64 / 1e6,
        );
        std::fs::write(format!("{out_path}.meta.json"), meta)?;
        println!("dump ecrit : {out_path} ({cw}x{ch}, acquire {:.2} ms)", (t1 - t0) as f64 / 1e6);
    }
    Ok(())
}

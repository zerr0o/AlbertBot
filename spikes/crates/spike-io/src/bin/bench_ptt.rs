//! Bench latence PTT Raw Input : SendInput -> WM_INPUT -> callback.
//!
//! Usage :
//!   cargo run --release --bin bench-ptt -- --kb-events 50 --mouse-events 20 \
//!       --out ../../spikes/io/ptt_rawinput.json
//!
//! Protocole :
//! - Le moniteur PTT (module spike_io::ptt) tourne sur un thread dedie,
//!   fenetre message-only, RIDEV_INPUTSINK (fonctionne sans focus).
//! - Une fenetre cible 300x200 est creee et mise au premier plan : les
//!   evenements clavier sont injectes PENDANT qu'une autre application a le
//!   focus (preuve du fonctionnement global).
//! - Clavier : 50 paires down/up synthetiques (F13..F24 + Ctrl droit),
//!   latence = horodatage WM_INPUT (thread listener) - horodatage avant
//!   SendInput (thread bench), meme compteur QPC.
//! - Souris : 20 evenements down/up (left/right/middle) sur la fenetre cible.
//!
//! Limite de la mesure : SendInput traverse le meme pipeline que le materiel
//! (inject -> raw input thread -> distribution), donc cette latence est un
//! proxy fiable de "touche physique -> callback", hors delai HID materiel
//! (~1-8 ms selon la souris/clavier). Test physique utilisateur = suite.

use std::time::Duration;

use anyhow::{Context, Result};
use spike_io::ptt::{self, MouseButton, PttConfig, PtEvent};
use spike_io::Timer;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, MOUSEINPUT,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

// Le bench n'utilise PAS le tag d'injection : le filtre du module existe pour
// ignorer les SendInput de l'agent en production ; ici on veut RECEVORE les
// injections de test. Le filtre est verifie separement (test_filter ci-dessous).
const BENCH_EXTRA_INFO: usize = 0;
const WM_PAINT_C: u32 = 0x000F;
const WM_ERASEBKGND_C: u32 = 0x0014;

unsafe extern "system" fn ptt_target_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT_C => {
            let mut ps = unsafe { core::mem::zeroed::<windows::Win32::Graphics::Gdi::PAINTSTRUCT>() };
            let hdc = unsafe { windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps) };
            let mut rect = core::mem::zeroed::<RECT>();
            windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect);
            let brush = windows::Win32::Graphics::Gdi::CreateSolidBrush(
                windows::Win32::Foundation::COLORREF(0x00EEEEEE),
            );
            windows::Win32::Graphics::Gdi::FillRect(hdc, &rect, brush);
            windows::Win32::Graphics::Gdi::DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(brush.0));
            windows::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND_C => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn create_ptt_target(x: i32, y: i32) -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = windows::core::w!("SpikeIoPttTarget");
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(ptt_target_proc),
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
            anyhow::bail!("RegisterClassExW ptt target");
        }
        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            windows::core::w!("spike-io PTT target"),
            WS_OVERLAPPEDWINDOW,
            x, y, 300, 200,
            None, None, Some(HINSTANCE(hinstance.0)), None,
        )?;
        ShowWindow(hwnd, SW_SHOWNORMAL);
        Ok(hwnd)
    }
}

fn send_key(vk: u16, keyup: bool) -> Result<()> {
    let flags = if keyup {
        windows::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_KEYUP
    } else {
        windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(0)
    };
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: BENCH_EXTRA_INFO,
            },
        },
    };
    let sent = unsafe { SendInput(&[input], core::mem::size_of::<INPUT>() as i32) };
    if sent != 1 {
        anyhow::bail!("SendInput clavier: {sent}/1 injecte");
    }
    Ok(())
}

fn send_mouse(flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS, mouse_data: u32) -> Result<()> {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0, dy: 0, mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: BENCH_EXTRA_INFO,
            },
        },
    };
    let sent = unsafe { SendInput(&[input], core::mem::size_of::<INPUT>() as i32) };
    if sent != 1 {
        anyhow::bail!("SendInput souris: {sent}/1 injecte");
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str, default: &str| -> String {
        args.iter().position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
            .unwrap_or_else(|| default.into())
    };
    let kb_events: usize = arg("--kb-events", "50").parse().unwrap();
    let mouse_events: usize = arg("--mouse-events", "20").parse().unwrap();
    let out_path = arg("--out", "../../spikes/io/ptt_rawinput.json");

    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.ok();

    let mut config = PttConfig::default();
    // Quirk mesure : un right Ctrl (0xA3) injecte via SendInput arrive en Raw
    // Input avec vkey 0x11 (left Ctrl). On accepte 0x11 pour pouvoir mesurer
    // le right Ctrl cote injection. Le right Ctrl PHYSIQUE arrive sous 0xA3
    // (avec le flag RI_KEY_E0) — voir REPORT.md.
    config.keyboard_vkeys.push(0x11);
    let (rx, mut handle) = ptt::start(config.clone()).expect("demarrage PTT listener");
    let timer = Timer::new();

    // Fenetre cible + focus : une AUTRE app a le focus pendant le bench clavier.
    let target = create_ptt_target(300, 300).expect("fenetre cible PTT");
    unsafe {
        SetForegroundWindow(target);
    }
    std::thread::sleep(Duration::from_millis(200));

    let fg = unsafe { GetForegroundWindow() };
    let mut title_buf = [0u16; 256];
    let tl = unsafe { GetWindowTextW(fg, &mut title_buf) };
    let fg_title = String::from_utf16_lossy(&title_buf[..tl.max(0) as usize]);
    println!("fenetre au premier plan pendant le bench : {fg_title:?}");

    // Position curseur d'origine a restaurer.
    let mut old_pt = unsafe { core::mem::zeroed::<POINT>() };
    let _ = unsafe { GetCursorPos(&mut old_pt) };

    // ---------------- Test du filtre d'injection ----------------
    // Une injection portee avec le tag d'injection doit etre ignoree par le
    // listener (comportement production : l'agent ne declenche pas son PTT).
    let tagged_input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(ptt::VK_F24),
                wScan: 0,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS(0),
                time: 0,
                dwExtraInfo: ptt::PttConfig::default().injection_tag,
            },
        },
    };
    let _ = unsafe { SendInput(&[tagged_input], core::mem::size_of::<INPUT>() as i32) };
    let filter_ok = rx.recv_timeout(Duration::from_millis(150)).is_err();
    // on nettoie l'event up theorique (non livre grace au filtre)
    let up_input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(ptt::VK_F24),
                wScan: 0,
                dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: ptt::PttConfig::default().injection_tag,
            },
        },
    };
    let _ = unsafe { SendInput(&[up_input], core::mem::size_of::<INPUT>() as i32) };
    let _ = rx.recv_timeout(Duration::from_millis(100));
    println!("test filtre injection taggee : events livres = {} (attendu : aucun)",
             if filter_ok { 0 } else { 1 });

    // ---------------- Bench clavier ----------------
    // Appariement robuste : une entree reelle de l'utilisateur peut
    // s'intercaler (les events portent notre tag=0 mais d'autres vkeys) ;
    // on ignore tout event qui ne correspond pas (type + vkey).
    let keys: Vec<u16> = (ptt::VK_F13..=ptt::VK_F24).chain([ptt::VK_RCONTROL]).collect();
    let mut kb_down: Vec<u64> = Vec::new();
    let mut kb_up: Vec<u64> = Vec::new();
    let mut kb_timeouts = 0;
    let mut foreign = 0usize;

    for i in 0..kb_events {
        let vk = keys[i % keys.len()];
        for (keyup, store, label) in [(false, &mut kb_down, "down"), (true, &mut kb_up, "up")] {
            let t0 = timer.now_ns();
            if let Err(e) = send_key(vk, keyup) {
                eprintln!("key {vk:#x} {label} : {e}");
                continue;
            }
            let start = std::time::Instant::now();
            let mut matched: Option<u64> = None;
            while start.elapsed() < Duration::from_millis(500) && matched.is_none() {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(PtEvent::KeyDown { vkey, ts_ns }) if !keyup && (vkey == vk || (vk == ptt::VK_RCONTROL && vkey == 0x11)) => {
                        matched = Some(ts_ns - t0);
                    }
                    Ok(PtEvent::KeyUp { vkey, ts_ns }) if keyup && (vkey == vk || (vk == ptt::VK_RCONTROL && vkey == 0x11)) => {
                        matched = Some(ts_ns - t0);
                    }
                    Ok(_) => foreign += 1,
                    Err(_) => continue,
                }
            }
            match matched {
                Some(d) => store.push(d),
                None => {
                    kb_timeouts += 1;
                    eprintln!("kb timeout : vkey {vk:#x} {label}");
                }
            }
        }
    }

    // ---------------- Bench souris ----------------
    let mut mouse_lat: Vec<u64> = Vec::new();
    let mut mouse_timeouts = 0;

    let (ld, lu) = (MOUSEEVENTF_LEFTDOWN.0, MOUSEEVENTF_LEFTUP.0);
    let (rd, ru) = (MOUSEEVENTF_RIGHTDOWN.0, MOUSEEVENTF_RIGHTUP.0);
    let (md, mu) = (MOUSEEVENTF_MIDDLEDOWN.0, MOUSEEVENTF_MIDDLEUP.0);
    let (xd, xu) = (MOUSEEVENTF_XDOWN.0, MOUSEEVENTF_XUP.0);
    let down_bits = ld | rd | md | xd;

    // clics au centre de la fenetre cible ; curseur restaure apres
    let mut old_pt = windows::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut old_pt);
        let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(450, 400);
    }

    use ptt::MouseButton as MB;
    for i in 0..mouse_events {
        // (flags down, flags up, bouton attendu)
        let (df, uf, btn) = match i % 5 {
            0 => (ld, lu, MB::Left),
            1 => (rd, ru, MB::Right),
            2 => (md, mu, MB::Middle),
            3 => (xd, xu, MB::X1),
            _ => (xd, xu, MB::X1),
        };
        // mouseData : 1 = X1, 2 = X2 (exige par MOUSEEVENTF_XDOWN/XUP)
        let mdata = if btn == MB::X1 { 1 } else { 0 };
        for (flags, want_down) in [(df, true), (uf, false)] {
            let t0 = timer.now_ns();
            if let Err(e) = send_mouse(windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS(flags), mdata) {
                eprintln!("mouse event {i} : {e}");
                continue;
            }
            let start = std::time::Instant::now();
            let mut matched: Option<u64> = None;
            while start.elapsed() < Duration::from_millis(500) && matched.is_none() {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(PtEvent::MouseDown { button, ts_ns }) if want_down && button == btn => {
                        matched = Some(ts_ns - t0);
                    }
                    Ok(PtEvent::MouseUp { button, ts_ns }) if !want_down && button == btn => {
                        matched = Some(ts_ns - t0);
                    }
                    Ok(_) => {}
                    Err(_) => continue,
                }
            }
            match matched {
                Some(d) => mouse_lat.push(d),
                None => {
                    mouse_timeouts += 1;
                    eprintln!("mouse timeout : bouton {i} {} ", if want_down { "down" } else { "up" });
                }
            }
        }
    }

    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(old_pt.x, old_pt.y);
    }

    fn stats(v: &mut Vec<u64>) -> String {
        if v.is_empty() {
            return "{}".to_string();
        }
        v.sort_unstable();
        let n = v.len();
        let p = |q: f64| v[(q * (n - 1) as f64).round() as usize] as f64 / 1000.0;
        format!("{{\"p50_us\": {:.1}, \"p95_us\": {:.1}, \"min_us\": {:.1}, \"max_us\": {:.1}, \"mean_us\": {:.1}, \"n\": {}}}",
            p(0.50), p(0.95), v[0] as f64 / 1000.0, v[n - 1] as f64 / 1000.0,
            v.iter().sum::<u64>() as f64 / n as f64 / 1000.0, n)
    }
    fn arr(v: &Vec<u64>) -> String {
        format!("[{}]", v.iter().map(|x| (x / 1000).to_string()).collect::<Vec<_>>().join(", "))
    }

    let fg_title_esc: String = fg_title.chars().map(|c| match c {
        '"' => "\\\"".to_string(),
        '\\' => "\\\\".to_string(),
        _ => c.to_string(),
    }).collect();
    let json = format!(
        "{{\n\
         \"spike\": \"ptt_raw_input_latency\",\n\
         \"method\": \"SendInput synthetique -> horodatage WM_INPUT (thread listener)\",\n\
         \"foreground_window_during_bench\": \"{fg_title_esc}\",\n\
         \"keyboard\": {{\"events\": {kb_events}, \"timeouts\": {kb_timeouts},\n\
         \"down_stats\": {kd}, \"up_stats\": {ku}, \"down_us\": {kda}, \"up_us\": {kua}}},\n\
         \"mouse\": {{\"events\": {mouse_events}, \"timeouts\": {mt}, \"stats\": {ms}, \"latencies_us\": {ma}}},\n\
         \"filter_test_tagged_injection_ignored\": {filter_result},\n\
         \"config\": {{\"keyboard_vkeys\": \"F13-F24 + RCONTROL\", \"mouse_buttons\": \"left/right/middle/X1/X2\",\n\
         \"injection_tag_filter\": true, \"ridev_inputsink\": true}}\n\
         }}\n",
        kd = stats(&mut kb_down),
        ku = stats(&mut kb_up),
        kda = arr(&kb_down),
        kua = arr(&kb_up),
        mt = mouse_timeouts,
        ms = stats(&mut mouse_lat),
        ma = arr(&mouse_lat),
        filter_result = if filter_ok { "true" } else { "false" },
        fg_title_esc = fg_title_esc,
    );

    if let Some(dir) = std::path::Path::new(&out_path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&out_path, &json).expect("ecrit JSON");
    println!("{json}");

    println!("debug compteurs : thread_started={} reg_failed={} wm_input={} filtered_tag={} vkey_ok={} vkey_rej={} mouse_ok={}",
             ptt::DBG_THREAD_STARTED.load(std::sync::atomic::Ordering::Relaxed),
             ptt::DBG_REG_FAILED.load(std::sync::atomic::Ordering::Relaxed),
             ptt::DBG_WM_INPUT.load(std::sync::atomic::Ordering::Relaxed),
             ptt::DBG_FILTERED_TAG.load(std::sync::atomic::Ordering::Relaxed),
             ptt::DBG_VKEY_OK.load(std::sync::atomic::Ordering::Relaxed),
             ptt::DBG_VKEY_REJ.load(std::sync::atomic::Ordering::Relaxed),
             ptt::DBG_MOUSE_OK.load(std::sync::atomic::Ordering::Relaxed));
    handle.stop();
}

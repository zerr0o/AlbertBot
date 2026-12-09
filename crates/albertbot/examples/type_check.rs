//! Vérifie la frappe en conditions réelles : ouvre le Bloc-notes, clique dans la
//! zone de texte, tape une URL tout de suite après, puis relit le texte par le
//! presse-papiers. Usage : `cargo run --release --example type_check`.
use albertbot::desktop::{windows, Action, Button, Desktop, ObserveScope};
use std::time::Duration;

const TEXT: &str = "https://www.youtube.com/watch?v=aaa&t=11 – wwww éèà";

fn main() -> anyhow::Result<()> {
    albertbot::config::init();
    let file = std::env::temp_dir().join("albertbot-type-check.txt");
    std::fs::write(&file, "")?;
    let mut notepad = std::process::Command::new("notepad.exe").arg(&file).spawn()?;
    let mut hwnd = None;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(250));
        hwnd = windows::find_by_title("albertbot-type-check").map(|w| w.hwnd);
        if hwnd.is_some() {
            break;
        }
    }
    let hwnd = hwnd.ok_or_else(|| anyhow::anyhow!("fenêtre du Bloc-notes introuvable"))?;
    let desktop = Desktop::new();
    std::thread::sleep(Duration::from_millis(500));
    desktop.focus_window(hwnd)?;
    let frame = desktop.observe(ObserveScope::Window { hwnd, max_width: 1280 })?;
    desktop.act(
        &frame.meta.frame_id,
        vec![
            Action::Click { x: 500.0, y: 600.0, button: Button::Left },
            Action::Type { text: TEXT.into() },
            Action::KeyPress { keys: vec!["ctrl".into(), "a".into()] },
            Action::KeyPress { keys: vec!["ctrl".into(), "c".into()] },
        ],
        &|| false,
    )?;
    std::thread::sleep(Duration::from_millis(300));
    if let Ok(after) = desktop.observe(ObserveScope::Window { hwnd, max_width: 1280 }) {
        let _ = std::fs::write(std::env::temp_dir().join("albertbot-type-check.jpg"), &after.jpeg);
    }
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw"])
        .output()?;
    let typed = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let _ = notepad.kill();
    println!("attendu : {TEXT}\nobtenu  : {typed}");
    anyhow::ensure!(typed == TEXT, "la frappe a perdu ou changé des caractères");
    println!("OK");
    Ok(())
}

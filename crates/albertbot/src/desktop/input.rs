//! SendInput taggé (dwExtraInfo) + bookkeeping des inputs tenus.
//! Limites dures reprises de la référence PrimeAgentGUI (port-spec §2) :
//! texte ≤ 2000 caractères, touches ≤ 8 par press, drag ≤ 20 points,
//! scroll ± 100 ticks (Y inversé : Windows positif = haut), chunks ≤ 3 × WHEEL_DELTA,
//! 15 ms entre chunks, clic move+20 ms → down+40 ms → up, double-clic 60 ms,
//! type : 1 événement KEYEVENTF_UNICODE par unité UTF-16, checkpoint toutes les
//! 32 unités, 5 ms / 16 unités.
//! Relâchement : uniquement NOS presses taggées — jamais de key-up « large ».
use anyhow::{bail, Result};
use std::collections::HashSet;
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

/// Tag dwExtraInfo — même valeur que l'injection_tag du PTT (spike-io) :
/// lesWM_INPUT correspondants sont filtrés côté moniteur PTT.
pub const INPUT_TAG: usize = 0x414254;

const WHEEL_DELTA: i32 = 120;
const HWHEEL: MOUSE_EVENT_FLAGS = MOUSE_EVENT_FLAGS(0x1000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

impl Button {
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "middle" => Some(Self::Middle),
            "x1" => Some(Self::X1),
            "x2" => Some(Self::X2),
            _ => None,
        }
    }
    fn down(&self) -> (MOUSE_EVENT_FLAGS, u32) {
        match self {
            Self::Left => (MOUSEEVENTF_LEFTDOWN, 0),
            Self::Right => (MOUSEEVENTF_RIGHTDOWN, 0),
            Self::Middle => (MOUSEEVENTF_MIDDLEDOWN, 0),
            Self::X1 => (MOUSEEVENTF_XDOWN, 1),
            Self::X2 => (MOUSEEVENTF_XDOWN, 2),
        }
    }
    fn up(&self) -> (MOUSE_EVENT_FLAGS, u32) {
        match self {
            Self::Left => (MOUSEEVENTF_LEFTUP, 0),
            Self::Right => (MOUSEEVENTF_RIGHTUP, 0),
            Self::Middle => (MOUSEEVENTF_MIDDLEUP, 0),
            Self::X1 => (MOUSEEVENTF_XUP, 1),
            Self::X2 => (MOUSEEVENTF_XUP, 2),
        }
    }
}

pub struct InputSession {
    held_keys: HashSet<u16>,
    held_buttons: HashSet<u8>,
}

impl Default for InputSession {
    fn default() -> Self {
        Self::new()
    }
}

impl InputSession {
    pub fn new() -> Self {
        Self {
            held_keys: HashSet::new(),
            held_buttons: HashSet::new(),
        }
    }

    fn send_kb(&self, vk: u16, flags: KEYBD_EVENT_FLAGS) -> Result<()> {
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: INPUT_TAG,
                },
            },
        };
        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        if sent != 1 {
            bail!("SendInput clavier : {sent}/1 injecté");
        }
        Ok(())
    }

    fn send_mouse(&self, flags: MOUSE_EVENT_FLAGS, data: u32) -> Result<()> {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: INPUT_TAG,
                },
            },
        };
        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        if sent != 1 {
            bail!("SendInput souris : {sent}/1 injecté");
        }
        Ok(())
    }

    pub fn move_to(&self, x: i32, y: i32) -> Result<()> {
        unsafe { SetCursorPos(x, y) }.map_err(|e| anyhow::anyhow!("SetCursorPos({x},{y}) : {e}"))?;
        Ok(())
    }

    pub fn click(&mut self, x: i32, y: i32, button: Button) -> Result<()> {
        self.move_to(x, y)?;
        std::thread::sleep(Duration::from_millis(20));
        let (down, data) = button.down();
        self.send_mouse(down, data)?;
        std::thread::sleep(Duration::from_millis(40));
        let (up, data) = button.up();
        self.send_mouse(up, data)
    }

    pub fn double_click(&mut self, x: i32, y: i32, button: Button) -> Result<()> {
        self.click(x, y, button)?;
        std::thread::sleep(Duration::from_millis(60));
        self.click(x, y, button)
    }

    pub fn drag(&mut self, x: i32, y: i32, path: &[(i32, i32)], button: Button) -> Result<()> {
        if path.is_empty() {
            bail!("drag : chemin vide");
        }
        let (down, data) = button.down();
        self.move_to(x, y)?;
        std::thread::sleep(Duration::from_millis(20));
        self.send_mouse(down, data)?;
        self.held_buttons.insert(button as u8);
        for &(px, py) in path {
            self.move_to(px, py)?;
            std::thread::sleep(Duration::from_millis(10));
        }
        let (up, data) = button.up();
        self.send_mouse(up, data)?;
        self.held_buttons.remove(&(button as u8));
        Ok(())
    }

    /// Scroll en ticks (± 100 max). Convention agent : deltaY positif = vers le bas.
    /// Windows positif = haut → Y inversé. Chunks ≤ 3 × WHEEL_DELTA, 15 ms entre chunks.
    pub fn scroll(&mut self, delta_x: i32, delta_y: i32) -> Result<()> {
        let dx = delta_x.clamp(-100, 100);
        let dy = delta_y.clamp(-100, 100);
        // axe horizontal : HWHEEL, data = ticks × WHEEL_DELTA
        if dx != 0 {
            let mut remaining = dx;
            while remaining != 0 {
                let chunk = remaining.clamp(-3, 3);
                self.send_mouse(HWHEEL, (chunk * WHEEL_DELTA) as u32)?;
                remaining -= chunk;
                if remaining != 0 {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
        // axe vertical : Y inversé
        if dy != 0 {
            let mut remaining = dy;
            while remaining != 0 {
                let chunk = remaining.clamp(-3, 3);
                let wheel = -chunk * WHEEL_DELTA; // convention agent → Windows
                self.send_mouse(MOUSEEVENTF_WHEEL, wheel as u32)?;
                remaining -= chunk;
                if remaining != 0 {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
        Ok(())
    }

    /// Press de touches : down dans l'ordre, up en ordre inverse (accords type Ctrl+S).
    pub fn key_press(&mut self, keys: &[u16]) -> Result<()> {
        if keys.is_empty() || keys.len() > 8 {
            bail!("keypress : 1 à 8 touches");
        }
        for &vk in keys {
            self.send_kb(vk, KEYBD_EVENT_FLAGS(0))?;
            self.held_keys.insert(vk);
        }
        for &vk in keys.iter().rev() {
            self.send_kb(vk, KEYEVENTF_KEYUP)?;
            self.held_keys.remove(&vk);
        }
        Ok(())
    }

    /// Typage : 1 événement UNICODE par unité UTF-16, checkpoint toutes les 32 unités
    /// (arrêt si `stop`), 5 ms de sleep toutes les 16 unités.
    pub fn type_text(&mut self, text: &str, stop: &dyn Fn() -> bool) -> Result<()> {
        if text.chars().count() > 2000 {
            bail!("type : > 2000 caractères");
        }
        let mut units = 0usize;
        let mut since_checkpoint = 0usize;
        let mut since_sleep = 0usize;
        for ch in text.chars() {
            if stop() {
                self.release_held();
                bail!("STOPPED (type interrompu)");
            }
            let mut units_buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut units_buf) {
                let input = INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: *unit,
                            dwFlags: KEYEVENTF_UNICODE,
                            time: 0,
                            dwExtraInfo: INPUT_TAG,
                        },
                    },
                };
                let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
                if sent != 1 {
                    self.release_held();
                    bail!("SendInput unicode : {sent}/1 injecté");
                }
                units += 1;
                since_checkpoint += 1;
                since_sleep += 1;
                if since_checkpoint >= 32 {
                    since_checkpoint = 0;
                    if stop() {
                        self.release_held();
                        bail!("STOPPED (type interrompu au checkpoint)");
                    }
                }
                if since_sleep >= 16 {
                    since_sleep = 0;
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
        let _ = units;
        Ok(())
    }

    /// Wait découpé en tranches ≤ 50 ms préemptibles par le latch stop.
    pub fn wait(&mut self, ms: u32, stop: &dyn Fn() -> bool) -> Result<()> {
        let mut remaining = ms;
        while remaining > 0 {
            if stop() {
                bail!("STOPPED (wait interrompu)");
            }
            let slice = remaining.min(50);
            std::thread::sleep(Duration::from_millis(slice as u64));
            remaining -= slice;
        }
        Ok(())
    }

    /// Relâche UNIQUEMENT nos presses tenues (taggé) — jamais de key-up large.
    pub fn release_held(&mut self) {
        for &vk in &self.held_keys.clone() {
            let _ = self.send_kb(vk, KEYEVENTF_KEYUP);
        }
        self.held_keys.clear();
        let buttons = self.held_buttons.clone();
        self.held_buttons.clear();
        for b in buttons {
            let button = match b {
                0 => Button::Left,
                1 => Button::Right,
                2 => Button::Middle,
                3 => Button::X1,
                _ => Button::X2,
            };
            let (up, data) = button.up();
            let _ = self.send_mouse(up, data);
        }
    }

    pub fn held_count(&self) -> usize {
        self.held_keys.len() + self.held_buttons.len()
    }
}

/// Map nom de touche → vkey (noms ≤ 32 caractères, validation côté outils).
pub fn name_to_vk(name: &str) -> Option<u16> {
    let n = name.trim().to_ascii_lowercase();
    match n.as_str() {
        "enter" | "return" => Some(0x0D),
        "escape" | "esc" => Some(0x1B),
        "tab" => Some(0x09),
        "space" => Some(0x20),
        "backspace" => Some(0x08),
        "delete" | "del" => Some(0x2E),
        "insert" | "ins" => Some(0x2D),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "printscreen" | "print" => Some(0x2C),
        "ctrl" | "control" => Some(0x11),
        "alt" => Some(0x12),
        "shift" => Some(0x10),
        "win" | "meta" | "cmd" | "super" => Some(0x5B),
        "menu" | "apps" => Some(0x5D),
        _ => {
            // f1..f24
            if let Some(rest) = n.strip_prefix('f') {
                if let Ok(k) = rest.parse::<u16>() {
                    if (1..=24).contains(&k) {
                        return Some(0x70 + k - 1);
                    }
                }
            }
            // a..z, 0..9
            let mut chars = n.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphabetic() => Some(c as u16),
                (Some(c), None) if c.is_ascii_digit() => Some(c as u16),
                _ => None,
            }
        }
    }
}

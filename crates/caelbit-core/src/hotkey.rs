//! Key combinations ("Ctrl+Shift+F1") and global key polling.
//!
//! Keys are watched by polling the keyboard state (like Cheat Engine), so hotkeys work while the
//! game has focus and the keys still reach the game.

use anyhow::{anyhow, bail, Result};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Windows virtual-key code of the main key
    pub key: u32,
}

const NAMED: &[(&str, u32)] = &[
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Pause", 0x13),
    ("CapsLock", 0x14),
    ("Escape", 0x1B),
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("PrintScreen", 0x2C),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Num0", 0x60),
    ("Num1", 0x61),
    ("Num2", 0x62),
    ("Num3", 0x63),
    ("Num4", 0x64),
    ("Num5", 0x65),
    ("Num6", 0x66),
    ("Num7", 0x67),
    ("Num8", 0x68),
    ("Num9", 0x69),
    ("NumMultiply", 0x6A),
    ("NumAdd", 0x6B),
    ("NumSubtract", 0x6D),
    ("NumDecimal", 0x6E),
    ("NumDivide", 0x6F),
    ("NumLock", 0x90),
    ("ScrollLock", 0x91),
    (";", 0xBA),
    ("=", 0xBB),
    (",", 0xBC),
    ("-", 0xBD),
    (".", 0xBE),
    ("/", 0xBF),
    ("`", 0xC0),
    ("[", 0xDB),
    ("\\", 0xDC),
    ("]", 0xDD),
    ("'", 0xDE),
    ("MouseMiddle", 0x04),
    ("Mouse4", 0x05),
    ("Mouse5", 0x06),
];

const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const VK_LMENU: u32 = 0xA4;
const VK_RMENU: u32 = 0xA5;

pub fn vk_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap().to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => NAMED
            .iter()
            .find(|(_, v)| *v == vk)
            .map(|(n, _)| n.to_string())
            .unwrap_or_else(|| format!("Key{vk}")),
    }
}

pub fn vk_from_name(name: &str) -> Option<u32> {
    let n = name.trim();
    if n.len() == 1 {
        let c = n.chars().next().unwrap().to_ascii_uppercase();
        if c.is_ascii_alphanumeric() {
            return Some(c as u32);
        }
    }
    if let Some(num) = n
        .strip_prefix(['F', 'f'])
        .and_then(|r| r.parse::<u32>().ok())
    {
        if (1..=24).contains(&num) {
            return Some(0x6F + num);
        }
    }
    if let Some(code) = n.strip_prefix("Key").and_then(|r| r.parse::<u32>().ok()) {
        return Some(code);
    }
    let alias = match n.to_ascii_lowercase().as_str() {
        "esc" => "Escape",
        "return" => "Enter",
        "del" => "Delete",
        "ins" => "Insert",
        "pgup" => "PageUp",
        "pgdn" => "PageDown",
        "numpad0" => "Num0",
        "numpad1" => "Num1",
        "numpad2" => "Num2",
        "numpad3" => "Num3",
        "numpad4" => "Num4",
        "numpad5" => "Num5",
        "numpad6" => "Num6",
        "numpad7" => "Num7",
        "numpad8" => "Num8",
        "numpad9" => "Num9",
        _ => n,
    };
    NAMED
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(alias))
        .map(|(_, v)| *v)
}

impl KeyCombo {
    pub fn parse(text: &str) -> Result<KeyCombo> {
        let mut c = KeyCombo {
            ctrl: false,
            shift: false,
            alt: false,
            key: 0,
        };
        let t = text.trim();
        if t.is_empty() {
            bail!("No key given");
        }
        // split on '+' but allow the key itself to be "+"-free names; "Ctrl+=" etc. work
        let parts: Vec<&str> = t.split('+').map(|p| p.trim()).collect();
        for (i, p) in parts.iter().enumerate() {
            let last = i == parts.len() - 1;
            match p.to_ascii_lowercase().as_str() {
                "ctrl" | "control" if !last => c.ctrl = true,
                "shift" if !last => c.shift = true,
                "alt" if !last => c.alt = true,
                "" if last => bail!("\"{text}\" has no main key"),
                _ if last => {
                    c.key = vk_from_name(p).ok_or_else(|| anyhow!("Unknown key \"{p}\""))?
                }
                _ => bail!("Unknown modifier \"{p}\" (use Ctrl, Shift or Alt)"),
            }
        }
        Ok(c)
    }

    /// From Cheat Engine's list of virtual-key codes (modifiers plus one main key).
    pub fn from_vk_list(keys: &[u32]) -> Option<KeyCombo> {
        let mut c = KeyCombo {
            ctrl: false,
            shift: false,
            alt: false,
            key: 0,
        };
        for &k in keys {
            match k {
                VK_CONTROL | VK_LCONTROL | VK_RCONTROL => c.ctrl = true,
                VK_SHIFT | VK_LSHIFT | VK_RSHIFT => c.shift = true,
                VK_MENU | VK_LMENU | VK_RMENU => c.alt = true,
                0 => {}
                other => c.key = other,
            }
        }
        (c.key != 0).then_some(c)
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        f.write_str(&vk_name(self.key))
    }
}

/// Is a key held down right now? (Windows only; always false elsewhere.)
#[cfg(windows)]
pub fn key_down(vk: u32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(vk as i32) as u16) & 0x8000 != 0 }
}

#[cfg(not(windows))]
pub fn key_down(_vk: u32) -> bool {
    false
}

/// Is one of CaelBit's own windows in front? (Hotkeys are ignored then, so typing in CaelBit is safe.)
#[cfg(windows)]
pub fn own_window_focused() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let w = GetForegroundWindow();
        if w.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(w, &mut pid);
        pid == GetCurrentProcessId()
    }
}

#[cfg(not(windows))]
pub fn own_window_focused() -> bool {
    false
}

/// Is this exact combination held (modifiers must match exactly)?
pub fn combo_down(c: &KeyCombo, down: &dyn Fn(u32) -> bool) -> bool {
    down(c.key) && down(VK_CONTROL) == c.ctrl && down(VK_SHIFT) == c.shift && down(VK_MENU) == c.alt
}

/// Turns "held" into "just pressed" for a set of combos.
pub struct EdgeDetector {
    held: Vec<KeyCombo>,
    /// Keys that went down while hotkeys were off. They don't count until they are let go.
    ignored: Vec<u32>,
}

impl Default for EdgeDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl EdgeDetector {
    pub fn new() -> Self {
        EdgeDetector {
            held: Vec::new(),
            ignored: Vec::new(),
        }
    }
    /// A poll while hotkeys are off: nothing is pressed, and a key that is down now doesn't count
    /// later either, until it has been let go. (It is the key that is remembered and not the
    /// combo: with Alt+Tab, Alt comes and goes while the key stays down.)
    pub fn ignore(&mut self, combos: &[KeyCombo], down: &dyn Fn(u32) -> bool) {
        self.poll(combos, down);
        for c in combos {
            if down(c.key) && !self.ignored.contains(&c.key) {
                self.ignored.push(c.key);
            }
        }
    }
    /// Returns the combos that went from up to down since the last poll.
    pub fn poll(&mut self, combos: &[KeyCombo], down: &dyn Fn(u32) -> bool) -> Vec<KeyCombo> {
        let mut pressed = Vec::new();
        let mut now = Vec::new();
        self.ignored.retain(|key| down(*key));
        for c in combos {
            if combo_down(c, down) {
                if !self.held.contains(c) && !pressed.contains(c) && !self.ignored.contains(&c.key)
                {
                    pressed.push(*c);
                }
                now.push(*c);
            }
        }
        self.held = now;
        pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_format() {
        let c = KeyCombo::parse("ctrl+shift+f1").unwrap();
        assert!(c.ctrl && c.shift && !c.alt && c.key == 0x70);
        assert_eq!(c.to_string(), "Ctrl+Shift+F1");
        assert_eq!(KeyCombo::parse("Num5").unwrap().key, 0x65);
        assert_eq!(KeyCombo::parse("Alt+G").unwrap().to_string(), "Alt+G");
        assert_eq!(KeyCombo::parse("Ctrl+=").unwrap().key, 0xBB);
        assert!(KeyCombo::parse("Hyper+X").is_err());
        assert!(KeyCombo::parse("Ctrl+").is_err());
        assert_eq!(
            KeyCombo::from_vk_list(&[17, 112]).unwrap().to_string(),
            "Ctrl+F1"
        );
        assert_eq!(KeyCombo::from_vk_list(&[0x65]).unwrap().to_string(), "Num5");
    }

    #[test]
    fn a_key_held_while_hotkeys_are_off_counts_again_once_it_was_let_go() {
        use std::cell::RefCell;
        let held = RefCell::new(vec![]);
        let down = |vk: u32| held.borrow().contains(&vk);
        let f1 = KeyCombo::parse("F1").unwrap();
        let f2 = KeyCombo::parse("F2").unwrap();
        let mut ed = EdgeDetector::new();
        *held.borrow_mut() = vec![0x70];
        ed.ignore(&[f1, f2], &down);
        assert!(ed.poll(&[f1, f2], &down).is_empty());
        // Alt comes and goes, as it does when Alt+Tab brings the game to the front
        *held.borrow_mut() = vec![0x70, 0x12];
        assert!(ed.poll(&[f1, f2], &down).is_empty());
        *held.borrow_mut() = vec![0x70];
        assert!(ed.poll(&[f1, f2], &down).is_empty());
        // another key is not held back
        *held.borrow_mut() = vec![0x70, 0x71];
        assert_eq!(ed.poll(&[f1, f2], &down), vec![f2]);
        *held.borrow_mut() = vec![];
        assert!(ed.poll(&[f1, f2], &down).is_empty());
        *held.borrow_mut() = vec![0x70];
        assert_eq!(ed.poll(&[f1, f2], &down), vec![f1]);
    }

    #[test]
    fn edges() {
        use std::cell::RefCell;
        let state = RefCell::new(vec![false; 256]);
        let down = |vk: u32| state.borrow()[vk as usize];
        let f1 = KeyCombo::parse("F1").unwrap();
        let cf1 = KeyCombo::parse("Ctrl+F1").unwrap();
        let mut ed = EdgeDetector::new();
        assert!(ed.poll(&[f1, cf1], &down).is_empty());
        state.borrow_mut()[0x70] = true;
        assert_eq!(ed.poll(&[f1, cf1], &down), vec![f1]);
        assert!(
            ed.poll(&[f1, cf1], &down).is_empty(),
            "held keys don't repeat"
        );
        state.borrow_mut()[0x11] = true;
        assert_eq!(ed.poll(&[f1, cf1], &down), vec![cf1], "exact modifiers");
    }
}

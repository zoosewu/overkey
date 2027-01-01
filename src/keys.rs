//! 按鍵名稱、代碼與預設標籤的對照。
//!
//! 鍵盤代碼是掃描碼（與系統輸入法、鍵盤語言無關），E0 延伸鍵加上 0xE000；
//! 滑鼠代碼放在掃描碼用不到的 0x100 之後。

pub const PAUSE: u16 = 0xE11D;
pub const MOUSE_FIRST: u16 = 0x100;
pub const MOUSE_LEFT: u16 = 0x100;
pub const MOUSE_RIGHT: u16 = 0x101;
pub const MOUSE_MIDDLE: u16 = 0x102;
pub const MOUSE_4: u16 = 0x103;
pub const MOUSE_5: u16 = 0x104;
pub const WHEEL_UP: u16 = 0x105;
pub const WHEEL_DOWN: u16 = 0x106;

/// 整隻滑鼠；本身不是按鍵，由 `device` 裡的各部位組成。
pub const MOUSE: u16 = 0x1FF;

/// 三種搖桿的代碼，依序是 Xbox、PS5、Switch Pro；各自的按鍵接在後面（見 `pad`）。
pub const PAD_CODES: [u16; 3] = [0x200, 0x240, 0x280];

/// 搖桿按鍵相對於 `PAD_CODES` 的位移；名稱是位置，各家印的字不同。
pub mod pad {
    pub const SOUTH: u16 = 1;
    pub const EAST: u16 = 2;
    pub const WEST: u16 = 3;
    pub const NORTH: u16 = 4;
    pub const LB: u16 = 5;
    pub const RB: u16 = 6;
    pub const BACK: u16 = 7;
    pub const START: u16 = 8;
    pub const LS: u16 = 9;
    pub const RS: u16 = 10;
    pub const UP: u16 = 11;
    pub const DOWN: u16 = 12;
    pub const LEFT: u16 = 13;
    pub const RIGHT: u16 = 14;
    pub const GUIDE: u16 = 15;
    /// PS5 的靜音鍵、Switch 的截圖鍵。
    pub const EXTRA: u16 = 16;
    pub const TOUCHPAD: u16 = 17;
}

pub fn is_mouse(code: u16) -> bool {
    (MOUSE_FIRST..=MOUSE).contains(&code)
}

/// 回傳（代碼, 預設標籤）；名稱不分大小寫。
pub fn find(name: &str) -> Option<(u16, &'static str)> {
    KEYS.iter()
        .find(|(n, ..)| n.eq_ignore_ascii_case(name))
        .map(|&(name, code, label)| (code, if label.is_empty() { name } else { label }))
}

/// （名稱, 代碼, 標籤）；標籤留空表示與名稱相同。
#[rustfmt::skip]
const KEYS: &[(&str, u16, &str)] = &[
    ("Esc", 0x01, ""),
    ("1", 0x02, ""), ("2", 0x03, ""), ("3", 0x04, ""), ("4", 0x05, ""), ("5", 0x06, ""),
    ("6", 0x07, ""), ("7", 0x08, ""), ("8", 0x09, ""), ("9", 0x0A, ""), ("0", 0x0B, ""),
    ("-", 0x0C, ""), ("=", 0x0D, ""), ("Backspace", 0x0E, ""),
    ("Tab", 0x0F, ""),
    ("Q", 0x10, ""), ("W", 0x11, ""), ("E", 0x12, ""), ("R", 0x13, ""), ("T", 0x14, ""),
    ("Y", 0x15, ""), ("U", 0x16, ""), ("I", 0x17, ""), ("O", 0x18, ""), ("P", 0x19, ""),
    ("[", 0x1A, ""), ("]", 0x1B, ""), ("Enter", 0x1C, ""),
    ("LCtrl", 0x1D, "Ctrl"),
    ("A", 0x1E, ""), ("S", 0x1F, ""), ("D", 0x20, ""), ("F", 0x21, ""), ("G", 0x22, ""),
    ("H", 0x23, ""), ("J", 0x24, ""), ("K", 0x25, ""), ("L", 0x26, ""),
    (";", 0x27, ""), ("'", 0x28, ""), ("`", 0x29, ""),
    ("LShift", 0x2A, "Shift"), ("\\", 0x2B, ""),
    ("Z", 0x2C, ""), ("X", 0x2D, ""), ("C", 0x2E, ""), ("V", 0x2F, ""), ("B", 0x30, ""),
    ("N", 0x31, ""), ("M", 0x32, ""), (",", 0x33, ""), (".", 0x34, ""), ("/", 0x35, ""),
    ("RShift", 0x36, "Shift"), ("LAlt", 0x38, "Alt"), ("Space", 0x39, ""), ("Caps", 0x3A, ""),
    ("F1", 0x3B, ""), ("F2", 0x3C, ""), ("F3", 0x3D, ""), ("F4", 0x3E, ""), ("F5", 0x3F, ""),
    ("F6", 0x40, ""), ("F7", 0x41, ""), ("F8", 0x42, ""), ("F9", 0x43, ""), ("F10", 0x44, ""),
    ("F11", 0x57, ""), ("F12", 0x58, ""),
    ("NumLock", 0x45, "Num"), ("ScrollLock", 0x46, "ScrLk"),
    ("PrintScreen", 0xE037, "PrtSc"), ("Pause", PAUSE, ""),
    ("Num7", 0x47, "7"), ("Num8", 0x48, "8"), ("Num9", 0x49, "9"), ("NumSubtract", 0x4A, "−"),
    ("Num4", 0x4B, "4"), ("Num5", 0x4C, "5"), ("Num6", 0x4D, "6"), ("NumAdd", 0x4E, "+"),
    ("Num1", 0x4F, "1"), ("Num2", 0x50, "2"), ("Num3", 0x51, "3"),
    ("Num0", 0x52, "0"), ("NumDecimal", 0x53, "."),
    ("NumMultiply", 0x37, "×"), ("NumDivide", 0xE035, "÷"), ("NumEnter", 0xE01C, "Enter"),
    ("ISO", 0x56, "\\"),
    ("RCtrl", 0xE01D, "Ctrl"), ("RAlt", 0xE038, "Alt"),
    ("LWin", 0xE05B, "Win"), ("RWin", 0xE05C, "Win"), ("Menu", 0xE05D, ""),
    ("Insert", 0xE052, "Ins"), ("Delete", 0xE053, "Del"), ("Home", 0xE047, ""), ("End", 0xE04F, ""),
    ("PageUp", 0xE049, "PgUp"), ("PageDown", 0xE051, "PgDn"),
    ("Up", 0xE048, "↑"), ("Down", 0xE050, "↓"), ("Left", 0xE04B, "←"), ("Right", 0xE04D, "→"),
    ("MouseLeft", MOUSE_LEFT, "L"), ("MouseRight", MOUSE_RIGHT, "R"), ("MouseMiddle", MOUSE_MIDDLE, "M"),
    ("Mouse4", MOUSE_4, "M4"), ("Mouse5", MOUSE_5, "M5"),
    ("Mouse", MOUSE, ""),
    ("Xbox", PAD_CODES[0], ""), ("PS5", PAD_CODES[1], ""), ("SwitchPro", PAD_CODES[2], ""),
    ("WheelUp", WHEEL_UP, "▲"), ("WheelDown", WHEEL_DOWN, "▼"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_codes_are_unique() {
        for (i, a) in KEYS.iter().enumerate() {
            for b in &KEYS[i + 1..] {
                assert!(!a.0.eq_ignore_ascii_case(b.0), "名稱重複：{}", a.0);
                assert_ne!(a.1, b.1, "代碼重複：{} {}", a.0, b.0);
            }
        }
    }
}

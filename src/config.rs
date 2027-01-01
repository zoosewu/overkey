//! `overkey.ini` 與版面檔的讀寫；都放在 exe 旁邊，整個資料夾搬走就能用。

use crate::layout::{self, Key};
use std::{fs, io, path::PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub layout: String,
    pub topmost: bool,
    /// 移到螢幕外，只有 OBS 擷取得到。
    pub hidden: bool,
    /// 一顆標準鍵的寬與高（像素）。
    pub key_size: [u32; 2],
    /// 尚未決定位置時為 None，由視窗置中。
    pub position: Option<(i32, i32)>,
    pub look: Look,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub style: Style,
    pub colors: Colors,
    /// 可以塗在個別按鍵上的顏色；換配色時不變。
    pub accents: [Rgba; ACCENT_COUNT],
    /// 按鍵圓角的半徑（像素），不隨縮放改變。
    pub corner: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub key: Rgba,
    pub text: Rgba,
    pub pressed_key: Rgba,
    pub pressed_text: Rgba,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Keycap,
    Flat,
    Outline,
}

impl Style {
    /// （樣式, 設定檔裡的值, 顯示名稱）
    pub const ALL: [(Self, &str, &str); 3] =
        [(Self::Keycap, "keycap", "立體"), (Self::Flat, "flat", "平面"), (Self::Outline, "outline", "線框")];

    fn id(self) -> &'static str {
        Self::ALL.iter().find(|s| s.0 == self).map_or("", |s| s.1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba(pub u32);

impl Rgba {
    fn parse(s: &str) -> Option<Self> {
        let s = s.trim_start_matches('#');
        let value = u32::from_str_radix(s, 16).ok()?;
        match s.len() {
            6 => Some(Self(value << 8 | 0xFF)),
            8 => Some(Self(value)),
            _ => None,
        }
    }

    /// 放在這個底色上看得清楚的文字顏色。
    fn readable_ink(self) -> Self {
        let [r, g, b, _] = self.bytes().map(|v| (v as f32 / 255.0).powf(2.2));
        Self(if 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.35 { 0x18181BFF } else { 0xFFFFFFFF })
    }

    pub fn bytes(self) -> [u8; 4] {
        self.0.to_be_bytes()
    }
}

const fn colors(key: u32, text: u32, pressed_key: u32, pressed_text: u32) -> Colors {
    Colors { key: Rgba(key), text: Rgba(text), pressed_key: Rgba(pressed_key), pressed_text: Rgba(pressed_text) }
}

/// 第一組是預設值。
pub const THEMES: [(&str, Colors); 6] = [
    ("石墨", colors(0x2B2E36FF, 0xF2F4F8FF, 0x4C8DFFFF, 0xFFFFFFFF)),
    ("奶油", colors(0xF4F1EAFF, 0x3A3A40FF, 0xF2784BFF, 0xFFFFFFFF)),
    ("櫻花", colors(0xFFE3EAFF, 0x7A3B4EFF, 0xF0608AFF, 0xFFFFFFFF)),
    ("薄荷", colors(0x1F3A36FF, 0xD8FFF2FF, 0x3DDBA6FF, 0x0B211CFF)),
    ("薰衣草", colors(0x322D4DFF, 0xE9E4FFFF, 0xA98BFFFF, 0x1B1730FF)),
    ("半透明", colors(0x00000073, 0xFFFFFFFF, 0xFFFFFFFF, 0x18181BFF)),
];

pub const ACCENT_COUNT: usize = 3;
const ACCENTS: [Rgba; ACCENT_COUNT] = [Rgba(0xE5573FFF), Rgba(0xE0A030FF), Rgba(0x2F9E74FF)];

impl Look {
    /// 平常的按鍵與文字顏色；`paint` 是 0 用原色，其餘是第幾個重點色。
    pub fn idle(&self, paint: usize) -> (Rgba, Rgba) {
        match paint.checked_sub(1).and_then(|i| self.accents.get(i)) {
            Some(&accent) => (accent, accent.readable_ink()),
            None => (self.colors.key, self.colors.text),
        }
    }
}

/// 沒有縮放時一顆標準鍵的邊長（像素）。
pub const KEY_SIZE: u32 = 64;
pub const CORNER: u32 = 10;
pub const MAX_CORNER: u32 = KEY_SIZE / 2;
pub const KEY_SIZES: std::ops::RangeInclusive<u32> = 24..=200;

impl Default for Config {
    fn default() -> Self {
        Self {
            layout: "left".into(),
            topmost: false,
            hidden: false,
            key_size: [KEY_SIZE; 2],
            position: None,
            look: Look { style: Style::Outline, colors: THEMES[0].1, accents: ACCENTS, corner: CORNER },
        }
    }
}

impl Config {
    /// 看不懂的行或值保留預設值，手誤不會讓程式打不開。
    fn parse(text: &str) -> Self {
        let mut c = Self::default();
        let (mut x, mut y) = (None, None);
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((name, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            let color = |target: &mut Rgba| *target = Rgba::parse(value).unwrap_or(*target);
            let look = &mut c.look;
            match name.trim() {
                "layout" => c.layout = value.into(),
                "topmost" => c.topmost = value == "true",
                "x" => x = value.parse().ok(),
                "y" => y = value.parse().ok(),
                "hidden" => c.hidden = value == "true",
                "key_size" => {
                    // 寬高相同時只寫一個數字。
                    let (w, h) = value.split_once('x').unwrap_or((value, value));
                    if let (Ok(w), Ok(h)) = (w.trim().parse(), h.trim().parse()) {
                        c.key_size = [w, h].map(|n: u32| n.clamp(*KEY_SIZES.start(), *KEY_SIZES.end()));
                    }
                }
                "style" => look.style = Style::ALL.iter().find(|s| s.1 == value).map_or(look.style, |s| s.0),
                "corner" => look.corner = value.parse().map_or(look.corner, |n: u32| n.min(MAX_CORNER)),
                "key" => color(&mut look.colors.key),
                "text" => color(&mut look.colors.text),
                "pressed_key" => color(&mut look.colors.pressed_key),
                "pressed_text" => color(&mut look.colors.pressed_text),
                other => {
                    let index = other.strip_prefix("accent").and_then(|n| n.parse::<usize>().ok()?.checked_sub(1));
                    if let Some(accent) = index.and_then(|i| look.accents.get_mut(i)) {
                        color(accent);
                    }
                }
            }
        }
        c.position = x.zip(y);
        c
    }

    fn to_text(&self) -> String {
        let (x, y) = self.position.map_or(Default::default(), |(x, y)| (x.to_string(), y.to_string()));
        let Look { style, colors: c, accents, corner } = &self.look;
        let [w, h] = self.key_size;
        let key_size = if w == h { w.to_string() } else { format!("{w}x{h}") };
        let accents: String = accents.iter().enumerate().map(|(i, a)| format!("accent{} = {:08X}\r\n", i + 1, a.0)).collect();
        format!(
            "layout = {}\r\ntopmost = {}\r\nhidden = {}\r\nx = {x}\r\ny = {y}\r\n\r\n\
             key_size = {key_size}\r\nstyle = {}\r\ncorner = {corner}\r\n\
             key = {:08X}\r\ntext = {:08X}\r\npressed_key = {:08X}\r\npressed_text = {:08X}\r\n{accents}",
            self.layout, self.topmost, self.hidden, style.id(), c.key.0, c.text.0, c.pressed_key.0, c.pressed_text.0,
        )
    }

    pub fn load() -> Self {
        fs::read_to_string(path()).map_or_else(|_| Self::default(), |t| Self::parse(&t))
    }

    pub fn save(&self) -> io::Result<()> {
        fs::write(path(), self.to_text())
    }

    /// 找不到或內容是空的就用預設版面，畫面上永遠有東西可以按右鍵。
    pub fn keys(&self) -> Vec<Key> {
        let keys = read_layout(&self.layout);
        if keys.is_empty() { layout::parse(layout::BUILT_IN[0].2) } else { keys }
    }
}

pub fn dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Into::into)).unwrap_or_default()
}

pub fn path() -> PathBuf {
    dir().join("overkey.ini")
}

/// 設定視窗還沒存檔的修改。正常關閉時不會留下，只用來在當機或關機後接著編輯。
fn draft_path() -> PathBuf {
    dir().join("overkey.draft")
}

const DRAFT_KEYS: &str = "[layout]";

/// 前半是設定檔格式，後半是版面檔格式。
pub fn write_draft(config: &Config, keys: &[Key]) -> io::Result<()> {
    fs::write(draft_path(), format!("{}{DRAFT_KEYS}\r\n{}", config.to_text(), layout::to_text(keys)))
}

pub fn read_draft() -> Option<(Config, Vec<Key>)> {
    let text = fs::read_to_string(draft_path()).ok()?;
    let (config, keys) = text.split_once(DRAFT_KEYS)?;
    Some((Config::parse(config), layout::parse(keys)))
}

pub fn remove_draft() -> io::Result<()> {
    match fs::remove_file(draft_path()) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn layouts_dir() -> PathBuf {
    dir().join("layouts")
}

pub fn layout_path(id: &str) -> PathBuf {
    layouts_dir().join(format!("{id}.txt"))
}

pub fn is_built_in(id: &str) -> bool {
    layout::BUILT_IN.iter().any(|l| l.0 == id)
}

/// 內建版面被改過後會有同名檔案，以檔案為準。
pub fn read_layout(id: &str) -> Vec<Key> {
    let file = fs::read_to_string(layout_path(id)).ok();
    let built_in = layout::BUILT_IN.iter().find(|l| l.0 == id).map(|l| l.2);
    file.as_deref().or(built_in).map(layout::parse).unwrap_or_default()
}

pub fn write_layout(id: &str, keys: &[Key]) -> io::Result<()> {
    fs::create_dir_all(layouts_dir())?;
    fs::write(layout_path(id), layout::to_text(keys))
}

/// 可選的版面（id, 顯示名稱）：內建的在前，接著是 `layouts` 資料夾裡的檔案。
pub fn layouts() -> Vec<(String, String)> {
    let mut list: Vec<_> = layout::BUILT_IN.iter().map(|(id, name, _)| (id.to_string(), name.to_string())).collect();
    let mut custom: Vec<_> = fs::read_dir(layouts_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt")))
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
        .filter(|id| !is_built_in(id))
        .collect();
    custom.sort();
    list.extend(custom.into_iter().map(|id| (id.clone(), id)));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let mut c = Config { position: Some((-1920, 40)), topmost: true, hidden: true, key_size: [80, 48], ..Config::default() };
        c.look = Look { style: Style::Outline, colors: colors(0x01020304, 5, 6, 7), accents: [Rgba(8), Rgba(9), Rgba(10)], corner: 0 };
        assert_eq!(Config::parse(&c.to_text()), c);
        assert_eq!(Config::parse(&Config::default().to_text()), Config::default());
    }

    #[test]
    fn ignores_bad_values() {
        let c = Config::parse("key_size = huge\ncorner = ?\nstyle = ?\nkey = red\ntext = #FF0000\nx = 5\naccent0 = FFFFFF\naccent2 = 00FF00\naccent9 = FFFFFF\n???");
        let mut expected = Config::default();
        expected.look.colors.text = Rgba(0xFF0000FF);
        expected.look.accents[1] = Rgba(0x00FF00FF);
        assert_eq!(c, expected);
        assert_eq!(Config::parse("corner=99").look.corner, MAX_CORNER);
        assert_eq!(Config::parse("key_size=99999").key_size, [200; 2]);
        assert_eq!(Config::parse("key_size=64x").key_size, [64; 2]);
    }
}

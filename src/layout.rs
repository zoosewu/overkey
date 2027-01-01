//! 版面文字檔的讀寫。
//!
//! 手寫格式一行一列，按鍵以空白分隔：`名稱[:寬[x高]][=標籤]`。`_` 是空位，空行是列與列的
//! 間隔，單獨一行 `---` 開始新的一組，`//` 之後是註解。編輯器存的是自由擺放格式，一行一顆鍵：
//! `名稱:寬x高[*縮放]@x,y[=標籤]`，標籤可以含空白。縮放寫成 `1.5` 或 `1.5x1.2`
//! （橫向、縱向）。滑鼠與搖桿不顯示的部位接在名稱後面，
//! 例如 `Mouse!Forward!Back`。塗上第幾個重點色接在更後面：`W#1`；滑鼠與搖桿要指明部位，
//! 例如 `Mouse#1Left#2Right`。

use crate::{
    config::ACCENT_COUNT,
    device::{DEVICES, Device},
    keys,
};
use std::{collections::BTreeSet, fmt::Write, sync::LazyLock};

pub const BUILT_IN: &[(&str, &str, &str)] = &[
    ("left", "左手區＋滑鼠", include_str!("layouts/left.txt")),
    ("full", "全鍵盤", include_str!("layouts/full.txt")),
    ("gamepad", "搖桿", include_str!("layouts/gamepad.txt")),
];

const SECTION: &str = "---";
const ROW_GAP: f32 = 0.25;
pub const MIN_SPAN: f32 = 0.25;
pub const MAX_SPAN: f32 = 30.0;
pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 4.0;

/// 座標與大小以一顆標準鍵為單位。
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub name: String,
    /// 認不得的名稱沒有代碼，會以「名稱?」顯示在畫面上。
    pub code: Option<u16>,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// 同一組鍵盤或同一隻滑鼠的編號相同。
    pub group: usize,
    /// 所屬的組橫向與縱向放大幾倍；`w`、`h` 已經包含在內。
    pub scale: [f32; 2],
    /// 滑鼠或搖桿不顯示的部位，每個位元對應 `Device::regions` 的一項。
    pub hidden: u32,
    /// 每個部位塗上哪個重點色，見 `paint`。
    paint: u64,
}

/// `Key::paint` 裡每個部位佔幾個位元。
const PAINT_BITS: usize = 2;
const PAINT_MASK: u64 = (1 << PAINT_BITS) - 1;
const _: () = assert!(ACCENT_COUNT as u64 <= PAINT_MASK);

impl Key {
    /// 寫成檔案裡的名稱；`label` 為 None 時用預設標籤。
    pub fn new(name: &str, label: Option<&str>, [x, y, w, h]: [f32; 4]) -> Self {
        let (name, paints) = split(name, '#');
        let (name, parts) = split(name, '!');
        let known = keys::find(name);
        let regions = known.and_then(|k| Device::find(k.0)).map_or(&[][..], |d| d.regions);
        let region = |part: &str| regions.iter().position(|r| r.name.eq_ignore_ascii_case(part));
        let hidden = parts.into_iter().flat_map(|p| p.split('!')).filter_map(region).fold(0, |all, i| all | 1 << i);
        let paints = paints.into_iter().flat_map(|p| p.split('#')).filter_map(|p| {
            let (color, part) = p.split_at_checked(1)?;
            let color = color.parse().ok().filter(|c| *c <= ACCENT_COUNT)?;
            Some((if regions.is_empty() { 0 } else { region(part)? }, color))
        });
        let paints: Vec<(usize, usize)> = paints.collect();
        let label = match (label, known) {
            (Some(label), Some(_)) => label.to_owned(),
            (None, Some((_, label))) => label.to_owned(),
            (_, None) => format!("{name}?"),
        };
        let code = known.map(|k| k.0);
        let mut key = Self { name: name.to_owned(), code, label, x, y, w, h, group: 0, scale: [1.0; 2], hidden, paint: 0 };
        paints.into_iter().for_each(|(part, color)| key.set_paint(part, color));
        key
    }

    /// 塗上第幾個重點色，0 是原色。一般按鍵只有部位 0，滑鼠與搖桿對應 `Device::regions`。
    pub fn paint(&self, part: usize) -> usize {
        (self.paint >> (part * PAINT_BITS) & PAINT_MASK) as usize
    }

    pub fn set_paint(&mut self, part: usize, color: usize) {
        let shift = part * PAINT_BITS;
        self.paint = self.paint & !(PAINT_MASK << shift) | (color as u64) << shift;
    }

    /// 滑鼠或搖桿；一般按鍵是 None。
    pub fn device(&self) -> Option<&'static Device> {
        Device::find(self.code?)
    }

    fn place(&mut self, [x, y, w, h]: [f32; 4]) {
        (self.x, self.y, self.w, self.h) = (round(x), round(y), round(w), round(h));
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.x < other.x + other.w && other.x < self.x + self.w && self.y < other.y + other.h && other.y < self.y + self.h
    }
}

/// 縮放後會有除不盡的小數；統一到千分之一顆鍵，檔案才乾淨，也才比得出相同。
fn round(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

/// 所有按鍵的範圍：左、上、右、下。
pub fn bounds<'a>(keys: impl IntoIterator<Item = &'a Key>) -> Option<[f32; 4]> {
    keys.into_iter().map(|k| [k.x, k.y, k.x + k.w, k.y + k.h]).reduce(|a, b| {
        [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
    })
}

/// 移到左上角，四周不留空白；同組的鍵排在一起，組別從 0 編號。
pub fn normalize(keys: &mut [Key]) {
    if let Some([left, top, ..]) = bounds(&*keys) {
        for key in &mut *keys {
            key.place([key.x - left, key.y - top, key.w, key.h]);
        }
    }
    let order = groups(keys);
    for key in &mut *keys {
        key.group = order.iter().position(|g| *g == key.group).unwrap_or_default();
    }
    keys.sort_by_key(|k| k.group);
}

/// 依出現順序列出所有組別。
pub fn groups(keys: &[Key]) -> Vec<usize> {
    let mut groups = Vec::new();
    for key in keys {
        if !groups.contains(&key.group) {
            groups.push(key.group);
        }
    }
    groups
}

pub fn parse(text: &str) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut y = 0.0;
    let mut section = 0;
    for line in text.trim_start_matches('\u{feff}').trim_end().lines() {
        if line.trim() == SECTION {
            section += 1;
            continue;
        }
        if let Some(key) = parse_placed(line.trim()) {
            keys.push(Key { group: section, ..key });
            continue;
        }
        let tokens = || line.split_whitespace().take_while(|t| !t.starts_with("//"));
        if tokens().next().is_none() {
            // 整行註解不佔空間，只有空行才是間隔。
            if line.trim().is_empty() && !keys.is_empty() {
                y += ROW_GAP;
            }
            continue;
        }
        let mut x = 0.0;
        for token in tokens() {
            let (rest, label) = split(token, '=');
            let (name, size) = split(rest, ':');
            let (w, h, scale) = parse_size(size.unwrap_or("1"));
            if name != "_" {
                let key = Key::new(name, label.filter(|l| !l.is_empty()), [x, y, w, h]);
                keys.push(Key { group: section, scale, ..key });
            }
            x += w;
        }
        y += 1.0;
    }
    // 每隻滑鼠、每支搖桿自成一組，舊檔案沒有分組標記也一樣。
    for (i, key) in keys.iter_mut().enumerate().filter(|(_, k)| k.device().is_some()) {
        key.group = section + 1 + i;
    }
    normalize(&mut keys);
    keys
}

pub fn to_text(keys: &[Key]) -> String {
    let mut text = String::from("// 名稱:寬x高*縮放@x,y=標籤\n");
    for (i, k) in keys.iter().enumerate() {
        if i > 0 && keys[i - 1].group != k.group {
            let _ = writeln!(text, "{SECTION}");
        }
        text.push_str(&k.name);
        for (_, region) in k.device().map_or(&[][..], |d| d.regions).iter().enumerate().filter(|(i, _)| k.hidden & 1 << i != 0) {
            let _ = write!(text, "!{}", region.name);
        }
        let regions = k.device().map_or(&[][..], |d| d.regions);
        for (part, color) in (0..regions.len().max(1)).map(|i| (i, k.paint(i))).filter(|(_, color)| *color != 0) {
            let _ = write!(text, "#{color}{}", regions.get(part).map_or("", |r| r.name));
        }
        let _ = write!(text, ":{}x{}", k.w, k.h);
        match k.scale {
            [1.0, 1.0] => {}
            [x, y] if x == y => _ = write!(text, "*{x}"),
            [x, y] => _ = write!(text, "*{x}x{y}"),
        }
        let _ = write!(text, "@{},{}", k.x, k.y);
        if k.label != Key::new(&k.name, None, [0.0; 4]).label {
            let _ = write!(text, "={}", k.label.trim());
        }
        text.push('\n');
    }
    text
}

/// 自由擺放格式；不是這種格式時回傳 None。
fn parse_placed(line: &str) -> Option<Key> {
    let (rest, label) = split(line, '=');
    let (rest, position) = split(rest, '@');
    let (x, y) = position?.split_once(',')?;
    let (name, size) = split(rest, ':');
    let (w, h, scale) = parse_size(size.unwrap_or("1"));
    let at = [parse_number(x, 0.0), parse_number(y, 0.0), w, h];
    (!name.contains(char::is_whitespace)).then(|| Key { scale, ..Key::new(name, label, at) })
}

/// 從第二個字元找起，`=` 這類符號鍵本身才能當名稱。
fn split(s: &str, separator: char) -> (&str, Option<&str>) {
    match s.char_indices().skip(1).find(|&(_, c)| c == separator) {
        Some((i, _)) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    }
}

fn parse_size(size: &str) -> (f32, f32, [f32; 2]) {
    let (size, scale) = size.split_once('*').unwrap_or((size, "1"));
    let (w, h) = size.split_once('x').unwrap_or((size, "1"));
    let span = |s| parse_number(s, 1.0).clamp(MIN_SPAN, MAX_SPAN);
    let (x, y) = scale.split_once('x').unwrap_or((scale, scale));
    (span(w), span(h), [x, y].map(|s| parse_number(s, 1.0).clamp(MIN_SCALE, MAX_SCALE)))
}

fn parse_number(s: &str, default: f32) -> f32 {
    s.trim().parse().ok().filter(|n: &f32| n.is_finite()).map_or(default, |n| n.clamp(-1000.0, 1000.0))
}

/// 標準鍵盤上每顆鍵的位置；簡易模式依此排列。
pub static BOARD: LazyLock<Vec<Key>> = LazyLock::new(|| parse(BUILT_IN[1].2));

/// 空白鍵只延伸到同組其他鍵的右緣，至少這麼寬，只顯示左手區時才不會拖著一大段。
const MIN_SPACE: f32 = 3.0;
/// 主鍵區的右緣，不含編輯鍵與數字區。
const MAIN_RIGHT: f32 = 15.0;

fn standard(key: &Key) -> Option<&'static Key> {
    BOARD.iter().find(|k| k.code == key.code)
}

/// 標準鍵盤的左上角落在版面的哪裡、放大幾倍。
#[derive(Clone, Copy)]
struct Frame {
    x: f32,
    y: f32,
    scale: [f32; 2],
}

/// 取中位數，少數被搬走或改大小的鍵不會帶著整組跑。
fn frame(keys: &[Key], group: usize) -> Option<Frame> {
    let keys = || keys.iter().filter(|k| k.group == group);
    let median = |mut values: Vec<f32>| {
        values.sort_by(f32::total_cmp);
        values.get(values.len() / 2).copied()
    };
    let scale = [median(keys().map(|k| k.scale[0]).collect())?, median(keys().map(|k| k.scale[1]).collect())?];
    let along = |offset: &dyn Fn(&Key, &Key) -> f32| median(keys().filter_map(|k| Some(offset(k, standard(k)?))).collect());
    Some(Frame { x: along(&|k, s| k.x - s.x * scale[0])?, y: along(&|k, s| k.y - s.y * scale[1])?, scale })
}

/// 把一組鍵盤排成標準位置。標準鍵盤上沒有的鍵留在原處。
fn arrange_at(keys: &mut [Key], group: usize, at: Frame) {
    let others = keys.iter().filter(|k| k.group == group && k.name != "Space");
    let right = others.filter_map(standard).map(|s| s.x + s.w).filter(|r| *r <= MAIN_RIGHT).fold(0.0, f32::max);
    for key in keys.iter_mut().filter(|k| k.group == group) {
        let Some(s) = standard(key) else { continue };
        let w = if s.name == "Space" { (right - s.x).max(MIN_SPACE).min(s.w) } else { s.w };
        let [sx, sy] = at.scale;
        key.place([at.x + s.x * sx, at.y + s.y * sy, w * sx, s.h * sy]);
        key.scale = at.scale;
    }
}

fn group_bounds(keys: &[Key], group: usize) -> Option<[f32; 4]> {
    bounds(keys.iter().filter(|k| k.group == group))
}

/// 一組變大或變小後，讓旁邊的組跟著移動，間距維持不變。
fn keep_gaps(keys: &mut [Key], group: usize, old: [f32; 4]) {
    let Some(new) = group_bounds(keys, group) else { return };
    for other in groups(keys).into_iter().filter(|g| *g != group) {
        let Some([left, top, right, bottom]) = group_bounds(keys, other) else { continue };
        let beside = top < old[3] && old[1] < bottom;
        let (dx, dy) = if beside && left >= old[2] {
            (new[2] - old[2], 0.0)
        } else if beside && right <= old[0] {
            (new[0] - old[0], 0.0)
        } else if top >= old[3] {
            (0.0, new[3] - old[3])
        } else if bottom <= old[1] {
            (0.0, new[1] - old[1])
        } else {
            continue;
        };
        for key in keys.iter_mut().filter(|k| k.group == other) {
            key.place([key.x + dx, key.y + dy, key.w, key.h]);
        }
    }
}

/// 把所有鍵盤排回標準位置；各組的整體縮放不變。
pub fn arrange(keys: &mut [Key]) {
    for group in groups(keys) {
        let (Some(old), Some(at)) = (group_bounds(keys, group), frame(keys, group)) else { continue };
        arrange_at(keys, group, at);
        keep_gaps(keys, group, old);
    }
}

pub fn is_arranged(keys: &[Key]) -> bool {
    let mut arranged = keys.to_vec();
    arrange(&mut arranged);
    same_geometry(&arranged, keys)
}

fn same_geometry(a: &[Key], b: &[Key]) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    a.iter().zip(b).all(|(a, b)| {
        near(a.x, b.x) && near(a.y, b.y) && near(a.w, b.w) && near(a.h, b.h) && near(a.scale[0], b.scale[0]) && near(a.scale[1], b.scale[1])
    })
}

/// 存檔後看起來是否相同；不計較按鍵加入的先後與整體位置。
pub fn same(a: &[Key], b: &[Key]) -> bool {
    let sorted = |keys: &[Key]| {
        let mut keys = keys.to_vec();
        normalize(&mut keys);
        keys.sort_by(|a, b| (a.group, &a.name).cmp(&(b.group, &b.name)));
        keys
    };
    let (a, b) = (sorted(a), sorted(b));
    let alike = |(a, b): (&Key, &Key)| {
        (&a.name, a.group, &a.label, a.hidden, a.paint) == (&b.name, b.group, &b.label, b.hidden, b.paint)
    };
    a.len() == b.len() && a.iter().zip(&b).all(alike) && same_geometry(&a, &b)
}

/// 在一組鍵盤裡顯示或隱藏一顆鍵。簡易模式一律照標準位置排；進階模式不動其他鍵，
/// 標準位置被佔用時往右找空位。
pub fn toggle(keys: &mut Vec<Key>, group: usize, key: &Key, advanced: bool) {
    let old = group_bounds(keys, group);
    let corner = old.map_or((0.0, 0.0), |b| (b[0], b[1]));
    let at = frame(keys, group).unwrap_or(Frame { x: corner.0, y: corner.1, scale: [1.0; 2] });
    if let Some(i) = keys.iter().position(|k| k.group == group && k.code == key.code) {
        keys.remove(i);
    } else {
        let mut key = Key { group, scale: at.scale, ..Key::new(&key.name, None, [key.x, key.y, key.w, key.h]) };
        let [sx, sy] = at.scale;
        key.place([at.x + key.x * sx, at.y + key.y * sy, key.w * sx, key.h * sy]);
        while let Some(blocker) = keys.iter().find(|k| advanced && k.overlaps(&key)) {
            key.x = blocker.x + blocker.w;
        }
        // 同組的鍵排在一起，存檔後順序才不會變。
        let end = keys.iter().rposition(|k| k.group == group).map_or(keys.len(), |i| i + 1);
        keys.insert(end, key);
    }
    if !advanced {
        arrange_at(keys, group, at);
        if let Some(old) = old {
            keep_gaps(keys, group, old);
        }
    }
}

/// 顯示或隱藏滑鼠、搖桿的一個部位；留下的部位原地不動，全部隱藏等於移除。
pub fn toggle_part(keys: &mut Vec<Key>, group: usize, region: usize) {
    let Some(i) = keys.iter().position(|k| k.group == group && k.device().is_some()) else { return };
    let Some(device) = keys[i].device() else { return };
    let key = &mut keys[i];
    let hidden = key.hidden ^ 1 << region;
    let (Some(from), Some(to)) = (device.extent(key.hidden), device.extent(hidden)) else {
        keys.remove(i);
        return;
    };
    let old = [key.x, key.y, key.x + key.w, key.y + key.h];
    let (ux, uy) = (key.w / from[2], key.h / from[3]);
    key.place([key.x + (to[0] - from[0]) * ux, key.y + (to[1] - from[1]) * uy, to[2] * ux, to[3] * uy]);
    key.hidden = hidden;
    keep_gaps(keys, group, old);
}

/// 以 `anchor` 為固定點縮放選取的鍵；`factor` 是橫向與縱向的倍率。選取整組時旁邊的組會讓位。
pub fn scale(keys: &mut [Key], selected: &BTreeSet<usize>, factor: [f32; 2], anchor: [f32; 2]) {
    let Some(&first) = selected.first() else { return };
    let limited = |axis: usize| {
        let scales = || selected.iter().map(|&i| keys[i].scale[axis]);
        let (small, large) = (scales().fold(f32::MAX, f32::min), scales().fold(0.0, f32::max));
        factor[axis].max(MIN_SCALE / small).min(MAX_SCALE / large)
    };
    let [fx, fy] = [limited(0), limited(1)];
    let group = keys[first].group;
    let whole = selected.iter().all(|&i| keys[i].group == group)
        && keys.iter().filter(|k| k.group == group).count() == selected.len();
    let old = group_bounds(keys, group);
    for &i in selected {
        let k = &mut keys[i];
        k.place([anchor[0] + (k.x - anchor[0]) * fx, anchor[1] + (k.y - anchor[1]) * fy, k.w * fx, k.h * fy]);
        k.scale = [round(k.scale[0] * fx), round(k.scale[1] * fy)];
    }
    if let (true, Some(old)) = (whole, old) {
        keep_gaps(keys, group, old);
    }
}

/// 加入一組，放在最右邊、底部對齊；回傳組別。
pub fn add_group(keys: &mut Vec<Key>, mut added: Vec<Key>) -> usize {
    const GAP: f32 = 0.5;
    let group = keys.iter().map(|k| k.group + 1).max().unwrap_or(0);
    let [left, _, _, bottom] = bounds(&added).unwrap_or_default();
    let (x, y) = bounds(&*keys).map_or((0.0, 0.0), |b| (b[2] + GAP - left, b[3] - bottom));
    for key in &mut added {
        (key.x, key.y, key.group) = (key.x + x, key.y + y, group);
    }
    keys.append(&mut added);
    group
}

/// 可以直接加入的滑鼠與搖桿（名稱, 按鍵）。
pub fn devices() -> impl Iterator<Item = (&'static str, Vec<Key>)> {
    DEVICES.iter().map(|d| {
        let [w, h] = d.size().map(round);
        (d.label, vec![Key::new(d.name, None, [0.0, 0.0, w, h])])
    })
}

/// 可以直接加入的鍵盤範圍（名稱, 按鍵）。
pub fn keyboards() -> [(&'static str, Vec<Key>); 5] {
    const TKL_RIGHT: f32 = 18.25;
    let pick = |wanted: &dyn Fn(&Key) -> bool| {
        let mut keys: Vec<Key> = BOARD.iter().filter(|k| wanted(k)).cloned().collect();
        arrange_at(&mut keys, 0, Frame { x: 0.0, y: 0.0, scale: [1.0; 2] });
        keys
    };
    let left = parse(BUILT_IN[0].2);
    [
        ("左手區", pick(&|k| left.iter().any(|l| l.code == k.code))),
        ("數字區", pick(&|k| k.x >= TKL_RIGHT)),
        ("方向鍵", pick(&|k| matches!(k.name.as_str(), "Up" | "Down" | "Left" | "Right"))),
        ("無數字區", pick(&|k| k.x < TKL_RIGHT)),
        ("全鍵盤", pick(&|_| true)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at<'a>(keys: &'a [Key], group: usize, name: &str) -> &'a Key {
        keys.iter().find(|k| k.group == group && k.name == name).unwrap()
    }

    fn board(name: &str) -> &'static Key {
        BOARD.iter().find(|k| k.name == name).unwrap()
    }

    #[test]
    fn simple_mode_follows_the_standard_keyboard() {
        let original = parse(BUILT_IN[0].2);
        let mut keys = original.clone();
        let gap = |keys: &[Key]| at(keys, 1, "Mouse").x - group_bounds(keys, 0).unwrap()[2];
        let before = gap(&keys);
        toggle(&mut keys, 0, board("8"), false);
        assert_eq!(at(&keys, 0, "8").x, at(&keys, 0, "5").x + 3.0);
        assert_eq!(at(&keys, 0, "8").y, at(&keys, 0, "5").y);
        assert_eq!(gap(&keys), before, "滑鼠讓出位置");
        assert!(is_arranged(&keys));
        toggle(&mut keys, 0, board("8"), false);
        assert_eq!(keys, original, "關掉後回到原樣");
    }

    #[test]
    fn scaled_groups_stay_arranged_and_survive_saving() {
        let original = parse(BUILT_IN[0].2);
        let mut keys = original.clone();
        let keyboard: BTreeSet<usize> = (0..keys.len()).filter(|&i| keys[i].group == 0).collect();
        scale(&mut keys, &keyboard, [1.35; 2], [0.0, 0.0]);
        assert!(is_arranged(&keys));
        assert_eq!((at(&keys, 0, "W").w, at(&keys, 1, "Mouse").w), (1.35, 4.0), "只有選取的那組變大");
        let gap = |keys: &[Key]| at(keys, 1, "Mouse").x - group_bounds(keys, 0).unwrap()[2];
        assert!((gap(&keys) - gap(&original)).abs() < 0.01);
        toggle(&mut keys, 0, board("8"), false);
        assert!((at(&keys, 0, "8").x - at(&keys, 0, "5").x - 3.0 * 1.35).abs() < 0.01);
        toggle(&mut keys, 0, board("8"), false);
        assert!(same(&parse(&to_text(&keys)), &keys));
        assert!(is_arranged(&parse(&to_text(&keys))));
        scale(&mut keys, &keyboard, [1.0 / 1.35; 2], [0.0, 0.0]);
        assert!(same(&keys, &original));
        scale(&mut keys, &keyboard, [1.5, 1.0], [0.0, 0.0]);
        assert_eq!((at(&keys, 0, "W").w, at(&keys, 0, "W").h), (1.5, 1.0), "只拉寬");
        assert!(is_arranged(&keys) && same(&parse(&to_text(&keys)), &keys));
        toggle(&mut keys, 0, board("F1"), false);
        assert_eq!(at(&keys, 0, "F1").scale, [1.5, 1.0]);
        scale(&mut keys, &keyboard, [1000.0, 1.0], [0.0, 0.0]);
        assert_eq!(keys[0].scale, [MAX_SCALE, 1.0]);
    }

    #[test]
    fn hiding_mouse_parts_trims_the_empty_space() {
        let original = parse(BUILT_IN[0].2);
        let mut keys = original.clone();
        toggle_part(&mut keys, 1, 4);
        assert_eq!(at(&keys, 1, "Mouse").w, 4.0, "還有另一顆側鍵");
        toggle_part(&mut keys, 1, 5);
        assert!(at(&keys, 1, "Mouse").w < 3.1);
        assert!(to_text(&keys).contains("Mouse!Forward!Back:"));
        assert!(same(&parse(&to_text(&keys)), &keys));
        toggle_part(&mut keys, 1, 4);
        toggle_part(&mut keys, 1, 5);
        assert!(same(&keys, &original));
        for region in 0..keys.last().and_then(Key::device).unwrap().regions.len() {
            toggle_part(&mut keys, 1, region);
        }
        assert!(keys.iter().all(|k| k.device().is_none()));
    }

    #[test]
    fn devices_survive_saving() {
        let mut keys = Vec::new();
        for (_, device) in devices() {
            add_group(&mut keys, device);
        }
        toggle_part(&mut keys, 2, 4);
        normalize(&mut keys);
        assert_eq!(groups(&keys).len(), 4);
        assert!(to_text(&keys).contains("PS5!Body:"));
        assert!(same(&parse(&to_text(&keys)), &keys));
    }

    #[test]
    fn painted_keys_survive_saving_and_arranging() {
        let original = parse(BUILT_IN[0].2);
        let mut keys = original.clone();
        let w = keys.iter().position(|k| k.name == "W").unwrap();
        let mouse = keys.iter().position(|k| k.name == "Mouse").unwrap();
        keys[w].set_paint(0, 3);
        keys[w].set_paint(0, 1);
        keys[mouse].set_paint(0, 2);
        keys[mouse].set_paint(5, 3);
        toggle_part(&mut keys, 1, 4);
        assert!(!same(&keys, &original));
        let text = to_text(&keys);
        assert!(text.contains("W#1:") && text.contains("Mouse!Forward#2Left#3Back:"), "{text}");
        assert_eq!(parse(&text), keys);
        toggle(&mut keys, 0, board("8"), false);
        assert_eq!((at(&keys, 0, "W").paint(0), at(&keys, 1, "Mouse").paint(5)), (1, 3));
        toggle(&mut keys, 0, board("8"), false);
        toggle_part(&mut keys, 1, 4);
        keys[w].set_paint(0, 0);
        (0..6).for_each(|i| keys[mouse].set_paint(i, 0));
        assert!(same(&keys, &original), "恢復原色");
        // 手寫的錯誤不影響其他部分。
        let keys = parse("W#9 A# S#字 D#2=右 Mouse#1Nose#1Left:4x5");
        let paints: Vec<usize> = keys.iter().map(|k| k.paint(0)).collect();
        assert_eq!((paints, keys[3].label.as_str()), (vec![0, 0, 0, 2, 1], "右"));
    }

    #[test]
    fn groups_are_independent() {
        let mut keys = parse(BUILT_IN[0].2);
        let [_, (_, numpad), ..] = keyboards();
        let group = add_group(&mut keys, numpad.clone());
        assert_eq!(add_group(&mut keys, numpad), group + 1);
        toggle(&mut keys, group, board("Num7"), false);
        assert!(keys.iter().any(|k| k.group == group + 1 && k.name == "Num7"));
        assert!(!keys.iter().any(|k| k.group == group && k.name == "Num7"));
        assert!(is_arranged(&keys));
        for (i, a) in keys.iter().enumerate() {
            assert!(keys[i + 1..].iter().all(|b| !a.overlaps(b)), "{} 重疊", a.name);
        }
        normalize(&mut keys);
        assert_eq!(parse(&to_text(&keys)), keys);
    }

    #[test]
    fn arranging_restores_moved_keys() {
        let original = parse(BUILT_IN[0].2);
        let mut keys = original.clone();
        let i = keys.iter().position(|k| k.name == "W").unwrap();
        keys[i].place([2.0, -3.0, 2.0, 2.0]);
        assert!(!is_arranged(&keys));
        arrange(&mut keys);
        normalize(&mut keys);
        assert_eq!(keys, original);
    }

    #[test]
    fn advanced_mode_keeps_other_keys_in_place() {
        let mut keys = parse("W:1x1@0,0\nE:1x1@1,0\nD:1x1@2,0");
        let before = keys.clone();
        toggle(&mut keys, 0, board("R"), true);
        assert_eq!(keys[..3], before);
        assert_eq!((keys[3].x, keys[3].y), (3.0, 0.0), "被佔用時往右找空位");
    }

    #[test]
    fn presets_are_arranged() {
        for (name, keys) in keyboards() {
            assert!(!keys.is_empty() && is_arranged(&keys), "{name}");
        }
    }

    #[test]
    fn parses_sizes_labels_and_gaps() {
        let keys = parse("Esc _:0.5 W:2x3=前進 // 註解\n// 整行註解\n\n= =:2 ==等於\n");
        assert_eq!(keys.len(), 5);
        assert_eq!((keys[1].x, keys[1].w, keys[1].h), (1.5, 2.0, 3.0));
        assert_eq!(keys[1].label, "前進");
        assert_eq!((keys[2].code, keys[2].y), (Some(0x0D), 1.25));
        assert_eq!(keys[3].w, 2.0);
        assert_eq!(keys[4].label, "等於");
    }

    #[test]
    fn bad_input_stays_visible_and_bounded() {
        let keys = parse("Foo W:abc E:NaN R:99999 T:-5");
        assert_eq!((keys[0].code, keys[0].label.as_str()), (None, "Foo?"));
        assert_eq!((keys[1].w, keys[2].w, keys[3].w, keys[4].w), (1.0, 1.0, MAX_SPAN, 0.25));
        assert!(parse(" \n// 只有註解\n").is_empty());
    }

    #[test]
    fn free_placement_round_trips() {
        let mut keys = vec![
            Key::new("W", Some("向 前 走 // =@"), [0.25, 0.0, 1.0, 1.0]),
            Key::new("Space", Some(""), [0.0, 1.5, 6.25, 1.0]),
            Key::new("Foo", None, [3.0, 0.0, 1.0, 2.0]),
        ];
        assert_eq!(parse(&to_text(&keys)), keys);
        keys[2].group = 1;
        assert_eq!(parse(&to_text(&keys)), keys);
        for (id, _, text) in BUILT_IN {
            let keys = parse(text);
            assert_eq!(parse(&to_text(&keys)), keys, "{id}");
            assert!(is_arranged(&keys), "{id}");
        }
    }

    #[test]
    fn removes_empty_margins() {
        let keys = parse("W:1x1@-3,2\nS:1x1@-3,3\n");
        assert_eq!((keys[0].x, keys[0].y, keys[1].y), (0.0, 0.0, 1.0));
    }

    #[test]
    fn built_in_layouts_are_valid_and_do_not_overlap() {
        for (id, _, text) in BUILT_IN {
            let keys = parse(text);
            for (i, a) in keys.iter().enumerate() {
                assert!(a.code.is_some(), "{id}: {}", a.label);
                for b in &keys[i + 1..] {
                    assert!(!a.overlaps(b), "{id}: {} 與 {} 重疊", a.name, b.name);
                    assert_ne!(a.code, b.code, "{id}: {} 重複", a.name);
                }
            }
        }
    }

    #[test]
    fn built_in_layouts_have_the_expected_content() {
        assert_eq!(parse(BUILT_IN[1].2).len(), 104);
        let (_, xbox) = devices().find(|d| d.0 == "Xbox").unwrap();
        assert_eq!(parse(BUILT_IN[2].2), xbox, "與從選單加入的一樣大");
    }
}

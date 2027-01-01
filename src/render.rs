//! 把版面畫成像素。只在版面或外觀改變時執行；按鍵時只複製畫好的區塊。

use crate::{
    config::{self, Look, Rgba, Style},
    device::{AXES, Device, Role},
    keys::PAD_CODES,
    layout::Key,
};
use std::ptr::null_mut;
use tiny_skia::{FillRule, Paint, Path, Pixmap, Stroke, Transform};
use windows_sys::{
    Win32::{Foundation::*, Graphics::Gdi::*},
    w,
};

/// 文字先放大畫再縮小，邊緣比 GDI 內建的反鋸齒平滑。
const TEXT_SCALE: i32 = 4;
/// 版面再大也不超過這個邊長，寫錯的版面檔不會吃光記憶體。
const MAX_SIDE: f32 = 4096.0;
/// 蘑菇頭的半徑與移動距離，相對於底座半徑；兩者相加剛好不超出底座。
const STICK_CAP: f32 = 0.7;
const STICK_TRAVEL: f32 = 0.3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    fn right(self) -> usize {
        self.x + self.w
    }

    fn bottom(self) -> usize {
        self.y + self.h
    }

    pub fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self { x, y, w: self.right().max(other.right()) - x, h: self.bottom().max(other.bottom()) - y }
    }

    fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// 沒有重疊時寬或高是 0。
    fn overlap(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        Self { x, y, w: right.saturating_sub(x), h: bottom.saturating_sub(y) }
    }
}

/// 由上往下的預乘 alpha BGRA。
#[derive(Clone)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

impl Image {
    fn new(width: usize, height: usize) -> Self {
        Self { width, height, pixels: vec![0; width * height] }
    }
}

/// 畫面上要反映的輸入：哪些代碼按下、各類比軸的位置。
pub struct State<'a> {
    pub is_down: &'a dyn Fn(u16) -> bool,
    /// 編號見 `axis`；搖桿是 -1 到 1，扳機是 0 到 1。
    pub axis: &'a dyn Fn(usize) -> f32,
}

/// 第 `pad` 種搖桿的第 `axis` 個類比軸在 `State` 裡的編號。
pub const fn axis(pad: usize, axis: usize) -> usize {
    pad * AXES + axis
}

pub const AXIS_COUNT: usize = PAD_CODES.len() * AXES;

/// 會亮起的範圍。
struct Part {
    rect: Rect,
    /// 以 `rect` 為範圍；None 代表整個矩形。
    mask: Option<Vec<bool>>,
    lit_by: Lit,
}

enum Lit {
    Code(u16),
    /// 依這個軸的大小由下往上亮。
    Level(usize),
}

/// 會移動的蘑菇頭，畫在底座上。
struct Cap {
    /// 移動時會碰到的範圍。
    reach: Rect,
    code: u16,
    axis: usize,
    travel: [f32; 2],
    idle: Image,
    pressed: Image,
}

pub struct Cell {
    rect: Rect,
    parts: Vec<Part>,
    caps: Vec<Cap>,
}

impl Cell {
    /// 這個代碼改變時需要重畫的範圍。
    pub fn changed_by_code(&self, code: u16) -> Option<Rect> {
        let parts = self.parts.iter().filter(|p| matches!(p.lit_by, Lit::Code(c) if c == code)).map(|p| p.rect);
        parts.chain(self.caps.iter().filter(|c| c.code == code).map(|c| c.reach)).reduce(Rect::union)
    }

    /// 這個軸改變時需要重畫的範圍。
    pub fn changed_by_axis(&self, axis: usize) -> Option<Rect> {
        let parts = self.parts.iter().filter(|p| matches!(p.lit_by, Lit::Level(a) if a == axis)).map(|p| p.rect);
        let caps = self.caps.iter().filter(|c| c.axis == axis || c.axis + 1 == axis).map(|c| c.reach);
        parts.chain(caps).reduce(Rect::union)
    }

    pub fn whole(&self) -> Rect {
        self.rect
    }
}

pub struct Sheet {
    pub idle: Image,
    pressed: Image,
    /// 與傳入的按鍵順序相同。
    pub cells: Vec<Cell>,
}

impl Sheet {
    /// 依目前的輸入，把一顆鍵在 `area` 內的部分重畫到與整張圖同大小的 `target`。
    /// 碰到蘑菇頭時範圍會擴大到整個蘑菇頭；回傳實際重畫的範圍。
    pub fn paint(&self, target: &mut [u32], cell: &Cell, mut area: Rect, state: &State) -> Rect {
        while let Some(cap) = cell.caps.iter().find(|c| !c.reach.overlap(area).is_empty() && c.reach.union(area) != area) {
            area = cap.reach.union(area);
        }
        let width = self.idle.width;
        let row = |r: Rect, y: usize| y * width + r.x..y * width + r.right();
        for y in area.y..area.bottom() {
            target[row(area, y)].copy_from_slice(&self.idle.pixels[row(area, y)]);
        }
        for part in &cell.parts {
            let level = match part.lit_by {
                Lit::Code(code) => f32::from((state.is_down)(code)),
                Lit::Level(axis) => (state.axis)(axis).clamp(0.0, 1.0),
            };
            let dark = part.rect.h - (part.rect.h as f32 * level).round() as usize;
            let lit = Rect { y: part.rect.y + dark, h: part.rect.h - dark, ..part.rect };
            let lit = lit.overlap(area);
            if lit.is_empty() {
                continue;
            }
            for y in lit.y..lit.bottom() {
                let (to, from) = (&mut target[row(lit, y)], &self.pressed.pixels[row(lit, y)]);
                match &part.mask {
                    None => to.copy_from_slice(from),
                    Some(mask) => {
                        let mask = &mask[(y - part.rect.y) * part.rect.w + lit.x - part.rect.x..];
                        for ((to, from), _) in to.iter_mut().zip(from).zip(mask).filter(|(_, lit)| **lit) {
                            *to = *from;
                        }
                    }
                }
            }
        }
        for cap in cell.caps.iter().filter(|c| !c.reach.overlap(area).is_empty()) {
            let image = if (state.is_down)(cap.code) { &cap.pressed } else { &cap.idle };
            // 搖桿可以推到方形的角落，畫面上限制在圓形底座內。
            let (x, y) = ((state.axis)(cap.axis), (state.axis)(cap.axis + 1));
            let over = x.hypot(y).max(1.0);
            let place = |v: f32, travel: f32, room: usize| {
                (room as f32 / 2.0 + v / over * travel).round().clamp(0.0, room as f32) as usize
            };
            let left = cap.reach.x + place(x, cap.travel[0], cap.reach.w - image.width);
            let top = cap.reach.y + place(y, cap.travel[1], cap.reach.h - image.height);
            for (i, from) in image.pixels.chunks_exact(image.width).enumerate() {
                let start = (top + i) * width + left;
                for (to, from) in target[start..start + image.width].iter_mut().zip(from) {
                    *to = over_premultiplied(*to, *from);
                }
            }
        }
        area
    }
}

/// 把預乘 alpha 的 `top` 疊在 `bottom` 上。
fn over_premultiplied(bottom: u32, top: u32) -> u32 {
    let rest = 255 - (top >> 24);
    match rest {
        0 => top,
        255 => bottom,
        _ => {
            let [b, t] = [bottom, top].map(u32::to_le_bytes);
            u32::from_le_bytes(std::array::from_fn(|i| t[i].saturating_add(((b[i] as u32 * rest + 127) / 255) as u8)))
        }
    }
}

/// `keys` 的座標必須從 0 開始（見 `layout::normalize`）；`key_size` 是一顆標準鍵的像素寬高，
/// `base` 是沒有縮放時的邊長：文字不會比那時小，圓角維持那時的大小。
pub fn draw(keys: &[Key], look: &Look, key_size: [u32; 2], base: u32) -> Sheet {
    let extent = |far: &dyn Fn(&Key) -> f32| keys.iter().map(far).fold(1.0, f32::max);
    let unit = [
        (key_size[0] as f32).min(MAX_SIDE / extent(&|k| k.x + k.w)),
        (key_size[1] as f32).min(MAX_SIDE / extent(&|k| k.y + k.h)),
    ];
    let px = |v: f32, axis: usize| (v * unit[axis]).round() as usize;
    let rects: Vec<Rect> = keys
        .iter()
        .map(|k| {
            let (x, y) = (px(k.x, 0), px(k.y, 1));
            Rect { x, y, w: px(k.x + k.w, 0) - x, h: px(k.y + k.h, 1) - y }
        })
        .collect();
    let width = rects.iter().map(|r| r.right()).max().unwrap_or(1).max(1);
    let height = rects.iter().map(|r| r.bottom()).max().unwrap_or(1).max(1);
    let (mut idle, mut pressed) = (Image::new(width, height), Image::new(width, height));

    let mut cells = Vec::with_capacity(keys.len());
    for (key, rect) in keys.iter().zip(rects) {
        // 文字與線條看短邊，拉寬或拉高時不會變形。
        let unit = (unit[0] * key.scale[0]).min(unit[1] * key.scale[1]);
        let size = Size { unit, base: base as f32 };
        let cell = if let Some(device) = key.device() {
            draw_device(&mut idle, &mut pressed, rect, device, key, look, size)
        } else {
            draw_key(&mut idle, &mut pressed, rect, key, look, size);
            let part = |code| Part { rect, mask: None, lit_by: Lit::Code(code) };
            Cell { rect, parts: key.code.map(part).into_iter().collect(), caps: Vec::new() }
        };
        cells.push(cell);
    }
    Sheet { idle, pressed, cells }
}

/// 一顆標準鍵的像素：`unit` 是縮放後的短邊，`base` 是沒有縮放時的邊長。
#[derive(Clone, Copy)]
struct Size {
    unit: f32,
    base: f32,
}

impl Size {
    /// 縮小時文字維持原本的大小，倍率以縮放後的大小為準。
    fn text(self) -> f32 {
        (self.base / self.unit).max(1.0)
    }
}

/// 0–1、未預乘的 [r, g, b, a]。
type Color = [f32; 4];

fn color(c: Rgba) -> Color {
    c.bytes().map(|b| b as f32 / 255.0)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// 只改變明暗，不透明度不變。
fn shade(c: Color, toward: f32, amount: f32) -> Color {
    mix(c, [toward, toward, toward, c[3]], amount)
}

/// 疊到既有像素上；`coverage` 是形狀在這個像素的覆蓋率。
fn blend(pixel: &mut u32, c: Color, coverage: f32) {
    let alpha = c[3] * coverage;
    if alpha <= 0.0 {
        return;
    }
    let [b, g, r, a] = pixel.to_le_bytes().map(|v| v as f32 / 255.0);
    let over = |new: f32, old: f32| ((new * alpha + old * (1.0 - alpha)) * 255.0).round() as u8;
    *pixel = u32::from_le_bytes([over(c[2], b), over(c[1], g), over(c[0], r), over(1.0, a)]);
}

/// 圓角矩形：左、上、右、下、圓角半徑。
#[derive(Clone, Copy)]
struct Shape([f32; 5]);

impl Shape {
    fn coverage(self, x: usize, y: usize) -> f32 {
        let [left, top, right, bottom, radius] = self.0;
        let (hw, hh) = ((right - left) / 2.0, (bottom - top) / 2.0);
        let r = radius.min(hw).min(hh).max(0.0);
        let dx = (x as f32 + 0.5 - left - hw).abs() - hw + r;
        let dy = (y as f32 + 0.5 - top - hh).abs() - hh + r;
        let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
        (0.5 - distance).clamp(0.0, 1.0)
    }

    fn inset(self, left: f32, top: f32, right: f32, bottom: f32) -> Self {
        let [l, t, r, b, radius] = self.0;
        Self([l + left, t + top, r - right, b - bottom, radius - left.min(top).min(right)])
    }
}

fn draw_key(idle: &mut Image, pressed: &mut Image, rect: Rect, key: &Key, look: &Look, size: Size) {
    let unit = size.unit;
    let gap = (unit * 0.03).max(1.0);
    let (w, h) = (rect.w as f32, rect.h as f32);
    let outer = Shape([gap, gap, w - gap, h - gap, look.corner as f32 / config::KEY_SIZE as f32 * size.base]);
    let c = &look.colors;
    let (fill, ink) = look.idle(key.paint(0));

    for (image, fill, ink, is_pressed) in
        [(idle, color(fill), color(ink), false), (pressed, color(c.pressed_key), color(c.pressed_text), true)]
    {
        // 鍵帽按下時頂面下沉，露出的側面變少。
        let (body, face) = match look.style {
            Style::Keycap => {
                let (side, travel) = (unit * 0.055, if is_pressed { unit * 0.05 } else { 0.0 });
                (outer.inset(0.0, travel, 0.0, 0.0), outer.inset(side, unit * 0.03 + travel, side, unit * 0.125 - travel))
            }
            Style::Flat => (outer, outer),
            Style::Outline => (outer, { let line = line_width(unit); outer.inset(line, line, line, line) }),
        };
        let edge = match look.style {
            Style::Keycap => shade(fill, 0.0, 0.38),
            Style::Flat => fill,
            Style::Outline if is_pressed => fill,
            Style::Outline => ink,
        };
        let [left, top, right, bottom, _] = face.0;
        let center = (top + bottom) / 2.0;
        let text = text_mask(&key.label, rect.w, rect.h, [w / 2.0, center], unit * size.text(), [right - left, bottom - top]);
        for y in 0..rect.h {
            let surface = if look.style == Style::Keycap {
                let t = ((y as f32 - top) / (bottom - top).max(1.0)).clamp(0.0, 1.0);
                shade(fill, 1.0, 0.16 * (1.0 - t))
            } else {
                fill
            };
            for x in 0..rect.w {
                let pixel = &mut image.pixels[(rect.y + y) * image.width + rect.x + x];
                blend(pixel, mix(edge, surface, face.coverage(x, y)), body.coverage(x, y));
                blend(pixel, ink, text[y * rect.w + x]);
            }
        }
    }
}

fn draw_device(
    idle: &mut Image,
    pressed: &mut Image,
    rect: Rect,
    device: &Device,
    key: &Key,
    look: &Look,
    size: Size,
) -> Cell {
    let unit = size.unit;
    let mut cell = Cell { rect, parts: Vec::new(), caps: Vec::new() };
    let gap = (unit * 0.03).max(1.0) + line_width(unit) / 2.0;
    let (x, y) = (rect.x as f32, rect.y as f32);
    let target = tiny_skia::Rect::from_ltrb(x + gap, y + gap, x + rect.w as f32 - gap, y + rect.h as f32 - gap);
    let corner = look.corner as f32 / config::CORNER as f32;
    let Some(place) = target.and_then(|t| device.place(key.hidden, t, corner, size.base)) else { return cell };
    let axis = |index: usize| axis(PAD_CODES.iter().position(|c| *c == device.code).unwrap_or_default(), index);
    let c = &look.colors;
    // 搖桿的按鍵疊在外殼上，外殼深一點才分得出來。
    let base = shade(color(c.key), 0.0, 0.4);

    for (i, region) in device.regions.iter().enumerate().filter(|(i, _)| key.hidden & 1 << i == 0) {
        // 先換算成像素座標再描邊，長寬比例改變時線條粗細仍一致。
        let path = region.placed(&place);
        let area = pixel_bounds(&path, unit).overlap(rect);
        let layer = Layer { path: &path, area, glyph: region.glyph, look, unit, text: size.text(), letters: region.placed_text(&place), sinks: !matches!(region.role, Role::Trigger(_)) };
        let (fill, ink) = look.idle(key.paint(i));
        let idle_paint = Ink { fill: color(fill), ink: color(ink), pressed: false };
        let lit_paint = Ink { fill: color(c.pressed_key), ink: color(c.pressed_text), pressed: true };
        match &region.role {
            Role::Base | Role::Plain => {
                let plain = matches!(region.role, Role::Base) && key.paint(i) == 0;
                let fill = if plain { base } else { idle_paint.fill };
                for image in [&mut *idle, &mut *pressed] {
                    layer.draw(image, [0, 0], Ink { fill, ..idle_paint });
                }
            }
            Role::Stick(code, first) => {
                let well = Layer { glyph: "", ..layer };
                for image in [&mut *idle, &mut *pressed] {
                    well.draw_flat(image, shade(base, 0.0, 0.45), color(c.text));
                }
                let (w, h) = (path.bounds().width() / 2.0, path.bounds().height() / 2.0);
                let center = (path.bounds().left() + w, path.bounds().top() + h);
                let shrink = Transform::from_translate(-center.0, -center.1)
                    .post_scale(STICK_CAP, STICK_CAP)
                    .post_translate(center.0, center.1);
                let cap = path.clone().transform(shrink).expect("內建路徑可縮放");
                let cap_area = pixel_bounds(&cap, unit).overlap(rect);
                let cap_layer = Layer { path: &cap, area: cap_area, ..layer };
                let sprite = |ink| {
                    let mut image = Image::new(cap_area.w, cap_area.h);
                    cap_layer.draw(&mut image, [cap_area.x, cap_area.y], ink);
                    image
                };
                let travel = [w * STICK_TRAVEL, h * STICK_TRAVEL];
                // 左右留一樣多，靜止時才會在正中央。
                let room = travel.map(|t| t.ceil() as usize);
                let reach = Rect {
                    x: cap_area.x.saturating_sub(room[0]),
                    y: cap_area.y.saturating_sub(room[1]),
                    w: cap_area.w + room[0] * 2,
                    h: cap_area.h + room[1] * 2,
                };
                let (idle, pressed) = (sprite(idle_paint), sprite(lit_paint));
                cell.caps.push(Cap { reach, code: *code, axis: axis(*first), travel, idle, pressed });
            }
            Role::Button(_) | Role::Wheel(_) | Role::Trigger(_) => {
                let mut mask = layer.draw(idle, [0, 0], idle_paint);
                mask.iter_mut().zip(layer.draw(pressed, [0, 0], lit_paint)).for_each(|(a, b)| *a |= b);
                let mut part = |rect: Rect, lit_by| {
                    let skip = (rect.y - area.y) * area.w;
                    let mask = Some(mask[skip..skip + rect.w * rect.h].to_vec());
                    cell.parts.push(Part { rect, mask, lit_by });
                };
                match &region.role {
                    Role::Button(code) => part(area, Lit::Code(*code)),
                    Role::Trigger(index) => part(area, Lit::Level(axis(*index))),
                    Role::Wheel([press, up, down]) => {
                        let half = area.h / 2;
                        part(area, Lit::Code(*press));
                        part(Rect { h: half, ..area }, Lit::Code(*up));
                        part(Rect { y: area.y + half, h: area.h - half, ..area }, Lit::Code(*down));
                    }
                    _ => unreachable!("外層已經篩過"),
                }
            }
        }
    }
    cell
}

fn line_width(unit: f32) -> f32 {
    (unit * 0.035).max(1.0)
}

/// 形狀加上描邊後會碰到的像素範圍。
fn pixel_bounds(path: &Path, unit: f32) -> Rect {
    let (b, line) = (path.bounds(), line_width(unit));
    let (x, y) = ((b.left() - line).floor().max(0.0) as usize, (b.top() - line).floor().max(0.0) as usize);
    Rect { x, y, w: (b.right() + line).ceil() as usize - x, h: (b.bottom() + line).ceil() as usize - y }
}

#[derive(Clone, Copy)]
struct Ink {
    fill: Color,
    ink: Color,
    pressed: bool,
}

/// 一個部位的外形與它在整張圖裡的範圍。
#[derive(Clone, Copy)]
struct Layer<'a> {
    path: &'a Path,
    area: Rect,
    glyph: &'a str,
    look: &'a Look,
    unit: f32,
    /// 文字要放大幾倍才和沒有縮放時一樣大。
    text: f32,
    /// 放得下文字的範圍與字級的基準；沒有指定時依外形決定。
    letters: Option<(tiny_skia::Rect, f32)>,
    /// 按下時頂面是否下沉。扳機依深度填色，下沉的話兩半會對不上。
    sinks: bool,
}

impl Layer<'_> {
    fn region(&self) -> Region<'_> {
        Region { path: self.path, area: self.area }
    }

    fn each_pixel(&self, image: &mut Image, [left, top]: [usize; 2], mut f: impl FnMut(usize, &mut u32)) {
        let Rect { x, y, w, h } = self.area;
        for i in 0..w * h {
            f(i, &mut image.pixels[(y - top + i / w) * image.width + x - left + i % w]);
        }
    }

    /// 沒有立體感的底座；線框樣式仍然描邊。
    fn draw_flat(&self, image: &mut Image, fill: Color, ink: Color) {
        let body = self.region().fill(0.0);
        let edge = (self.look.style == Style::Outline).then(|| self.region().stroke(line_width(self.unit), 0.0));
        self.each_pixel(image, [0, 0], |i, pixel| {
            blend(pixel, fill, body[i]);
            if let Some(edge) = &edge {
                blend(pixel, ink, edge[i]);
            }
        });
    }

    /// 畫到左上角對應整張圖 `origin` 的 `image`；回傳碰到的像素。
    fn draw(&self, image: &mut Image, origin: [usize; 2], Ink { fill, ink, pressed }: Ink) -> Vec<bool> {
        let shape = self.region();
        let bounds = self.path.bounds();
        // 小按鈕的側面與下沉幅度跟著縮小。
        let depth = self.unit.min(bounds.width().min(bounds.height()));
        let travel = if pressed && self.sinks { depth * 0.05 } else { 0.0 };
        // 與按鍵相同的比例：上緣與側邊窄、下緣寬，按下時頂面下沉。
        let (body, face) = match self.look.style {
            Style::Keycap => {
                let side = depth * 0.055;
                (
                    overlap(shape.fill(0.0), &shape.fill(travel)),
                    overlap(shape.inset(side, travel - depth * 0.025), &shape.inset(side, travel - depth * 0.07)),
                )
            }
            Style::Flat => (shape.fill(0.0), Vec::new()),
            Style::Outline => (shape.fill(0.0), shape.stroke(line_width(self.unit), 0.0)),
        };
        // 圓形按鈕的四角沒有空間。
        let (letters, size, spare) = match self.letters {
            Some((room, size)) => (room, size, 1.0),
            None => (bounds, bounds.height().min(bounds.width()), 0.85),
        };
        let middle = (letters.left() + letters.right()) / 2.0 - self.area.x as f32;
        let center = (letters.top() + letters.bottom()) / 2.0 - self.area.y as f32
            + if self.look.style == Style::Keycap { travel - depth * 0.0475 } else { 0.0 };
        // 字級隨部位的高度，不隨整支搖桿的大小。
        let letter = size * 1.5 * self.text;
        // 立體樣式的頂面比外形矮。
        let side = if self.look.style == Style::Keycap { depth * 0.095 } else { 0.0 };
        let room = [letters.width() * spare, letters.height() * spare - side];
        let text = text_mask(self.glyph, self.area.w, self.area.h, [middle, center], letter, room);
        let mut touched = vec![false; body.len()];
        let width = self.area.w;
        self.each_pixel(image, origin, |i, pixel| {
            match self.look.style {
                Style::Keycap => {
                    let y = (self.area.y + i / width) as f32;
                    let t = ((y - bounds.top()) / bounds.height().max(1.0)).clamp(0.0, 1.0);
                    let surface = shade(fill, 1.0, 0.16 * (1.0 - t));
                    blend(pixel, mix(shade(fill, 0.0, 0.38), surface, face[i]), body[i]);
                }
                Style::Flat => blend(pixel, fill, body[i]),
                Style::Outline => {
                    blend(pixel, fill, body[i]);
                    blend(pixel, if pressed { fill } else { ink }, face[i]);
                }
            }
            blend(pixel, ink, text[i]);
            // 文字可能稍微超出外形，也要一起換掉。
            touched[i] = body[i] + face.get(i).copied().unwrap_or_default() + text[i] > 0.0;
        });
        touched
    }
}

/// 在 `area` 的範圍裡計算一個形狀的覆蓋率；`down` 是往下移動的像素數。
struct Region<'a> {
    path: &'a Path,
    area: Rect,
}

impl Region<'_> {
    fn paint(&self, draw: impl FnOnce(&mut Pixmap, &Paint)) -> Vec<f32> {
        let mut layer = Pixmap::new(self.area.w.max(1) as u32, self.area.h.max(1) as u32).expect("範圍不是空的");
        draw(&mut layer, &Paint { anti_alias: true, ..Paint::default() });
        layer.pixels().iter().map(|p| p.alpha() as f32 / 255.0).collect()
    }

    fn shift(&self, down: f32) -> Transform {
        Transform::from_translate(-(self.area.x as f32), down - self.area.y as f32)
    }

    fn fill(&self, down: f32) -> Vec<f32> {
        let shift = self.shift(down);
        self.paint(|layer, paint| layer.fill_path(self.path, paint, FillRule::Winding, shift, None))
    }

    fn stroke(&self, width: f32, down: f32) -> Vec<f32> {
        let shift = self.shift(down);
        let stroke = Stroke { width, ..Stroke::default() };
        self.paint(|layer, paint| layer.stroke_path(self.path, paint, &stroke, shift, None))
    }

    /// 四周向內縮：挖掉沿著邊線、兩倍寬的筆畫。
    fn inset(&self, by: f32, down: f32) -> Vec<f32> {
        let edge = self.stroke(by * 2.0, down);
        self.fill(down).iter().zip(edge).map(|(fill, edge)| fill.min(1.0 - edge)).collect()
    }
}

/// 兩個形狀重疊的部分。
fn overlap(mut a: Vec<f32>, b: &[f32]) -> Vec<f32> {
    a.iter_mut().zip(b).for_each(|(a, b)| *a = a.min(*b));
    a
}

/// 單行文字的覆蓋率，以 `center` 為中心；放不進 `room`（寬、高）時才縮小字級。
fn text_mask(label: &str, w: usize, h: usize, center: [f32; 2], unit: f32, room: [f32; 2]) -> Vec<f32> {
    let text: Vec<u16> = label.encode_utf16().collect();
    if text.is_empty() || w == 0 || h == 0 {
        return vec![0.0; w * h];
    }
    let len = text.len() as i32;
    let scale = TEXT_SCALE as f32;
    let (bw, bh) = (w as i32 * TEXT_SCALE, h as i32 * TEXT_SCALE);
    // 大寫字母的高度相對於字級；貼著邊也沒關係，只留反鋸齒的空間。
    const CAP_HEIGHT: f32 = 0.72;
    let room = room.map(|r| ((r - 2.0) * scale).max(1.0));
    // 單一字元是主角，字級比 Shift 這類文字大。
    let size = unit * scale * if label.chars().count() == 1 { 0.40 } else { 0.25 };
    let size = size.min(room[1] / CAP_HEIGHT);

    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let (bitmap, bits) = dib(bw, bh);
        let old_bitmap = SelectObject(dc, bitmap);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, 0x00FF_FFFF);

        let measure = |font: HFONT| {
            let old = SelectObject(dc, font);
            let mut extent: SIZE = std::mem::zeroed();
            GetTextExtentPoint32W(dc, text.as_ptr(), len, &mut extent);
            (old, extent)
        };
        let mut font = make_font(size);
        let (old_font, mut extent) = measure(font);
        if extent.cx as f32 > room[0] {
            let smaller = make_font(size * room[0] / extent.cx as f32);
            extent = measure(smaller).1;
            DeleteObject(font);
            font = smaller;
        }
        let top = (center[1] * scale) as i32 - extent.cy / 2;
        TextOutW(dc, ((center[0] * scale * 2.0) as i32 - extent.cx) / 2, top, text.as_ptr(), len);
        GdiFlush();

        let source = std::slice::from_raw_parts(bits, (bw * bh) as usize);
        let scale = TEXT_SCALE as usize;
        let mask = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w * scale, i / w * scale);
                let sum: u32 = (0..scale)
                    .flat_map(|sy| &source[(y + sy) * bw as usize + x..][..scale])
                    .map(|p| p >> 8 & 0xFF)
                    .sum();
                sum as f32 / (255 * scale * scale) as f32
            })
            .collect();

        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        DeleteObject(font);
        DeleteObject(bitmap);
        DeleteDC(dc);
        mask
    }
}

fn make_font(size: f32) -> HFONT {
    unsafe {
        CreateFontW(
            -(size.round().max(1.0) as i32), 0, 0, 0,
            FW_SEMIBOLD as _, 0, 0, 0,
            DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, 0,
            w!("Segoe UI"),
        )
    }
}

/// 由上往下的 32 位元 DIB；像素記憶體隨 HBITMAP 釋放。
pub fn dib(width: i32, height: i32) -> (HBITMAP, *mut u32) {
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        assert!(!bitmap.is_null(), "無法配置 {width}x{height} 的點陣圖");
        (bitmap, bits.cast())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::Config,
        keys::{self, pad},
        layout,
    };

    const SIZE: [u32; 2] = [64; 2];

    fn look(style: Style) -> Look {
        Look { style, ..Config::default().look }
    }

    /// 在這些輸入下與靜止時不同的像素數。
    fn lit(sheet: &Sheet, codes: &[u16], axes: &[(usize, f32)]) -> usize {
        let paint = |state: &State| {
            let mut target = sheet.idle.pixels.clone();
            sheet.paint(&mut target, &sheet.cells[0], sheet.cells[0].whole(), state);
            target
        };
        let still = paint(&State { is_down: &|_| false, axis: &|_| 0.0 });
        let value = |a: usize| axes.iter().find(|(i, _)| *i == a).map_or(0.0, |(_, v)| *v);
        let active = paint(&State { is_down: &|c| codes.contains(&c), axis: &value });
        still.iter().zip(&active).filter(|(a, b)| a != b).count()
    }

    #[test]
    fn draws_transparent_gaps_and_premultiplied_keys() {
        for (style, ..) in Style::ALL {
            let mut look = look(style);
            look.colors.key = Rgba(0x18181B80);
            let sheet = draw(&layout::parse("W _ Space:2\nMouse:2x2"), &look, SIZE, 64);
            assert_eq!((sheet.idle.width, sheet.idle.height), (256, 192));
            assert_eq!(sheet.idle.pixels[32 * 256 + 96], 0, "空位要完全透明");
            assert_eq!(sheet.idle.pixels[0], 0, "圓角外要完全透明");
            assert_eq!(sheet.idle.pixels[14 * 256 + 32] >> 24, 0x80);
            for &p in sheet.idle.pixels.iter().chain(&sheet.pressed.pixels) {
                let [a, r, g, b] = p.to_be_bytes();
                assert!(r <= a && g <= a && b <= a);
            }
        }
    }

    #[test]
    fn paint_changes_only_the_idle_look_of_that_part() {
        for (style, ..) in Style::ALL {
            let look = look(style);
            let [plain, painted] = ["W S:1\nMouse:4x5", "W#1 S:1\nMouse#2Left:4x5"].map(|t| draw(&layout::parse(t), &look, SIZE, 64));
            assert!(plain.pressed.pixels == painted.pressed.pixels, "按下的顏色共用");
            let changed = |cell: usize| {
                let r = painted.cells[cell].rect;
                (r.y..r.bottom()).flat_map(|y| (r.x..r.right()).map(move |x| (x, y)))
                    .filter(|(x, y)| plain.idle.pixels[y * plain.idle.width + x] != painted.idle.pixels[y * plain.idle.width + x])
                    .count()
            };
            assert!(changed(0) > 2000 && changed(1) == 0);
            assert!((5000..9300).contains(&changed(2)), "只有左鍵：{}", changed(2));
        }
    }

    #[test]
    fn mouse_parts_light_up_separately_in_every_style() {
        let mut idles = Vec::new();
        for (style, ..) in Style::ALL {
            let sheet = draw(&layout::parse("Mouse:4x5"), &look(style), SIZE, 64);
            let lit = |codes: &[u16]| lit(&sheet, codes, &[]);
            assert_eq!(lit(&[]), 0);
            let (up, down, middle) = (lit(&[keys::WHEEL_UP]), lit(&[keys::WHEEL_DOWN]), lit(&[keys::MOUSE_MIDDLE]));
            assert!(up > 0 && down > 0);
            assert_eq!(up + down, middle);
            assert_eq!(lit(&[keys::MOUSE_LEFT]) + lit(&[keys::MOUSE_RIGHT]), lit(&[keys::MOUSE_LEFT, keys::MOUSE_RIGHT]));
            assert!(lit(&[keys::MOUSE_4]) > 0 && lit(&[keys::MOUSE_5]) > 0);
            idles.push(sheet.idle.pixels);
        }
        assert!(idles[0] != idles[1] && idles[1] != idles[2], "三種樣式看起來不同");
    }

    #[test]
    fn every_pad_control_is_visible() {
        for (style, ..) in Style::ALL {
            for (index, (name, keys)) in layout::devices().skip(1).enumerate() {
                let sheet = draw(&keys, &look(style), SIZE, 64);
                for code in pad::SOUTH..=pad::GUIDE {
                    assert!(lit(&sheet, &[PAD_CODES[index] + code], &[]) > 20, "{name} {code}");
                }
                let axis = |a| axis(index, a);
                for a in 0..4 {
                    assert!(lit(&sheet, &[], &[(axis(a), 1.0)]) > 20 && lit(&sheet, &[], &[(axis(a), -1.0)]) > 20);
                }
                for a in 4..6 {
                    let (half, full) = (lit(&sheet, &[], &[(axis(a), 0.5)]), lit(&sheet, &[], &[(axis(a), 1.0)]));
                    assert!(half > 20 && half < full, "{name} 扳機依力道亮起");
                }
                // 別種搖桿的輸入不影響這一支。
                let other = (index + 1) % 3;
                assert_eq!(lit(&sheet, &[PAD_CODES[other] + pad::SOUTH], &[(super::axis(other, 0), 1.0)]), 0);
            }
        }
    }

    /// 設定環境變數 `OVERKEY_SHOTS` 時存下三種搖桿的樣子，供人檢視。
    #[test]
    fn pad_shots() {
        let Some(folder) = std::env::var_os("OVERKEY_SHOTS") else { return };
        for (style, id, _) in Style::ALL {
            let mut keys = Vec::new();
            for (_, device) in layout::devices().skip(1) {
                layout::add_group(&mut keys, device);
            }
            let sheet = draw(&keys, &look(style), SIZE, 64);
            let mut pixels = sheet.idle.pixels.clone();
            for (pad, cell) in sheet.cells.iter().enumerate() {
                let down = [pad::SOUTH, pad::LB, pad::UP, pad::RS].map(|c| PAD_CODES[pad] + c);
                let value = |a: usize| [0.8, -0.5, 0.0, 0.0, 0.6, 0.0][a % AXES];
                sheet.paint(&mut pixels, cell, cell.whole(), &State { is_down: &|c| down.contains(&c), axis: &value });
            }
            let mut image = Pixmap::new(sheet.idle.width as u32, sheet.idle.height as u32).unwrap();
            for (to, from) in image.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(&pixels) {
                let [b, g, r, a] = from.to_le_bytes();
                // 墊上灰底才看得清楚。
                let on_gray = |v: u8| v.saturating_add((120 * (255 - a as u32) / 255) as u8);
                to.copy_from_slice(&[on_gray(r), on_gray(g), on_gray(b), 255]);
            }
            image.save_png(std::path::Path::new(&folder).join(format!("pads_{id}.png"))).unwrap();
        }
    }

    /// 設定環境變數 `OVERKEY_SHOTS` 時存下縮小、拉寬、拉高的樣子，供人檢視。
    #[test]
    fn scaling_shots() {
        let Some(folder) = std::env::var_os("OVERKEY_SHOTS") else { return };
        for (name, layout, size, corner) in [
            ("left_half", 0, [32, 32], 10),
            ("left_wide", 0, [96, 48], 10),
            ("left_tall", 0, [40, 80], 20),
            ("left_square", 0, [64, 64], 0),
            ("pad_half", 2, [32, 32], 10),
            ("pad_wide", 2, [96, 48], 10),
        ] {
            let look = Look { corner, ..look(Style::Outline) };
            let sheet = draw(&layout::parse(layout::BUILT_IN[layout].2), &look, size, 64);
            let mut image = Pixmap::new(sheet.idle.width as u32, sheet.idle.height as u32).unwrap();
            for (to, from) in image.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(&sheet.idle.pixels) {
                let [b, g, r, a] = from.to_le_bytes();
                to.copy_from_slice(&[r, g, b, a]);
            }
            image.save_png(std::path::Path::new(&folder).join(format!("scale_{name}.png"))).unwrap();
        }
    }

    #[test]
    fn repainting_only_the_changed_area_matches_a_full_repaint() {
        for (index, (_, keys)) in layout::devices().skip(1).enumerate() {
            let sheet = draw(&keys, &look(Style::Keycap), SIZE, 64);
            let cell = &sheet.cells[0];
            let mut target = sheet.idle.pixels.clone();
            sheet.paint(&mut target, cell, cell.whole(), &State { is_down: &|_| false, axis: &|_| 0.0 });
            let (mut down, mut axes) = (Vec::new(), [0.0; AXIS_COUNT]);
            for step in 0..60 {
                let area = if step % 2 == 0 {
                    let code = PAD_CODES[index] + 1 + (step * 7 % 17) as u16;
                    if down.contains(&code) { down.retain(|c| *c != code) } else { down.push(code) }
                    cell.changed_by_code(code)
                } else {
                    let axis = axis(index, step % AXES);
                    axes[axis] = ((step * 37 % 200) as f32 - 100.0) / 100.0;
                    cell.changed_by_axis(axis)
                };
                let state = State { is_down: &|c| down.contains(&c), axis: &|a| axes[a] };
                if let Some(area) = area {
                    sheet.paint(&mut target, cell, area, &state);
                }
                let mut full = sheet.idle.pixels.clone();
                sheet.paint(&mut full, cell, cell.whole(), &state);
                assert!(target == full, "第 {step} 步");
            }
        }
    }

    #[test]
    fn stretching_does_not_change_the_letters() {
        let ink = |size: [u32; 2]| {
            let text = Look { colors: crate::config::Colors { key: Rgba(0), ..Config::default().look.colors }, style: Style::Flat, ..Config::default().look };
            let sheet = draw(&layout::parse("W"), &text, size, 64);
            sheet.idle.pixels.iter().map(|p| (p >> 24) as usize).sum::<usize>()
        };
        let normal = ink([64, 64]);
        for stretched in [[128, 64], [64, 128]] {
            assert!(ink(stretched).abs_diff(normal) * 50 < normal, "{stretched:?}");
        }
        for shrunk in [[40, 40], [40, 64], [64, 32]] {
            assert!(ink(shrunk).abs_diff(normal) * 50 < normal, "縮小時文字一樣大：{shrunk:?}");
        }
        assert!((normal / 20..normal).contains(&ink([24, 12])), "放不下時才縮小");
        assert!(ink([128, 128]) > normal * 3, "等比放大時文字跟著變大");
    }

    #[test]
    fn corners_stay_the_same_when_scaling() {
        let corner = |size: [u32; 2], corner: u32| {
            let look = Look { corner, ..look(Style::Flat) };
            let sheet = draw(&layout::parse("W"), &look, size, 64);
            (0..16).flat_map(|y| (0..16).map(move |x| (x, y))).map(|(x, y)| sheet.idle.pixels[y * sheet.idle.width + x] >> 24).collect::<Vec<_>>()
        };
        // 間隙隨縮放改變，所以用間隙相同的大小比較。
        let normal = corner([64, 64], 10);
        assert_eq!(corner([128, 64], 10), normal);
        assert_eq!(corner([64, 128], 10), normal);
        let filled = |radius| corner([64, 64], radius).iter().sum::<u32>();
        assert!(filled(0) > filled(10) && filled(10) > filled(32));
    }

    #[test]
    fn hidden_mouse_parts_are_not_drawn() {
        let sheet = draw(&layout::parse("Mouse!Forward!Back!Wheel:3x5"), &look(Style::Keycap), SIZE, 64);
        let cell = &sheet.cells[0];
        assert!(cell.changed_by_code(keys::MOUSE_LEFT).is_some());
        for code in [keys::MOUSE_4, keys::MOUSE_5, keys::WHEEL_UP, keys::MOUSE_MIDDLE] {
            assert!(cell.changed_by_code(code).is_none());
        }
        // 滾輪原本的位置要透明。
        assert_eq!(sheet.idle.pixels[sheet.idle.width * 60 + sheet.idle.width / 2], 0);
    }

    #[test]
    fn huge_layouts_are_scaled_down() {
        let sheet = draw(&layout::parse("W:1x1@0,0\nS:1x1@900,0"), &look(Style::Keycap), SIZE, 64);
        assert!(sheet.idle.width as f32 <= MAX_SIDE + 1.0);
    }
}

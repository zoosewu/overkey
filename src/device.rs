//! 滑鼠與搖桿的外形：由數個可以個別隱藏、個別亮起的部位組成。
//!
//! 滑鼠的路徑取自 Kenney「Input Prompts」的 `mouse_side.svg`（CC0，www.kenney.nl）；
//! 搖桿是自行繪製的示意外形。

use crate::keys::{self, PAD_CODES, pad};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, Rect, Transform};

pub struct Device {
    /// 寫在版面檔裡的名稱與代碼，也列在 `keys` 的對照表。
    pub name: &'static str,
    pub code: u16,
    pub label: &'static str,
    /// 外形座標的一單位等於幾顆標準鍵，分別是橫向與縱向。
    pub unit: [f32; 2],
    /// 後面的蓋在前面上。
    pub regions: &'static [Region],
}

pub struct Region {
    /// 寫在版面檔裡的名稱。
    pub name: &'static str,
    /// 設定視窗裡的名稱。
    pub label: &'static str,
    /// 畫在部位上的文字。
    pub glyph: &'static str,
    pub shape: Shape,
    pub role: Role,
    /// 設定視窗裡對應按鈕的範圍（左、上、寬、高）；沒有指定時依外形決定。
    button: Option<[f32; 4]>,
    /// 放得下文字的範圍與字級的基準；沒有指定時依外形決定。
    text: Option<([f32; 4], f32)>,
}

pub enum Shape {
    Path(&'static str),
    /// 長寬比例改變時只拉長直線的部分。
    Mouse(&'static str),
    /// 圓心與半徑。
    Circle(f32, f32, f32),
    /// 十字鍵的一邊：十字中心與方向。
    Arm([f32; 2], [f32; 2]),
    /// 左、上、寬、高、圓角半徑。
    Round(f32, f32, f32, f32, f32),
}

pub enum Role {
    /// 不會亮，其他部位疊在它上面。
    Base,
    /// 不會亮，與其他部位並排。
    Plain,
    Button(u16),
    /// 中鍵、往上滾、往下滾；後兩者各亮一半。
    Wheel([u16; 3]),
    /// 依力道由下往上亮；內容是 `Pad::axes` 的編號。
    Trigger(usize),
    /// 蘑菇頭跟著移動，按下時亮起；水平軸的編號，垂直軸是下一個。
    Stick(u16, usize),
}

/// 把外形裡 `extent` 的範圍放進 `target`。
pub struct Place {
    target: Rect,
    extent: [f32; 4],
    /// 外形座標的一單位圓角畫成幾個像素。
    corner: f32,
    is_mouse: bool,
}

impl Place {
    fn scale(&self) -> [f32; 2] {
        [self.target.width() / self.extent[2], self.target.height() / self.extent[3]]
    }

    fn even(&self) -> f32 {
        let [x, y] = self.scale();
        x.min(y)
    }

    fn stretch(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [sx, sy] = self.scale();
        [self.target.x() + (x - self.extent[0]) * sx, self.target.y() + (y - self.extent[1]) * sy]
    }

    /// 等比例放大，多出來的長度加在滑鼠的直線上，曲線只移動位置。
    fn extend(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        /// 滾輪和它周圍的弧線維持在中間。
        const NOTCH_BOTTOM: f32 = 33.0;
        const MIDDLE: f32 = 37.0;
        let across = match x {
            _ if y > NOTCH_BOTTOM => f32::from(x > MIDDLE),
            ..=25.0 => 0.0,
            ..45.0 => 0.5,
            _ => 1.0,
        };
        let down = match y {
            ..=19.0 => 0.0,
            ..=NOTCH_BOTTOM => 0.5,
            _ => 1.0,
        };
        let even = self.even();
        let [left, top, w, h] = self.extent;
        [
            self.target.x() + (x - left) * even + (self.target.width() - w * even) * across,
            self.target.y() + (y - top) * even + (self.target.height() - h * even) * down,
        ]
    }
}

/// 一支搖桿有幾個類比軸：左右搖桿的 x、y，再來是左右扳機。
pub const AXES: usize = 6;
const LEFT_TRIGGER: usize = 4;

const fn region(name: &'static str, label: &'static str, glyph: &'static str, shape: Shape, role: Role) -> Region {
    Region { name, label, glyph, shape, role, button: None, text: None }
}

impl Region {
    const fn at(mut self, button: [f32; 4]) -> Self {
        self.button = Some(button);
        self
    }

    const fn text(mut self, room: [f32; 4], size: f32) -> Self {
        self.text = Some((room, size));
        self
    }

    /// 放進 `place` 後文字的範圍與字級的基準；沒有指定時是 `None`。
    pub fn placed_text(&self, place: &Place) -> Option<(Rect, f32)> {
        let ([x, y, w, h], size) = self.text?;
        let ([left, top], [right, bottom]) = (place.stretch([x, y]), place.stretch([x + w, y + h]));
        Some((Rect::from_ltrb(left, top, right, bottom)?, size * place.even()))
    }

    fn path(&self) -> Path {
        match self.shape {
            Shape::Path(data) | Shape::Mouse(data) => parse(data, |p| p),
            Shape::Circle(x, y, r) => PathBuilder::from_circle(x, y, r).expect("內建路徑"),
            Shape::Arm(center, toward) => arm(center, toward, 1.0, ARM_CORNER),
            Shape::Round(x, y, w, h, r) => rounded(x, y, w, h, r),
        }
    }

    /// 放進 `place` 後的外形。長寬比例改變時，圓形仍是圓形，圓角不會歪。
    pub fn placed(&self, place: &Place) -> Path {
        match self.shape {
            Shape::Path(data) => parse(data, |p| place.stretch(p)),
            Shape::Mouse(data) => parse(data, |p| place.extend(p)),
            Shape::Circle(x, y, r) => {
                let [x, y] = place.stretch([x, y]);
                PathBuilder::from_circle(x, y, r * place.even()).expect("內建路徑")
            }
            Shape::Arm(center, toward) => {
                let corner = (ARM_CORNER * place.corner).min(ARM_WIDTH / 2.0 * place.even());
                arm(place.stretch(center), toward, place.even(), corner)
            }
            Shape::Round(x, y, w, h, r) => {
                let map = |p| if place.is_mouse { place.extend(p) } else { place.stretch(p) };
                let ([x, y], [right, bottom]) = (map([x, y]), map([x + w, y + h]));
                let (w, h) = (right - x, bottom - y);
                rounded(x, y, w, h, (r * place.corner).min(w / 2.0).min(h / 2.0))
            }
        }
    }

    /// 太小的部位放大到點得到。
    pub fn button(&self) -> [f32; 4] {
        const MIN: f32 = 9.0;
        self.button.unwrap_or_else(|| {
            let b = self.path().bounds();
            let (w, h) = (b.width().max(MIN), b.height().max(MIN));
            [b.x() + (b.width() - w) / 2.0, b.y() + (b.height() - h) / 2.0, w, h]
        })
    }
}

impl Device {
    pub fn find(code: u16) -> Option<&'static Self> {
        DEVICES.iter().find(|d| d.code == code)
    }

    /// 沒有隱藏的部位所佔的範圍：左、上、寬、高。`hidden` 的每個位元對應 `regions` 的一項。
    pub fn extent(&self, hidden: u32) -> Option<[f32; 4]> {
        let shown = self.regions.iter().enumerate().filter(|(i, _)| hidden & 1 << i == 0);
        let all = shown.map(|(_, r)| r.path().bounds()).reduce(|a, b| {
            Rect::from_ltrb(a.left().min(b.left()), a.top().min(b.top()), a.right().max(b.right()), a.bottom().max(b.bottom()))
                .expect("聯集不是空的")
        })?;
        Some([all.x(), all.y(), all.width(), all.height()])
    }

    /// `corner` 是圓角相對於原本大小的倍率，`key` 是沒有縮放時一顆標準鍵的像素。
    pub fn place(&self, hidden: u32, target: Rect, corner: f32, key: f32) -> Option<Place> {
        let corner = self.unit[0].min(self.unit[1]) * key * corner;
        Some(Place { target, extent: self.extent(hidden)?, corner, is_mouse: self.code == keys::MOUSE })
    }

    /// 外形畫成 `size` 這麼大時，這個位置上看得到的是哪個部位。
    pub fn region_at(&self, hidden: u32, [x, y]: [f32; 2], [w, h]: [f32; 2]) -> Option<usize> {
        let place = self.place(hidden, Rect::from_xywh(0.0, 0.0, w, h)?, 1.0, h / self.extent(hidden)?[3] / self.unit[1])?;
        // 只畫那一點，看有沒有塗到。
        let shift = Transform::from_translate(0.5 - x, 0.5 - y);
        let covers = |region: &Region| {
            let mut dot = Pixmap::new(1, 1).expect("大小不是 0");
            let paint = Paint { anti_alias: false, ..Paint::default() };
            dot.fill_path(&region.placed(&place), &paint, FillRule::Winding, shift, None);
            dot.pixels()[0].alpha() != 0
        };
        (0..self.regions.len()).rev().find(|&i| hidden & 1 << i == 0 && covers(&self.regions[i]))
    }

    /// 完整外形的寬高，以標準鍵為單位。
    pub fn size(&self) -> [f32; 2] {
        let [_, _, w, h] = self.extent(0).expect("至少有一個部位");
        [w * self.unit[0], h * self.unit[1]]
    }
}

const ARM_WIDTH: f32 = 8.0;
const ARM_CORNER: f32 = 1.5;

/// 外側兩角是圓角，內側收成直角的尖端，四邊剛好拼成十字。
fn arm([x, y]: [f32; 2], [dx, dy]: [f32; 2], scale: f32, corner: f32) -> Path {
    const LENGTH: f32 = 12.0;
    /// 尖端離十字中心的距離，決定四邊之間的縫。
    const TIP: f32 = 0.9;
    let half = ARM_WIDTH / 2.0 * scale;
    let (far, tip) = (LENGTH * scale, TIP * scale);
    // `along` 沿著方向、`side` 垂直於方向。
    let at = |along: f32, side: f32| (x + dx * along - dy * side, y + dy * along + dx * side);
    let mut b = PathBuilder::new();
    let (px, py) = at(tip, 0.0);
    b.move_to(px, py);
    for side in [-half, half] {
        let (shoulder, before, edge, after) =
            (at(tip + half, side), at(far - corner, side), at(far, side), at(far, side - corner.copysign(side)));
        let curve = |b: &mut PathBuilder, to: (f32, f32)| b.quad_to(edge.0, edge.1, to.0, to.1);
        if side < 0.0 {
            b.line_to(shoulder.0, shoulder.1);
            b.line_to(before.0, before.1);
            curve(&mut b, after);
        } else {
            b.line_to(after.0, after.1);
            curve(&mut b, before);
            b.line_to(shoulder.0, shoulder.1);
        }
    }
    b.close();
    b.finish().expect("內建路徑")
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    // 以四段三次曲線近似圓角。
    let k = r * 0.5523;
    let (right, bottom) = (x + w, y + h);
    let mut b = PathBuilder::new();
    b.move_to(x + r, y);
    b.line_to(right - r, y);
    b.cubic_to(right - r + k, y, right, y + r - k, right, y + r);
    b.line_to(right, bottom - r);
    b.cubic_to(right, bottom - r + k, right - r + k, bottom, right - r, bottom);
    b.line_to(x + r, bottom);
    b.cubic_to(x + r - k, bottom, x, bottom - r + k, x, bottom - r);
    b.line_to(x, y + r);
    b.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    b.close();
    b.finish().expect("內建路徑")
}

/// 只處理用到的絕對座標指令 M、L、Q、C；每個外形都是封閉的。
fn parse(data: &str, map: impl Fn([f32; 2]) -> [f32; 2]) -> Path {
    let mut builder = PathBuilder::new();
    let mut command = 'M';
    let mut numbers = Vec::new();
    for token in data.split_whitespace() {
        let number = match token.chars().next() {
            Some(c @ ('M' | 'L' | 'Q' | 'C')) => {
                command = c;
                &token[1..]
            }
            _ => token,
        };
        numbers.push(number.parse::<f32>().expect("內建路徑的數字"));
        let points: Vec<[f32; 2]> = numbers.as_chunks().0.iter().map(|&p| map(p)).collect();
        match (command, &points[..]) {
            _ if numbers.len() % 2 != 0 => continue,
            ('M', &[[x, y]]) => builder.move_to(x, y),
            ('L', &[[x, y]]) => builder.line_to(x, y),
            ('Q', &[[x1, y1], [x, y]]) => builder.quad_to(x1, y1, x, y),
            ('C', &[[x1, y1], [x2, y2], [x, y]]) => builder.cubic_to(x1, y1, x2, y2, x, y),
            _ => continue,
        }
        numbers.clear();
    }
    builder.close();
    builder.finish().expect("內建路徑")
}

use Role::{Base, Button, Plain, Stick, Trigger, Wheel};
use Shape::{Arm, Circle, Mouse, Path as Outline, Round};

pub static DEVICES: [Device; 4] = [
    Device { name: "Mouse", code: keys::MOUSE, label: "滑鼠", unit: [4.0 / 45.0, 5.0 / 44.0], regions: &MOUSE },
    Device { name: "Xbox", code: PAD_CODES[0], label: "Xbox", unit: [0.05; 2], regions: &XBOX },
    Device { name: "PS5", code: PAD_CODES[1], label: "PS5", unit: [0.05; 2], regions: &PS5 },
    Device { name: "SwitchPro", code: PAD_CODES[2], label: "Switch Pro", unit: [0.05; 2], regions: &SWITCH_PRO },
];

#[rustfmt::skip]
static MOUSE: [Region; 6] = [
    region("Left", "左鍵", "", Mouse("M25 10 L35 10 35 13.35 Q33.75 13.75 32.75 14.75 31 16.5 31 19 L31 25 20 25 20 15 Q20 11.75 22.15 10.6 23.25 10 25 10"), Button(keys::MOUSE_LEFT)).at([20.0, 10.0, 12.0, 16.0]),
    region("Right", "右鍵", "", Mouse("M39 10 L49 10 Q50.75 10 51.9 10.6 54 11.75 54 15 L54 25 43 25 43 19 Q43 16.5 41.25 14.75 40.25 13.75 39 13.35 L39 10"), Button(keys::MOUSE_RIGHT)).at([42.0, 10.0, 12.0, 16.0]),
    region("Wheel", "滾輪", "", Mouse("M34.9 16.9 Q35.75 16 37 16 38.25 16 39.15 16.9 40 17.75 40 19 L40 27 39.85 28 39.15 29.15 Q38.25 30 37 30 35.75 30 34.9 29.15 34.4 28.65 34.2 28 L34 27 34 19 Q34 17.75 34.9 16.9"), Wheel([keys::MOUSE_MIDDLE, keys::WHEEL_UP, keys::WHEEL_DOWN])).at([32.5, 10.0, 9.0, 16.0]),
    region("Palm", "外殼", "", Mouse("M20 28 L31.1 28 Q31.35 29.85 32.75 31.25 34.5 33 37 33 39.5 33 41.25 31.25 42.65 29.85 42.95 28 L54 28 54 37.5 Q53.8 44.25 49 49 44.25 53.8 37.5 54 L36.5 54 Q29.75 53.8 24.95 49 20.2 44.25 20 37.5 L20 28"), Plain).at([20.0, 27.0, 34.0, 27.0]),
    region("Forward", "前側鍵", "", Round(9.0, 10.0, 8.0, 15.0, 2.0), Button(keys::MOUSE_5)).at([9.0, 10.0, 10.0, 16.0]),
    region("Back", "後側鍵", "", Round(9.0, 28.0, 8.0, 15.0, 2.0), Button(keys::MOUSE_4)).at([9.0, 27.0, 10.0, 16.0]),
];

/// 外殼佔滿整支搖桿，設定視窗裡改用下緣中間的空位。
const BODY_BUTTON: [f32; 4] = [50.0, 81.0, 50.0, 15.0];

/// 十字鍵的一個方向；`x`、`y` 是十字中心。
const fn dpad(pad: u16, direction: u16, x: f32, y: f32) -> Region {
    let (name, label, glyph, [dx, dy]) = match direction {
        pad::UP => ("Up", "十字鍵上", "↑", [0.0, -1.0]),
        pad::DOWN => ("Down", "十字鍵下", "↓", [0.0, 1.0]),
        pad::LEFT => ("Left", "十字鍵左", "←", [-1.0, 0.0]),
        _ => ("Right", "十字鍵右", "→", [1.0, 0.0]),
    };
    region(name, label, glyph, Arm([x, y], [dx, dy]), Button(pad + direction))
        .at([x + dx * 8.1 - 4.5, y + dy * 8.1 - 4.5, 9.0, 9.0])
}

#[rustfmt::skip]
static XBOX: [Region; 18] = {
    const P: u16 = PAD_CODES[0];
    [
        region("LT", "LT", "LT", Outline("M47.51 13.3 Q38.09 9.3 27.77 7.76 Q24.2 7.3 23.84 10.88 L23.69 12.35 Q23.53 13.94 25.13 13.94 L47.38 13.94 Q48.98 13.94 47.51 13.3"), Trigger(LEFT_TRIGGER)).at([21.5, 7.7, 17.0, 12.0]).text([24.40, 8.44, 14.00, 5.50], 14.0),
        region("RT", "RT", "RT", Outline("M102.49 13.3 Q111.91 9.3 122.23 7.76 Q125.8 7.3 126.16 10.88 L126.31 12.35 Q126.47 13.94 124.87 13.94 L102.62 13.94 Q101.02 13.94 102.49 13.3"), Trigger(LEFT_TRIGGER + 1)).at([111.5, 7.7, 17.0, 12.0]).text([111.60, 8.44, 14.00, 5.50], 14.0),
        region("LB", "LB", "LB", Outline("M42 20.6 L59.8 20.6 Q61 20.6 60 19.94 Q56.83 17.9 53.56 16.17 Q52.13 15.44 50.53 15.44 L24.98 15.44 Q23.38 15.44 23.22 17.03 L22.28 26.51 Q22.1 28.3 23.26 26.93 C27.44 22.45 33.22 20.6 42 20.6"), Button(P + pad::LB)).at([38.5, 7.7, 17.0, 12.0]).text([28.26, 15.42, 20.00, 5.20], 14.0),
        region("RB", "RB", "RB", Outline("M108 20.6 L90.2 20.6 Q89 20.6 90 19.94 Q93.17 17.9 96.44 16.17 Q97.87 15.44 99.47 15.44 L125.02 15.44 Q126.62 15.44 126.78 17.03 L127.72 26.51 Q127.9 28.3 126.74 26.93 C122.56 22.45 116.78 20.6 108 20.6"), Button(P + pad::RB)).at([94.5, 7.7, 17.0, 12.0]).text([101.74, 15.42, 20.00, 5.20], 14.0),
        region("Body", "外殼", "", Outline("M42 22.5 L108 22.5 C120 22.5 126 26 130 36 C138 56 146 78 146 89 C146 99 137 102 129 96 C119 88 114 77 102 77 L48 77 C36 77 31 88 21 96 C13 102 4 99 4 89 C4 78 12 56 20 36 C24 26 30 22.5 42 22.5"), Base).at(BODY_BUTTON),
        region("LS", "左搖桿", "LS", Circle(41.0, 42.0, 12.0), Stick(P + pad::LS, 0)),
        region("RS", "右搖桿", "RS", Circle(92.0, 62.0, 12.0), Stick(P + pad::RS, 2)),
        dpad(P, pad::UP, 58.0, 62.0), dpad(P, pad::DOWN, 58.0, 62.0), dpad(P, pad::LEFT, 58.0, 62.0), dpad(P, pad::RIGHT, 58.0, 62.0),
        region("View", "檢視", "", Circle(65.5, 44.0, 3.6), Button(P + pad::BACK)),
        region("Menu", "選單", "", Circle(84.5, 44.0, 3.6), Button(P + pad::START)),
        region("Guide", "Xbox", "", Circle(75.0, 33.0, 6.0), Button(P + pad::GUIDE)),
        region("A", "A", "A", Circle(110.0, 51.5, 5.6), Button(P + pad::SOUTH)),
        region("B", "B", "B", Circle(119.5, 42.0, 5.6), Button(P + pad::EAST)),
        region("X", "X", "X", Circle(100.5, 42.0, 5.6), Button(P + pad::WEST)),
        region("Y", "Y", "Y", Circle(110.0, 32.5, 5.6), Button(P + pad::NORTH)),
    ]
};

#[rustfmt::skip]
static PS5: [Region; 20] = {
    const P: u16 = PAD_CODES[1];
    [
        region("L2", "L2", "L2", Outline("M42.51 12.3 Q33.09 8.3 22.77 6.76 Q19.2 6.3 18.87 9.88 L18.73 11.35 Q18.58 12.94 20.18 12.94 L42.38 12.94 Q43.98 12.94 42.51 12.3"), Trigger(LEFT_TRIGGER)).at([16.6, 6.7, 17.0, 12.0]).text([19.41, 7.44, 14.00, 5.50], 14.0),
        region("R2", "R2", "R2", Outline("M107.49 12.3 Q116.91 8.3 127.23 6.76 Q130.8 6.3 131.13 9.88 L131.27 11.35 Q131.42 12.94 129.82 12.94 L107.62 12.94 Q106.02 12.94 107.49 12.3"), Trigger(LEFT_TRIGGER + 1)).at([116.4, 6.7, 17.0, 12.0]).text([116.59, 7.44, 14.00, 5.50], 14.0),
        region("L1", "L1", "L1", Outline("M38 19.6 L54.8 19.6 Q56 19.6 55 18.94 Q51.83 16.9 48.56 15.17 Q47.13 14.44 45.53 14.44 L20.05 14.44 Q18.45 14.44 18.3 16.04 L17.51 24.58 Q17.34 26.37 18.6 25.09 C23.07 20.96 29.29 19.6 38 19.6"), Button(P + pad::LB)).at([33.6, 6.7, 17.0, 12.0]).text([23.29, 14.42, 20.00, 5.20], 14.0),
        region("R1", "R1", "R1", Outline("M112 19.6 L95.2 19.6 Q94 19.6 95 18.94 Q98.17 16.9 101.44 15.17 Q102.87 14.44 104.47 14.44 L129.95 14.44 Q131.55 14.44 131.7 16.04 L132.49 24.58 Q132.66 26.37 131.4 25.09 C126.93 20.96 120.71 19.6 112 19.6"), Button(P + pad::RB)).at([99.4, 6.7, 17.0, 12.0]).text([106.71, 14.42, 20.00, 5.20], 14.0),
        region("Body", "外殼", "", Outline("M38 21.5 L112 21.5 C124 21.5 131 24 135 34 C143 56 148 78 147 89 C146 99 136 102 129 94 C121 85 117 79 108 79 L42 79 C33 79 29 85 21 94 C14 102 4 99 3 89 C2 78 7 56 15 34 C19 24 26 21.5 38 21.5"), Base).at(BODY_BUTTON),
        region("Touchpad", "觸控板", "", Outline("M51.5 23.5 L98.5 23.5 Q101 23.5 100.6 26 L97.9 43.5 Q97.3 47 94 47 L56 47 Q52.7 47 52.1 43.5 L49.4 26 Q49 23.5 51.5 23.5"), Button(P + pad::TOUCHPAD)),
        region("Create", "Create", "", Round(43.5, 25.5, 4.5, 9.0, 2.2), Button(P + pad::BACK)).at([41.0, 24.5, 9.0, 11.0]),
        region("Options", "Options", "", Round(102.0, 25.5, 4.5, 9.0, 2.2), Button(P + pad::START)).at([100.0, 24.5, 9.0, 11.0]),
        region("L3", "左搖桿", "L3", Circle(53.0, 63.0, 12.0), Stick(P + pad::LS, 0)),
        region("R3", "右搖桿", "R3", Circle(97.0, 63.0, 12.0), Stick(P + pad::RS, 2)),
        dpad(P, pad::UP, 30.0, 43.0), dpad(P, pad::DOWN, 30.0, 43.0), dpad(P, pad::LEFT, 30.0, 43.0), dpad(P, pad::RIGHT, 30.0, 43.0),
        region("PS", "PS", "", Circle(75.0, 58.0, 4.5), Button(P + pad::GUIDE)),
        region("Mute", "靜音", "", Round(70.0, 67.0, 10.0, 4.0, 2.0), Button(P + pad::EXTRA)),
        region("Cross", "✕", "✕", Circle(120.0, 52.5, 5.6), Button(P + pad::SOUTH)),
        region("Circle", "○", "○", Circle(129.5, 43.0, 5.6), Button(P + pad::EAST)),
        region("Square", "□", "□", Circle(110.5, 43.0, 5.6), Button(P + pad::WEST)),
        region("Triangle", "△", "△", Circle(120.0, 33.5, 5.6), Button(P + pad::NORTH)),
    ]
};

#[rustfmt::skip]
static SWITCH_PRO: [Region; 19] = {
    const P: u16 = PAD_CODES[2];
    [
        region("ZL", "ZL", "ZL", Outline("M49.33 12.31 Q39.74 8.29 29.27 6.75 Q25.7 6.3 25.36 9.88 L25.21 11.35 Q25.06 12.94 26.66 12.94 L49.2 12.94 Q50.8 12.94 49.33 12.31"), Trigger(LEFT_TRIGGER)).at([23.1, 6.7, 17.0, 12.0]).text([26.02, 7.44, 14.00, 5.50], 14.0),
        region("ZR", "ZR", "ZR", Outline("M100.67 12.31 Q110.26 8.29 120.73 6.75 Q124.3 6.3 124.64 9.88 L124.79 11.35 Q124.94 12.94 123.34 12.94 L100.8 12.94 Q99.2 12.94 100.67 12.31"), Trigger(LEFT_TRIGGER + 1)).at([109.9, 6.7, 17.0, 12.0]).text([109.98, 7.44, 14.00, 5.50], 14.0),
        region("L", "L", "L", Outline("M44.82 19.61 L61.8 19.61 Q63 19.61 61.99 18.96 Q58.77 16.9 55.42 15.17 Q54 14.44 52.4 14.44 L26.52 14.44 Q24.92 14.44 24.76 16.04 L23.86 25.48 Q23.69 27.27 25.08 26.13 C29.85 22.51 36.23 20.41 44.82 19.61"), Button(P + pad::LB)).at([40.1, 6.7, 17.0, 12.0]).text([29.96, 14.43, 20.00, 5.20], 8.75),
        region("R", "R", "R", Outline("M105.18 19.61 L88.2 19.61 Q87 19.61 88.01 18.96 Q91.23 16.9 94.58 15.17 Q96 14.44 97.6 14.44 L123.48 14.44 Q125.08 14.44 125.24 16.04 L126.14 25.48 Q126.31 27.27 124.92 26.13 C120.15 22.51 113.77 20.41 105.18 19.61"), Button(P + pad::RB)).at([92.9, 6.7, 17.0, 12.0]).text([100.04, 14.43, 20.00, 5.20], 8.75),
        region("Body", "外殼", "", Outline("M45 21.5 C58 20 92 20 105 21.5 C121 23 129 29 133 42 C139 61 144 78 143 88 C142 99 131 102 124 93 C116 82 112 77 102 77 L48 77 C38 77 34 82 26 93 C19 102 8 99 7 88 C6 78 11 61 17 42 C21 29 29 23 45 21.5"), Base).at(BODY_BUTTON),
        region("LS", "左搖桿", "LS", Circle(38.0, 42.0, 12.0), Stick(P + pad::LS, 0)),
        region("RS", "右搖桿", "RS", Circle(91.0, 62.0, 12.0), Stick(P + pad::RS, 2)),
        dpad(P, pad::UP, 57.0, 62.0), dpad(P, pad::DOWN, 57.0, 62.0), dpad(P, pad::LEFT, 57.0, 62.0), dpad(P, pad::RIGHT, 57.0, 62.0),
        region("Minus", "−", "−", Circle(61.0, 31.5, 4.0), Button(P + pad::BACK)),
        region("Plus", "＋", "+", Circle(89.0, 31.5, 4.0), Button(P + pad::START)),
        region("Capture", "截圖", "", Round(64.0, 42.0, 6.5, 6.5, 1.2), Button(P + pad::EXTRA)),
        region("Home", "HOME", "", Circle(83.0, 45.0, 4.0), Button(P + pad::GUIDE)),
        region("B", "B", "B", Circle(112.0, 51.5, 5.6), Button(P + pad::SOUTH)),
        region("A", "A", "A", Circle(121.5, 42.0, 5.6), Button(P + pad::EAST)),
        region("Y", "Y", "Y", Circle(102.5, 42.0, 5.6), Button(P + pad::WEST)),
        region("X", "X", "X", Circle(112.0, 32.5, 5.6), Button(P + pad::NORTH)),
    ]
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_parts_shrink_the_extent() {
        let mouse = Device::find(keys::MOUSE).unwrap();
        assert_eq!(mouse.extent(0), Some([9.0, 10.0, 45.0, 44.0]));
        assert_eq!(mouse.size(), [4.0, 5.0]);
        assert_eq!(mouse.extent(0b11_0000), Some([20.0, 10.0, 34.0, 44.0]), "沒有側鍵時不留空位");
        assert_eq!(mouse.extent(0b11_1111), None);
    }

    #[test]
    fn finds_the_visible_part_under_a_point() {
        for device in &DEVICES {
            let [left, top, w, h] = device.extent(0).unwrap();
            for (i, region) in device.regions.iter().enumerate().filter(|(_, r)| !matches!(r.role, Base)) {
                let b = region.path().bounds();
                // 彎曲的部位，正中央可能在外形外面；文字一定在裡面。
                let [x, y, width, height] = region.text.map_or([b.x(), b.y(), b.width(), b.height()], |t| t.0);
                let center = [x + width / 2.0, y + height / 2.0];
                let point = [center[0] - left, center[1] - top];
                assert_eq!(device.region_at(0, point, [w, h]), Some(i), "{} {}", device.name, region.name);
                assert_ne!(device.region_at(1 << i, point, [w, h]), Some(i));
            }
            assert_eq!(device.region_at(0, [0.0, 0.0], [w, h]), None, "角落是空的");
        }
    }

    #[test]
    fn stretching_keeps_curves_round() {
        let square = |path: &Path| path.bounds().width() / path.bounds().height();
        for device in &DEVICES {
            let [_, _, w, h] = device.extent(0).unwrap();
            for [x, y] in [[1.0, 1.0], [2.0, 1.0], [1.0, 2.0]] {
                let target = Rect::from_xywh(0.0, 0.0, w * x, h * y).unwrap();
                let place = device.place(0, target, 1.0, 1.0 / device.unit[0]).unwrap();
                let (mut right, mut bottom) = (0.0_f32, 0.0_f32);
                for region in device.regions {
                    let path = region.placed(&place);
                    (right, bottom) = (right.max(path.bounds().right()), bottom.max(path.bounds().bottom()));
                    if let Circle(..) = region.shape {
                        assert!((square(&path) - 1.0).abs() < 0.01, "{} {}", device.name, region.name);
                    }
                }
                assert!((right - w * x).abs() < 0.1 && (bottom - h * y).abs() < 0.1, "{} 填滿範圍", device.name);
            }
        }
    }

    #[test]
    fn devices_are_listed_in_the_key_table_with_unique_parts() {
        for device in &DEVICES {
            assert_eq!(keys::find(device.name).map(|k| k.0), Some(device.code));
            for (i, a) in device.regions.iter().enumerate() {
                assert!(!a.name.contains(['!', '#', ':', '@', '=', ' ']));
                assert!(device.regions[i + 1..].iter().all(|b| a.name != b.name && a.label != b.label), "{}", a.name);
            }
        }
    }

    #[test]
    fn pad_buttons_do_not_overlap() {
        for device in &DEVICES[1..] {
            let round = |r: &Region| match r.shape {
                Circle(x, y, r) => Some((x, y, r)),
                _ => None,
            };
            let circles: Vec<_> = device.regions.iter().filter_map(|r| Some((r.name, round(r)?))).collect();
            for (i, (a, p)) in circles.iter().enumerate() {
                for (b, q) in &circles[i + 1..] {
                    assert!((p.0 - q.0).hypot(p.1 - q.1) > p.2 + q.2, "{}: {a} {b}", device.name);
                }
            }
        }
    }
}

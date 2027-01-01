//! 可拖曳的版面預覽。

use super::ACCENT;
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};
use overkey::{
    config::Look,
    layout::{self, Key, MIN_SPAN},
    render::{self, State},
};
use std::collections::BTreeSet;

/// 位置與大小都對齊到四分之一顆鍵。
pub const STEP: f32 = 0.25;
/// 要容得下選取框與節點。
const MARGIN: f32 = 24.0;
/// 一顆標準鍵最多畫這麼多像素；按鍵少的時候不必撐滿畫面。
const MAX_UNIT: f32 = 72.0;
const HANDLE: f32 = 10.0;
/// 選取框離內容的距離。
const SELECTION_GAP: f32 = 4.0;
/// 每次縮放的最小幅度。
const SCALE_STEP: f32 = 0.05;
/// 中間灰，深色、淺色與半透明的按鍵都看得清楚。
const BACKDROP: Color32 = Color32::from_gray(96);

pub fn snap(value: f32) -> f32 {
    (value / STEP).round() * STEP
}

enum Drag {
    Move { from: Pos2, keys: Vec<Key> },
    /// 只改寬高，文字大小不變。
    Resize { from: Pos2, key: Key, index: usize, node: Node },
    /// 連同間距縮放選取的項目。
    Scale { from: Pos2, keys: Vec<Key>, node: Node },
    Select { from: Pos2 },
}

/// 選取框上的節點；-1 是左側、上側，0 是中間，1 是右側、下側。
#[derive(Clone, Copy, PartialEq)]
pub struct Node {
    x: i8,
    y: i8,
}

impl Node {
    /// 角在前面：框很小、節點重疊時優先拉到角。
    pub const ALL: [Self; 8] = {
        const fn node(x: i8, y: i8) -> Node {
            Node { x, y }
        }
        [node(-1, -1), node(1, -1), node(-1, 1), node(1, 1), node(-1, 0), node(1, 0), node(0, -1), node(0, 1)]
    };

    pub fn of(self, r: Rect) -> Pos2 {
        r.center() + vec2(self.x as f32, self.y as f32) * r.size() / 2.0
    }

    fn opposite(self) -> Self {
        Self { x: -self.x, y: -self.y }
    }

    fn is_corner(self) -> bool {
        self.x != 0 && self.y != 0
    }

    fn cursor(self) -> CursorIcon {
        match (self.x, self.y) {
            (_, 0) => CursorIcon::ResizeHorizontal,
            (0, _) => CursorIcon::ResizeVertical,
            (x, y) if x == y => CursorIcon::ResizeNwSe,
            _ => CursorIcon::ResizeNeSw,
        }
    }

    /// 從這個節點拖曳 `by` 之後，寬與高各變成原來的幾倍；拉角時維持比例。
    fn factor(self, r: Rect, by: Vec2) -> [f32; 2] {
        let across = self.of(r) - self.opposite().of(r);
        let factor = 1.0 + by.dot(across) / across.length_sq().max(1.0);
        [if self.x == 0 { 1.0 } else { factor }, if self.y == 0 { 1.0 } else { factor }]
    }
}

fn handle(at: Pos2) -> Rect {
    Rect::from_center_size(at, Vec2::splat(HANDLE))
}

fn grabbed(frame: Rect, p: Pos2) -> Option<Node> {
    Node::ALL.into_iter().find(|n| handle(n.of(frame)).expand(3.0).contains(p))
}

#[derive(Default)]
pub struct Canvas {
    drag: Option<Drag>,
    /// 拖曳期間固定不變，畫面才不會跟著縮放。
    view: Option<View>,
    texture: Option<(egui::TextureHandle, Drawn)>,
}

/// 版面座標與螢幕座標的換算。
#[derive(Clone, Copy)]
struct View {
    origin: Pos2,
    unit: f32,
}

impl View {
    /// 一顆鍵取整數像素，預覽才不必縮放。
    fn fit(area: Rect, keys: &[Key], ppp: f32) -> Self {
        let [left, top, right, bottom] = layout::bounds(keys).unwrap_or([0.0, 0.0, 1.0, 1.0]);
        let size = vec2(right - left, bottom - top);
        let room = (area.size() - Vec2::splat(MARGIN * 2.0)).max(Vec2::splat(1.0));
        let unit = ((room.x / size.x).min(room.y / size.y) * ppp).floor().clamp(1.0, MAX_UNIT) / ppp;
        Self { origin: area.center() - (vec2(left, top) + size / 2.0) * unit, unit }
    }

    fn rect(self, k: &Key) -> Rect {
        Rect::from_min_size(self.origin + vec2(k.x, k.y) * self.unit, vec2(k.w, k.h) * self.unit)
    }

    fn to_layout(self, p: Pos2) -> Vec2 {
        (p - self.origin) / self.unit
    }

    fn bounds<'a>(self, keys: impl IntoIterator<Item = &'a Key>) -> Option<Rect> {
        keys.into_iter().map(|k| self.rect(k)).reduce(Rect::union)
    }

    /// 選取框；周圍的節點用來改變大小。
    fn selection(self, keys: &[Key], selected: &BTreeSet<usize>, advanced: bool) -> Option<Rect> {
        let single = advanced && selected.len() == 1;
        let frame = self.bounds(selected.iter().filter_map(|&i| keys.get(i)))?;
        Some(if single { frame } else { frame.expand(SELECTION_GAP) })
    }
}

/// 決定預覽圖內容的所有輸入；相同就沿用上一張。
#[derive(PartialEq)]
struct Drawn {
    keys: Vec<Key>,
    look: Look,
    unit: u32,
    selected: BTreeSet<usize>,
}

impl Canvas {
    /// 一顆鍵在畫面上的中心，以及一顆標準鍵的邊長。
    #[cfg(test)]
    pub fn locate(&self, index: usize, keys: &[Key]) -> (Pos2, f32) {
        let view = self.view.unwrap();
        (view.rect(&keys[index]).center(), view.unit)
    }

    #[cfg(test)]
    pub fn selection(&self, keys: &[Key], selected: &BTreeSet<usize>, advanced: bool) -> Rect {
        self.view.unwrap().selection(keys, selected, advanced).unwrap()
    }

    /// 清出背景並決定縮放，讓整個版面放得下。
    fn begin(&mut self, ui: &mut egui::Ui, keys: &[Key]) -> (egui::Response, egui::Painter, View) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        painter.rect_filled(response.rect, 0.0, BACKDROP);
        let kept = self.view.filter(|_| self.drag.is_some());
        let view = kept.unwrap_or_else(|| View::fit(response.rect, keys, painter.pixels_per_point()));
        self.view = Some(view);
        (response, painter, view)
    }

    /// 上色模式：點過或拖過的按鍵與部位塗上第 `color` 個重點色，0 是恢復原色。
    pub fn show_painting(&mut self, ui: &mut egui::Ui, keys: &mut [Key], look: &Look, color: usize) {
        self.drag = None;
        let (response, painter, view) = self.begin(ui, keys);
        let under = response.hover_pos().and_then(|p| {
            let index = keys.iter().rposition(|k| view.rect(k).contains(p))?;
            let frame = view.rect(&keys[index]);
            let (at, size) = ((p - frame.min).into(), frame.size().into());
            let part = keys[index].device().map_or(Some(0), |d| d.region_at(keys[index].hidden, at, size))?;
            Some((index, part))
        });
        if let Some((index, part)) = under {
            ui.set_cursor_icon(CursorIcon::PointingHand);
            if response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()) {
                keys[index].set_paint(part, color);
            }
        }
        self.paint_keys(&painter, view, keys, look, &BTreeSet::new());
    }

    /// 簡易模式以組為單位選取與移動；`target` 是下方鍵盤圖正在編輯的那一組。
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        keys: &mut [Key],
        look: &Look,
        selected: &mut BTreeSet<usize>,
        advanced: bool,
        target: Option<usize>,
    ) {
        let (response, painter, view) = self.begin(ui, keys);
        let members = |keys: &[Key], index: usize| -> Vec<usize> {
            (0..keys.len()).filter(|&i| i == index || !advanced && keys[i].group == keys[index].group).collect()
        };

        let hit = |keys: &[Key], p: Pos2| keys.iter().rposition(|k| view.rect(k).contains(p));
        let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
        if response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
            response.request_focus();
            if let Some(from) = response.interact_pointer_pos() {
                let on_selection = view.selection(keys, selected, advanced).and_then(|f| grabbed(f, from));
                let single = selected.first().copied().filter(|&i| advanced && selected.len() == 1 && keys[i].device().is_none());
                self.drag = Some(if let Some(node) = on_selection {
                    match single {
                        Some(index) => Drag::Resize { from, key: keys[index].clone(), index, node },
                        None => Drag::Scale { from, keys: keys.to_vec(), node },
                    }
                } else if let Some(index) = hit(keys, from) {
                    let chosen = members(keys, index);
                    if add && selected.contains(&index) {
                        selected.retain(|i| !chosen.contains(i));
                    } else {
                        if !add && !selected.contains(&index) {
                            selected.clear();
                        }
                        selected.extend(chosen);
                    }
                    Drag::Move { from, keys: keys.to_vec() }
                } else {
                    if !add {
                        selected.clear();
                    }
                    Drag::Select { from }
                });
            }
        }

        let mut marquee = None;
        if let (Some(drag), Some(p)) = (&self.drag, ui.input(|i| i.pointer.latest_pos())) {
            match drag {
                Drag::Move { from, keys: start } => {
                    let by = (p - *from) / view.unit;
                    for &i in selected.iter() {
                        (keys[i].x, keys[i].y) = (start[i].x + snap(by.x), start[i].y + snap(by.y));
                    }
                }
                Drag::Resize { from, key: start, index, node } => {
                    let by = (p - *from) / view.unit;
                    let span = |size: f32, by: f32, side: i8| match side {
                        0 => size,
                        _ => (size + snap(by * side as f32)).clamp(MIN_SPAN, layout::MAX_SPAN),
                    };
                    let (w, h) = (span(start.w, by.x, node.x), span(start.h, by.y, node.y));
                    let key = &mut keys[*index];
                    (key.w, key.h) = (w, h);
                    // 拉左側或上側時，對面的邊不動。
                    key.x = if node.x < 0 { start.x + start.w - w } else { start.x };
                    key.y = if node.y < 0 { start.y + start.h - h } else { start.y };
                }
                Drag::Scale { from, keys: start, node } => {
                    if let (Some(frame), Some(first)) = (view.bounds(selected.iter().map(|&i| &start[i])), selected.first()) {
                        let before = start[*first].scale;
                        let wanted = node.factor(frame, p - *from);
                        let stepped = |axis: usize| {
                            (before[axis] * wanted[axis] / SCALE_STEP).round().max(1.0) * SCALE_STEP / before[axis]
                        };
                        let factor = match (node.is_corner(), node.x) {
                            (true, _) => [stepped(0); 2],
                            (_, 0) => [1.0, stepped(1)],
                            _ => [stepped(0), 1.0],
                        };
                        let anchor = view.to_layout(node.opposite().of(frame));
                        keys.clone_from_slice(start);
                        layout::scale(keys, selected, factor, anchor.into());
                    }
                }
                Drag::Select { from } => marquee = Some(Rect::from_two_pos(*from, p)),
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            if let Some(area) = marquee.take() {
                selected.extend((0..keys.len()).filter(|&i| area.intersects(view.rect(&keys[i]))).flat_map(|i| members(keys, i)));
            }
            self.drag = None;
        }

        let selection = view.selection(keys, selected, advanced);
        if let Some(p) = response.hover_pos() {
            if let Some(node) = selection.and_then(|f| grabbed(f, p)) {
                ui.set_cursor_icon(node.cursor());
            } else if keys.iter().any(|k| view.rect(k).contains(p)) {
                ui.set_cursor_icon(CursorIcon::Move);
            }
        }

        // 整組選取只畫外框；逐鍵選取時讓它顯示按下的樣子，順便預覽按下的顏色。
        let lit = if advanced { selected.clone() } else { BTreeSet::new() };
        self.paint_keys(&painter, view, keys, look, &lit);

        let outline = |rect, width, color| _ = painter.rect_stroke(rect, 4.0, Stroke::new(width, color), StrokeKind::Middle);
        let groups = layout::groups(keys);
        // 下方面板編輯的那一組；只有一組時不必標示。
        if let Some(target) = target.filter(|_| groups.len() > 1)
            && !keys.iter().enumerate().any(|(i, k)| !advanced && k.group == target && selected.contains(&i))
            && let Some(frame) = view.bounds(keys.iter().filter(|k| k.group == target))
        {
            outline(frame.expand(SELECTION_GAP), 1.0, ACCENT);
        }
        if advanced && selected.len() > 1 {
            selected.iter().for_each(|&i| outline(view.rect(&keys[i]), 2.0, ACCENT));
        }
        if let Some(frame) = selection {
            outline(frame, 2.0, ACCENT);
            for node in Node::ALL {
                painter.rect_filled(handle(node.of(frame)), 2.0, Color32::WHITE);
                painter.rect_stroke(handle(node.of(frame)), 2.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
            }
        }
        if let Some(r) = marquee {
            painter.rect_filled(r, 0.0, ACCENT.gamma_multiply(0.2));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }
    }

    /// 與 overlay 用同一套繪圖；`selected` 顯示按下的樣子。
    fn paint_keys(&mut self, painter: &egui::Painter, view: View, keys: &[Key], look: &Look, selected: &BTreeSet<usize>) {
        let Some([left, top, right, bottom]) = layout::bounds(keys) else {
            let font = egui::TextStyle::Body.resolve(&painter.ctx().global_style());
            let center = painter.clip_rect().center();
            painter.text(center, egui::Align2::CENTER_CENTER, "從上方加入鍵盤、滑鼠或搖桿", font, Color32::WHITE);
            return;
        };
        let mut keys = keys.to_vec();
        layout::normalize(&mut keys);
        let unit = (view.unit * painter.pixels_per_point()).round().max(1.0) as u32;
        let wanted = Drawn { keys, look: look.clone(), unit, selected: selected.clone() };

        if self.texture.as_ref().is_none_or(|(_, drawn)| *drawn != wanted) {
            let sheet = render::draw(&wanted.keys, &wanted.look, [unit; 2], unit);
            let mut pixels = sheet.idle.pixels.clone();
            for (i, cell) in sheet.cells.iter().enumerate() {
                let state = State { is_down: &|_| selected.contains(&i), axis: &|_| 0.0 };
                sheet.paint(&mut pixels, cell, cell.whole(), &state);
            }
            let rgba: Vec<u8> = pixels.iter().flat_map(|p| { let [b, g, r, a] = p.to_le_bytes(); [r, g, b, a] }).collect();
            let image = egui::ColorImage::from_rgba_premultiplied([sheet.idle.width, sheet.idle.height], &rgba);
            let texture = painter.ctx().load_texture("版面", image, egui::TextureOptions::LINEAR);
            self.texture = Some((texture, wanted));
        }
        if let Some((texture, _)) = &self.texture {
            let rect = Rect::from_min_size(view.origin + vec2(left, top) * view.unit, vec2(right - left, bottom - top) * view.unit);
            painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
    }
}

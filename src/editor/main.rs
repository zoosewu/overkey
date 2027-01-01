#![windows_subsystem = "windows"]

mod canvas;
mod install;
mod net;
mod projects;
#[cfg(test)]
mod tests;
mod updater;

use canvas::{Canvas, STEP};
use eframe::egui::{self, Button, Color32, DragValue, Key as Shortcut, Modifiers, RichText, Sense, Stroke, vec2};
use overkey::{
    EDITOR_TITLE, OVERLAY_TITLE, app_icon,
    config::{self, Config, Look, Rgba, Style, THEMES},
    layout::{self, Key, MAX_SPAN, MIN_SPAN},
    wide,
};
use std::{collections::BTreeSet, fs, io, path::Path, time::Duration};
use updater::{Request, Updater};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
    UI::{
        Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NO_UI, SHFILEOPSTRUCTW, SHFileOperationW},
        WindowsAndMessaging::{
            FindWindowW, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SW_RESTORE, SendMessageW, SetForegroundWindow,
            ShowWindow, WM_SETICON,
        },
    },
};

/// 停止修改這麼久才記錄復原點並寫入暫存檔，打字或調色途中不會一直寫。
const SETTLE_DELAY: f64 = 0.4;

/// 主題色，與圖示的 W 相同；用在選取框這類線條。
const ACCENT: Color32 = Color32::from_rgb(0xFF, 0x81, 0x63);
/// 墊在白字底下的主題色。
const ACCENT_FILL: Color32 = Color32::from_rgb(0xA8, 0x41, 0x2B);

fn main() -> eframe::Result {
    let take_turn = || unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, wide(format!("Local\\{OVERLAY_TITLE}-editor")).as_ptr());
        let taken = mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS;
        if taken && !mutex.is_null() {
            CloseHandle(mutex);
        }
        !taken
    };
    let mut first = take_turn();
    if std::env::args().any(|arg| arg == updater::UPDATED) {
        // 更新後由舊的設定視窗開啟，等它結束。
        for _ in 0..100 {
            if first {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            first = take_turn();
        }
    }
    unsafe {
        if !first {
            let window = FindWindowW(std::ptr::null(), wide(EDITOR_TITLE).as_ptr());
            if !window.is_null() {
                ShowWindow(window, SW_RESTORE);
                SetForegroundWindow(window);
                return Ok(());
            }
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1120.0, 760.0]).with_min_inner_size([960.0, 600.0])
            // 空的圖示讓 eframe 不放自己的標誌。
            .with_icon(egui::IconData::default()),
        ..Default::default()
    };
    eframe::run_native(
        EDITOR_TITLE,
        options,
        Box::new(|cc| {
            set_up_style(&cc.egui_ctx);
            set_window_icon();
            install::clean_up(config::dir());
            Ok(Box::new(Editor::start()))
        }),
    )
}

/// eframe 只收一張圖再自行縮小；直接用 exe 裡對應尺寸的圖示才清楚。
fn set_window_icon() {
    unsafe {
        let window = FindWindowW(std::ptr::null(), wide(EDITOR_TITLE).as_ptr());
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            SendMessageW(window, WM_SETICON, kind as _, app_icon(metric) as _);
        }
    }
}

fn set_up_style(ctx: &egui::Context) {
    load_system_fonts(ctx);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(10.0, 5.0);
        style.spacing.interact_size.y = 28.0;
        style.visuals.selection.bg_fill = ACCENT_FILL;
        style.visuals.selection.stroke.color = Color32::WHITE;
        style.visuals.text_cursor.stroke.color = ACCENT;
    });
}

/// 內建字型沒有中文與搖桿符號，改用系統字型。
fn load_system_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let folder = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("Fonts")).unwrap_or_default();
    for (i, file) in ["segoeui.ttf", "msjh.ttc", "seguisym.ttf"].iter().enumerate() {
        if let Ok(data) = fs::read(folder.join(file)) {
            fonts.font_data.insert(file.to_string(), egui::FontData::from_owned(data).into());
            fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(i, file.to_string());
        }
    }
    ctx.set_fonts(fonts);
}

/// 可以復原的內容。
#[derive(Clone, PartialEq)]
struct Document {
    keys: Vec<Key>,
    look: Look,
}

/// 處理完未存檔的修改之後要做的事。
#[derive(Clone)]
enum Next {
    Stay,
    Close,
    /// 換上新版後重新開啟。
    Restart,
    Open(String),
}

enum Dialog {
    Unsaved(Next),
    SaveAs { name: String, next: Next },
    Rename { name: String },
    Simplify,
    /// 刪除自訂版面，或把內建版面回復原狀。
    Discard,
}

struct Editor {
    layout: String,
    layouts: Vec<(String, String)>,
    document: Document,
    /// 磁碟上的內容。
    saved: Document,
    /// 最後一個復原點之後的內容。
    settled: Document,
    undo: Vec<Document>,
    redo: Vec<Document>,
    changed_at: Option<f64>,
    selected: BTreeSet<usize>,
    /// 逐鍵擺放；關閉時按鍵照標準鍵盤排列，只能移動整組。
    advanced: bool,
    /// 最近選過的一組，下方面板編輯的就是它。
    board: Option<usize>,
    /// 正在塗的顏色，0 是恢復原色；None 時預覽用來選取與移動。
    brush: Option<usize>,
    canvas: Canvas,
    /// 在「顯示的按鍵」上按住滑過時，要切換成顯示或隱藏，以及哪一組。
    sweep: Option<(bool, Option<usize>)>,
    dialog: Option<Dialog>,
    /// 已經決定關閉，不再詢問。
    closing: bool,
    error: Option<String>,
    updater: Updater,
}

impl Editor {
    fn new() -> Self {
        let config = Config::load();
        let saved = Document { keys: config.keys(), look: config.look };
        Self {
            advanced: !layout::is_arranged(&saved.keys),
            board: None,
            layout: config.layout,
            layouts: config::layouts(),
            document: saved.clone(),
            settled: saved.clone(),
            saved,
            undo: Vec::new(),
            redo: Vec::new(),
            changed_at: None,
            selected: BTreeSet::new(),
            brush: None,
            canvas: Canvas::default(),
            sweep: None,
            dialog: None,
            closing: false,
            error: None,
            updater: Updater::new(),
        }
    }

    /// 啟動時接續上次沒存到的修改；按「復原」可回到存檔的內容。
    fn start() -> Self {
        let Some((draft, keys)) = config::read_draft() else { return Self::new() };
        let saved = Config::load();
        if draft.layout != saved.layout {
            // 存檔失敗只會讓 overlay 停在別的版面，編輯仍可繼續。
            let _ = Config { layout: draft.layout, ..saved }.save();
        }
        let mut editor = Self::new();
        editor.document = Document { keys, look: draft.look };
        editor.advanced = !layout::is_arranged(&editor.document.keys);
        editor.settle();
        editor
    }

    fn is_dirty(&self) -> bool {
        self.document.look != self.saved.look || !layout::same(&self.document.keys, &self.saved.keys)
    }

    fn report(&mut self, action: &str, result: io::Result<()>) -> bool {
        self.error = result.err().map(|e| format!("{action}失敗：{e}"));
        self.error.is_none()
    }

    /// 寫入目前版面與外觀，overlay 隨即更新。回傳是否成功。
    fn save(&mut self) -> bool {
        self.settle();
        self.save_to(&self.layout.clone())
    }

    fn save_to(&mut self, layout: &str) -> bool {
        let keys = normalized(&self.document.keys);
        // 只改外觀時不產生版面檔，內建版面才不會被當成改過。
        if layout != self.layout || !layout::same(&keys, &self.saved.keys) {
            if keys.is_empty() {
                self.error = Some("版面是空的，先加入鍵盤、滑鼠或搖桿".into());
                return false;
            }
            if !self.report("存檔", config::write_layout(layout, &keys)) {
                return false;
            }
        }
        // 重新讀設定再寫，overlay 剛存的位置與版面才不會被蓋掉。
        let mut config = Config { look: self.document.look.clone(), ..Config::load() };
        if layout != self.layout {
            config.layout = layout.to_owned();
        }
        if !self.report("存檔", config.save()) {
            return false;
        }
        self.saved = self.document.clone();
        self.update_draft();
        true
    }

    /// 一次操作結束後記錄復原點，並更新暫存檔。
    fn settle(&mut self) {
        self.changed_at = None;
        if self.document != self.settled {
            self.undo.push(std::mem::replace(&mut self.settled, self.document.clone()));
            self.redo.clear();
            self.update_draft();
        }
    }

    fn update_draft(&mut self) {
        let result = if self.is_dirty() {
            let config = Config { layout: self.layout.clone(), look: self.document.look.clone(), ..Config::default() };
            config::write_draft(&config, &normalized(&self.document.keys))
        } else {
            config::remove_draft()
        };
        if let Err(e) = result {
            self.error = Some(format!("無法寫入暫存檔：{e}"));
        }
    }

    fn step_history(&mut self, back: bool) {
        self.settle();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(document) = from.pop() {
            to.push(std::mem::replace(&mut self.document, document));
            self.selected.clear();
            self.advanced |= !layout::is_arranged(&self.document.keys);
            self.settled = self.document.clone();
            self.update_draft();
        }
    }

    fn set_advanced(&mut self, advanced: bool) {
        self.settle();
        self.advanced = advanced;
        self.selected.clear();
        if !advanced {
            layout::arrange(&mut self.document.keys);
        }
    }

    /// 有未存檔的修改時先詢問，否則直接進行。
    fn proceed(&mut self, ctx: &egui::Context, next: Next) {
        self.settle();
        if self.is_dirty() {
            self.dialog = Some(Dialog::Unsaved(next));
        } else {
            self.finish(ctx, next);
        }
    }

    fn finish(&mut self, ctx: &egui::Context, next: Next) {
        match next {
            Next::Stay => {}
            Next::Close => {
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Next::Restart => {
                if self.updater.restart() {
                    self.finish(ctx, Next::Close);
                }
            }
            Next::Open(layout) => self.open(layout),
        }
    }

    /// 放棄未存檔的修改，切換到另一個版面。
    fn open(&mut self, layout: String) {
        self.report("切換版面", Config { layout, ..Config::load() }.save());
        self.reload();
    }

    /// 以磁碟上的內容為準重新開始。
    fn reload(&mut self) {
        let Self { canvas, error, updater, .. } = std::mem::replace(self, Self::new());
        *self = Self { canvas, error, updater, ..std::mem::replace(self, Self::new()) };
        self.update_draft();
    }

    /// 視窗回到前景時，跟上 overlay 選單或手動改檔造成的變更。
    fn sync(&mut self) {
        let config = Config::load();
        let same = config.layout == self.layout && config.look == self.saved.look;
        if self.dialog.is_none() && !self.is_dirty() && !(same && layout::same(&config.keys(), &self.saved.keys)) {
            self.reload();
        }
    }

    fn unused_name() -> String {
        (1..).map(|n| format!("我的版面 {n}")).find(|name| !config::layout_path(name).exists()).unwrap_or_default()
    }

    /// 可以用來建立新版面檔的名稱。
    fn check_name(&mut self, name: &str) -> bool {
        self.error = if name.is_empty() {
            Some("請輸入名稱".into())
        } else if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) || name.ends_with('.') {
            Some("名稱不能包含 \\ / : * ? \" < > |，也不能以句點結尾".into())
        } else if config::is_built_in(name) || config::layout_path(name).exists() {
            Some(format!("已經有「{name}」"))
        } else {
            None
        };
        self.error.is_none()
    }

    fn save_as(&mut self, name: &str) -> bool {
        self.settle();
        let name = name.trim();
        if !self.check_name(name) || !self.save_to(name) {
            return false;
        }
        self.layout = name.to_owned();
        self.layouts = config::layouts();
        true
    }

    /// 只改檔名，未存檔的修改留著。
    fn rename(&mut self, name: &str) -> bool {
        self.settle();
        let name = name.trim();
        if name == self.layout {
            return true;
        }
        if !self.check_name(name)
            || !self.report("重新命名", fs::rename(config::layout_path(&self.layout), config::layout_path(name)))
            || !self.report("重新命名", Config { layout: name.to_owned(), ..Config::load() }.save())
        {
            return false;
        }
        self.layout = name.to_owned();
        self.layouts = config::layouts();
        self.update_draft();
        true
    }

    /// 移到資源回收筒：自訂版面等於刪除，內建版面等於回復原狀。
    fn discard(&mut self) {
        if self.report("刪除", recycle(&config::layout_path(&self.layout))) {
            let next = if config::is_built_in(&self.layout) { self.layout.clone() } else { Config::default().layout };
            self.open(next);
        }
    }

    fn delete_selected(&mut self) {
        let mut index = 0;
        self.document.keys.retain(|_| {
            index += 1;
            !self.selected.contains(&(index - 1))
        });
        self.selected.clear();
    }

    /// 下方面板要編輯哪一組：選取中的，否則是最近選過的那組。
    fn target(&mut self) -> Option<usize> {
        let keys = &self.document.keys;
        let selected = self.selected.iter().find_map(|&i| keys.get(i));
        let recent = keys.iter().find(|k| Some(k.group) == self.board);
        self.board = selected.or(recent).or(keys.first()).map(|k| k.group);
        self.board
    }

    fn select_group(&mut self, group: usize) {
        let keys = self.document.keys.iter().enumerate();
        self.selected = keys.filter(|(_, k)| k.group == group).map(|(i, _)| i).collect();
    }

    fn add_group(&mut self, keys: Vec<Key>) {
        let group = layout::add_group(&mut self.document.keys, keys);
        self.select_group(group);
    }

    fn toggle_key(&mut self, key: &Key) {
        let Some(group) = self.target() else {
            return self.add_group(vec![key.clone()]);
        };
        layout::toggle(&mut self.document.keys, group, key, self.advanced);
        if self.advanced {
            // 剛加入的鍵直接選取，接著就能拖曳。
            let added = self.document.keys.iter().position(|k| k.group == group && k.code == key.code);
            self.selected = added.into_iter().collect();
        } else {
            self.select_group(group);
        }
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui) {
        if self.dialog.is_some() || self.updater.about || ui.ctx().text_edit_focused() || egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Shortcut::S) {
            self.ask_name(Next::Stay);
        }
        if pressed(Modifiers::COMMAND, Shortcut::S) {
            self.save();
        }
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Shortcut::Z) || pressed(Modifiers::COMMAND, Shortcut::Y) {
            self.step_history(false);
        }
        if pressed(Modifiers::COMMAND, Shortcut::Z) {
            self.step_history(true);
        }
        if pressed(Modifiers::COMMAND, Shortcut::A) {
            self.selected = (0..self.document.keys.len()).collect();
        }
        if pressed(Modifiers::NONE, Shortcut::Escape) {
            self.selected.clear();
            self.brush = None;
        }
        if self.selected.is_empty() {
            return;
        }
        if pressed(Modifiers::NONE, Shortcut::Delete) || pressed(Modifiers::NONE, Shortcut::Backspace) {
            self.delete_selected();
        }
        for (key, x, y) in [
            (Shortcut::ArrowLeft, -STEP, 0.0),
            (Shortcut::ArrowRight, STEP, 0.0),
            (Shortcut::ArrowUp, 0.0, -STEP),
            (Shortcut::ArrowDown, 0.0, STEP),
        ] {
            if pressed(Modifiers::NONE, key) {
                for &i in &self.selected {
                    self.document.keys[i].x += x;
                    self.document.keys[i].y += y;
                }
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let current = self.layouts.iter().find(|l| l.0 == self.layout).map_or(self.layout.as_str(), |l| &l.1);
            let mut chosen = None;
            let combo = egui::ComboBox::from_id_salt("layout").width(180.0).selected_text(current).show_ui(ui, |ui| {
                for (id, name) in &self.layouts {
                    if ui.selectable_label(*id == self.layout, name).clicked() && *id != self.layout {
                        chosen = Some(id.clone());
                    }
                }
            });
            name_widget(&combo.response, egui::Role::ComboBox, "選擇版面");
            if let Some(id) = chosen {
                self.proceed(ui.ctx(), Next::Open(id));
            }
            if !config::is_built_in(&self.layout) {
                if ui.button("重新命名").clicked() {
                    self.error = None;
                    self.dialog = Some(Dialog::Rename { name: self.layout.clone() });
                }
                if ui.button("刪除").clicked() {
                    self.dialog = Some(Dialog::Discard);
                }
            } else if config::layout_path(&self.layout).exists() && ui.button("回復原始版面").clicked() {
                self.dialog = Some(Dialog::Discard);
            }
            ui.separator();
            let dirty = self.is_dirty();
            if ui.add_enabled(dirty, Button::new("存檔").selected(dirty)).on_hover_text("Ctrl+S").clicked() {
                self.save();
            }
            if ui.button("另存").on_hover_text("Ctrl+Shift+S").clicked() {
                self.ask_name(Next::Stay);
            }
            ui.separator();
            ui.menu_button("＋ 加入", |ui| {
                let mut item = |ui: &mut egui::Ui, name: &str, keys: Vec<Key>| {
                    if ui.button(name).clicked() {
                        self.add_group(keys);
                    }
                };
                layout::keyboards().into_iter().for_each(|(name, keys)| item(ui, name, keys));
                ui.separator();
                layout::devices().for_each(|(name, keys)| item(ui, name, keys));
            });
            ui.separator();
            if ui.add_enabled(!self.undo.is_empty(), Button::new("復原")).on_hover_text("Ctrl+Z").clicked() {
                self.step_history(true);
            }
            if ui.add_enabled(!self.redo.is_empty(), Button::new("重做")).on_hover_text("Ctrl+Y").clicked() {
                self.step_history(false);
            }
            ui.separator();
            for (advanced, name, hint) in
                [(false, "簡易", "按鍵照標準鍵盤排列，只移動整組"), (true, "進階", "每顆按鍵都能自由擺放")]
            {
                if ui.selectable_label(self.advanced == advanced, name).on_hover_text(hint).clicked() && self.advanced != advanced {
                    if advanced || layout::is_arranged(&self.document.keys) {
                        self.set_advanced(advanced);
                    } else {
                        self.dialog = Some(Dialog::Simplify);
                    }
                }
            }
            if let Some(error) = self.error.as_ref().filter(|_| self.dialog.is_none()) {
                ui.label(RichText::new(error).color(ui.visuals().error_fg_color));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("關於").clicked() {
                    self.updater.about = true;
                }
            });
        });
    }

    /// 選取的那組有哪些鍵：亮著的會顯示在版面上，點一下切換。
    fn parts_panel(&mut self, ui: &mut egui::Ui) {
        const MAX_UNIT: f32 = 36.0;
        let target = self.target();
        let (pressed, down, released) =
            ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
        // 滑太快會跳過中間的鍵，所以看這一格走過的整段路。
        let path = ui.input(|i| i.pointer.latest_pos().map(|to| (to - i.pointer.delta(), to)));
        if !down && !released {
            self.sweep = None;
        }
        let mut sweep = self.sweep;
        let members: Vec<Key> = self.document.keys.iter().filter(|k| Some(k.group) == target).cloned().collect();
        let [_, _, right, bottom] = layout::bounds(&*layout::BOARD).unwrap_or_default();
        let unit = (ui.available_width() / right).min(MAX_UNIT);
        ui.strong("顯示的按鍵");
        ui.spacing_mut().button_padding = vec2(0.0, 0.0);
        ui.vertical_centered(|ui| {
            // 鍵盤與滑鼠用同樣大小的範圍，切換選取時上方的預覽才不會跳動。
            let (area, _) = ui.allocate_exact_size(vec2(right, bottom) * unit, Sense::hover());
            let mut toggle = |ui: &mut egui::Ui, rect: egui::Rect, name: &str, label: &str, shown: bool| {
                let button = Button::new(RichText::new(label).size(11.0)).selected(shown).truncate();
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(1.0)).id_salt(name));
                let response = child.add_sized(rect.shrink(1.0).size(), button);
                // 左右 Shift、兩處數字這類標籤相同的鍵，靠名稱區分。
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, shown, name));
                let response = if label == name { response } else { response.on_hover_text(name) };
                if pressed && response.is_pointer_button_down_on() {
                    sweep = Some((!shown, target));
                    return true;
                }
                match (sweep, path) {
                    // 整組都關掉後會換成編輯另一組，不能接著關。
                    (Some((show, group)), Some((from, to))) => down && group == target && shown != show && crosses(rect, from, to),
                    // 鍵盤或螢幕閱讀器。
                    _ => response.clicked(),
                }
            };
            let device = members.iter().find_map(|k| Some((k.group, k.hidden, k.device()?)));
            if let Some((group, hidden, device)) = device {
                let Some([left, top, width, height]) = device.extent(0) else { return };
                let [across, down] = device.unit;
                let unit = vec2(across / down, 1.0) * area.height() / height;
                let corner = area.center_top() - vec2(width / 2.0 * unit.x, 0.0);
                for (i, region) in device.regions.iter().enumerate() {
                    let [x, y, w, h] = region.button();
                    let rect = egui::Rect::from_min_size(corner + vec2(x - left, y - top) * unit, vec2(w, h) * unit);
                    let text = if region.glyph.is_empty() { region.label } else { region.glyph };
                    if toggle(ui, rect, region.label, text, hidden & 1 << i == 0) {
                        layout::toggle_part(&mut self.document.keys, group, i);
                        self.select_group(group);
                    }
                }
                self.sweep = sweep;
                return;
            }
            for key in &*layout::BOARD {
                let rect = egui::Rect::from_min_size(area.min + vec2(key.x, key.y) * unit, vec2(key.w, key.h) * unit);
                if toggle(ui, rect, &key.name, &key.label, members.iter().any(|k| k.code == key.code)) {
                    self.toggle_key(key);
                }
            }
            // 版面原本是空的，第一顆鍵才建立一組。
            self.sweep = sweep.map(|(show, group)| (show, group.or_else(|| self.target())));
        });
    }

    fn ask_name(&mut self, next: Next) {
        self.settle();
        self.error = None;
        self.dialog = Some(Dialog::SaveAs { name: Self::unused_name(), next });
    }

    fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.dialog else { return };
        /// 對話框裡按下的按鈕；`Other` 是另存。
        #[derive(Clone, Copy, PartialEq)]
        enum Answer {
            Yes,
            Other,
            No,
            Cancel,
        }
        let current = self.layouts.iter().find(|l| l.0 == self.layout).map_or(self.layout.as_str(), |l| &l.1);
        let response = modal(ctx, "dialog").show(ctx, |ui| {
            ui.set_width(360.0);
            let (title, choices): (String, &[(&str, Answer)]) = match dialog {
                Dialog::Unsaved(_) => (
                    format!("「{current}」有未存檔的修改"),
                    &[("覆蓋", Answer::Yes), ("另存新版面", Answer::Other), ("不儲存", Answer::No), ("取消", Answer::Cancel)],
                ),
                Dialog::SaveAs { .. } => ("另存版面".into(), &[("儲存", Answer::Yes), ("取消", Answer::Cancel)]),
                Dialog::Rename { .. } => ("重新命名版面".into(), &[("改名", Answer::Yes), ("取消", Answer::Cancel)]),
                Dialog::Simplify => (
                    "改成簡易模式會清掉自訂的按鍵位置與大小".into(),
                    &[("清掉並改成簡易", Answer::Yes), ("取消", Answer::Cancel)],
                ),
                Dialog::Discard if config::is_built_in(&self.layout) => (
                    format!("把「{current}」回復成原始版面？目前的內容會移到資源回收筒"),
                    &[("回復", Answer::Yes), ("取消", Answer::Cancel)],
                ),
                Dialog::Discard => (
                    format!("刪除「{current}」？檔案會移到資源回收筒"),
                    &[("刪除版面", Answer::Yes), ("取消", Answer::Cancel)],
                ),
            };
            ui.strong(title);
            let mut answer = None;
            if let Dialog::SaveAs { name, .. } | Dialog::Rename { name } = dialog {
                let field = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                name_widget(&field, egui::Role::TextInput, "版面名稱");
                if ui.input(|i| i.key_pressed(Shortcut::Enter)) {
                    answer = Some(Answer::Yes);
                } else if ui.memory(|m| m.focused().is_none()) {
                    field.request_focus();
                }
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for &(label, choice) in choices {
                    if (if choice == Answer::Yes { primary_button(ui, label) } else { ui.button(label) }).clicked() {
                        answer = Some(choice);
                    }
                }
            });
            answer
        });
        let answer = if response.should_close() { Some(Answer::Cancel) } else { response.inner };
        let Some(answer) = answer else { return };
        let Some(dialog) = self.dialog.take() else { return };
        match (dialog, answer) {
            (_, Answer::Cancel) => self.error = None,
            (Dialog::Unsaved(next), Answer::Yes) => {
                if self.save() {
                    self.finish(ctx, next);
                }
            }
            (Dialog::Unsaved(next), Answer::Other) => self.ask_name(next),
            (Dialog::Unsaved(next), _) => {
                self.document = self.saved.clone();
                self.update_draft();
                self.finish(ctx, next);
            }
            // 名稱不能用時留在對話框裡修改。
            (Dialog::SaveAs { name, next }, _) => {
                if self.save_as(&name) {
                    self.finish(ctx, next);
                } else {
                    self.dialog = Some(Dialog::SaveAs { name, next });
                }
            }
            (Dialog::Rename { name }, _) => {
                if !self.rename(&name) {
                    self.dialog = Some(Dialog::Rename { name });
                }
            }
            (Dialog::Simplify, _) => self.set_advanced(false),
            (Dialog::Discard, _) => self.discard(),
        }
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.strong("外觀");
        let look = &mut self.document.look;
        ui.horizontal(|ui| {
            for (style, _, name) in Style::ALL {
                ui.selectable_value(&mut look.style, style, name);
            }
        });
        ui.horizontal(|ui| {
            for (name, colors) in THEMES {
                if swatch(ui, name, [colors.key, colors.pressed_key], look.colors == colors).clicked() {
                    look.colors = colors;
                }
            }
        });
        egui::Grid::new("look").num_columns(3).min_col_width(64.0).show(ui, |ui| {
            let c = &mut look.colors;
            ui.label("");
            ui.label("按鍵");
            ui.label("文字");
            ui.end_row();
            ui.label("平常");
            color_button(ui, "平常的按鍵顏色", &mut c.key);
            color_button(ui, "平常的文字顏色", &mut c.text);
            ui.end_row();
            ui.label("按下");
            color_button(ui, "按下的按鍵顏色", &mut c.pressed_key);
            color_button(ui, "按下的文字顏色", &mut c.pressed_text);
            ui.end_row();
        });
        ui.horizontal(|ui| {
            let label = ui.label("圓角").id;
            ui.add(egui::Slider::new(&mut look.corner, 0..=config::MAX_CORNER).suffix(" px")).labelled_by(label);
        });

        ui.add_space(8.0);
        ui.strong("按鍵上色");
        ui.horizontal(|ui| {
            for color in 0..=config::ACCENT_COUNT {
                let name = if color == 0 { "原色".to_owned() } else { format!("重點色 {color}") };
                let chosen = self.brush == Some(color);
                if swatch(ui, &name, [self.document.look.idle(color).0; 2], chosen).clicked() {
                    self.brush = (!chosen).then_some(color);
                    self.selected.clear();
                }
            }
        });
        if let Some(color) = self.brush {
            ui.horizontal(|ui| {
                if let Some(accent) = color.checked_sub(1).and_then(|i| self.document.look.accents.get_mut(i)) {
                    color_button(ui, "修改重點色", accent);
                }
                ui.label("點預覽裡的按鍵，按 Esc 結束");
            });
        }

        if self.selected.is_empty() || self.brush.is_some() {
            return;
        }
        ui.add_space(8.0);
        ui.separator();
        let first = self.selected.first().map(|&i| self.document.keys[i].clone());
        let Some(mut key) = first else { return };
        let single = self.selected.len() == 1;
        ui.strong(match (key.device(), self.selected.len()) {
            (Some(device), 1) => device.label.to_owned(),
            (None, 1) if self.advanced => format!("按鍵 {}", key.name),
            (_, n) if self.advanced => format!("選取 {n} 項"),
            _ => "鍵盤".to_owned(),
        });
        egui::Grid::new("selection").num_columns(3).min_col_width(64.0).show(ui, |ui| {
            if self.advanced && single && key.device().is_none() {
                let label = ui.label("文字").id;
                let field = egui::TextEdit::singleline(&mut key.label).desired_width(64.0);
                if ui.add(field).labelled_by(label).changed() {
                    self.selected.iter().for_each(|&i| self.document.keys[i].label = key.label.clone());
                }
                ui.end_row();
            }
            ui.label("");
            ui.label("寬");
            ui.label("高");
            ui.end_row();
            let number = |ui: &mut egui::Ui, name, field: DragValue| {
                let response = ui.add(field);
                name_widget(&response, egui::Role::SpinButton, name);
                response.changed()
            };
            ui.label("縮放");
            for (axis, name) in ["寬的縮放", "高的縮放"].into_iter().enumerate() {
                let mut percent = key.scale[axis] * 100.0;
                let range = layout::MIN_SCALE * 100.0..=layout::MAX_SCALE * 100.0;
                if number(ui, name, DragValue::new(&mut percent).range(range).fixed_decimals(0).suffix(" %")) {
                    let keys = &mut self.document.keys;
                    let [left, top, ..] = layout::bounds(self.selected.iter().map(|&i| &keys[i])).unwrap_or_default();
                    let mut factor = [1.0; 2];
                    factor[axis] = percent / 100.0 / key.scale[axis];
                    layout::scale(keys, &self.selected, factor, [left, top]);
                }
            }
            ui.end_row();
            if self.advanced {
                fn field(value: &mut f32) -> DragValue<'_> {
                    DragValue::new(value).range(MIN_SPAN..=MAX_SPAN).speed(0.02).fixed_decimals(2)
                }
                ui.label("大小");
                if number(ui, "寬", field(&mut key.w)) {
                    self.selected.iter().for_each(|&i| self.document.keys[i].w = canvas::snap(key.w));
                }
                if number(ui, "高", field(&mut key.h)) {
                    self.selected.iter().for_each(|&i| self.document.keys[i].h = canvas::snap(key.h));
                }
                ui.end_row();
            }
        });
        if ui.button("移除選取的項目").on_hover_text("Delete").clicked() {
            self.delete_selected();
        }
    }

    /// 有未存檔的修改時攔下關閉；視窗縮到最小時也會執行。
    fn intercept_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            self.settle();
            if self.is_dirty() {
                // overlay 結束時也會走到這裡，視窗可能縮小或被蓋住。
                for command in [
                    egui::ViewportCommand::CancelClose,
                    egui::ViewportCommand::Minimized(false),
                    egui::ViewportCommand::Focus,
                ] {
                    ctx.send_viewport_cmd(command);
                }
                self.dialog = Some(Dialog::Unsaved(Next::Close));
            }
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            self.sync();
        }
        let before = self.document.clone();
        self.shortcuts(ui);
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::right("side").resizable(false).exact_size(260.0).show(ui, |ui| self.side_panel(ui));
        egui::Panel::bottom("board").resizable(false).show(ui, |ui| {
            ui.add_space(4.0);
            self.parts_panel(ui);
            ui.add_space(8.0);
        });
        let preview = egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let target = self.target();
            let Document { keys, look } = &mut self.document;
            match self.brush {
                Some(color) => self.canvas.show_painting(ui, keys, look, color),
                None => self.canvas.show(ui, keys, look, &mut self.selected, self.advanced, target),
            }
        });
        if self.brush.is_some() {
            // 上色時加入或切換按鍵不留下選取。
            self.selected.clear();
        }

        let banner = self.updater.banner(ui, preview.response.rect);
        let about = self.updater.about_page(ui.ctx());
        if let Some(Request::Restart) = banner.or(about) {
            self.proceed(ui.ctx(), Next::Restart);
        }
        self.show_dialog(ui.ctx());

        let now = ui.input(|i| i.time);
        if self.document != before && self.document != self.settled {
            self.changed_at = Some(now);
        }
        if let Some(changed_at) = self.changed_at {
            let wait = SETTLE_DELAY - (now - changed_at);
            if ui.input(|i| i.pointer.any_down()) {
                // 拖曳中；放開時會再收到事件。
            } else if wait <= 0.0 {
                self.settle();
            } else {
                ui.ctx().request_repaint_after(Duration::from_secs_f64(wait));
            }
        }
    }

}

impl eframe::App for Editor {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.intercept_close(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.updater.poll(ui.ctx());
        self.show(ui);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.updater.finish();
    }
}

fn normalized(keys: &[Key]) -> Vec<Key> {
    let mut keys = keys.to_vec();
    layout::normalize(&mut keys);
    keys
}

fn modal(ctx: &egui::Context, name: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(name)).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(16.0))
}

/// 畫面上的主要動作。
fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(Button::new(label).selected(true))
}

/// 給螢幕閱讀器的名稱；用在畫面上沒有文字的控制項。
fn name_widget(response: &egui::Response, kind: egui::Role, name: &str) {
    response.widget_info(|| egui::WidgetInfo::labeled(kind, true, name));
}

fn color32(c: Rgba) -> Color32 {
    let [r, g, b, a] = c.bytes();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn color_button(ui: &mut egui::Ui, name: &str, color: &mut Rgba) {
    let mut bytes = color.bytes();
    let response = ui.color_edit_button_srgba_unmultiplied(&mut bytes);
    name_widget(&response, egui::Role::ColorWell, name);
    if response.changed() {
        *color = Rgba(u32::from_be_bytes(bytes));
    }
}

/// 可以選的色塊，左右兩半各一個顏色。
fn swatch(ui: &mut egui::Ui, name: &str, colors: [Rgba; 2], selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(32.0, 28.0), Sense::click());
    name_widget(&response, egui::Role::Button, name);
    let (left, right) = rect.shrink(3.0).split_left_right_at_fraction(0.5);
    let round = |west, east| egui::CornerRadius { nw: west, sw: west, ne: east, se: east };
    ui.painter().rect_filled(left, round(4, 0), color32(colors[0]));
    ui.painter().rect_filled(right, round(0, 4), color32(colors[1]));
    let visuals = ui.visuals();
    let stroke = if selected || response.has_focus() {
        Stroke::new(2.0, ACCENT)
    } else if response.hovered() {
        visuals.widgets.hovered.fg_stroke
    } else {
        visuals.widgets.noninteractive.bg_stroke
    };
    ui.painter().rect_stroke(rect.shrink(1.0), 6.0, stroke, egui::StrokeKind::Inside);
    response.on_hover_text(name)
}

/// 從 `from` 到 `to` 的路線有沒有經過 `rect`。
fn crosses(rect: egui::Rect, from: egui::Pos2, to: egui::Pos2) -> bool {
    const STEP: f32 = 4.0;
    let steps = (from.distance(to) / STEP).ceil().max(1.0) as usize;
    (0..=steps).any(|i| rect.contains(from.lerp(to, i as f32 / steps as f32)))
}

fn recycle(path: &Path) -> io::Result<()> {
    // 清單以兩個零結尾。
    let from: Vec<u16> = wide(path).into_iter().chain([0]).collect();
    let mut operation: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    operation.wFunc = FO_DELETE;
    operation.pFrom = from.as_ptr();
    operation.fFlags = (FOF_ALLOWUNDO | FOF_NO_UI) as _;
    match unsafe { SHFileOperationW(&mut operation) } {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

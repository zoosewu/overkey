//! 離屏操作整個編輯器，並檢查實際寫出的檔案。
//! 設定環境變數 `OVERKEY_SHOTS` 為資料夾時，會存下各步驟的截圖。

use super::*;
use eframe::egui::Pos2;
use egui_kittest::{Harness, kittest::Queryable};

type App = Harness<'static, Editor>;

fn run(app: &mut App) {
    // 每步 0.25 秒，足夠觸發延後存檔。
    app.run_steps(4);
}

fn click(app: &mut App, label: &str) {
    app.get_by_label(label).click();
    run(app);
}

fn drag(app: &mut App, from: Pos2, to: Pos2) {
    app.hover_at(from);
    app.drag_at(from);
    app.hover_at(from + (to - from) / 2.0);
    app.hover_at(to);
    app.drop_at(to);
    run(app);
}

fn shot(app: &mut App, name: &str) {
    if let Some(folder) = std::env::var_os("OVERKEY_SHOTS") {
        app.render().unwrap().save(Path::new(&folder).join(format!("{name}.png"))).unwrap();
    }
}

fn saved(id: &str, name: &str) -> Key {
    config::read_layout(id).into_iter().find(|k| k.name == name).unwrap_or_else(|| panic!("{id} 裡沒有 {name}"))
}

fn saved_index(app: &App, name: &str) -> usize {
    app.state().document.keys.iter().position(|k| k.name == name).unwrap()
}

fn current<'a>(app: &'a App, name: &str) -> &'a Key {
    &app.state().document.keys[saved_index(app, name)]
}

fn launch() -> App {
    let mut app = Harness::builder()
        .with_size([1120.0, 760.0])
        .with_context_setup(set_up_style)
        .build_ui_state(
            |ui, editor: &mut Editor| {
                editor.intercept_close(ui.ctx());
                editor.show(ui);
            },
            Editor::start(),
        );
    run(&mut app);
    app
}

fn press_close(app: &mut App) {
    let viewport = app.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
    viewport.events.push(egui::ViewportEvent::Close);
    app.step();
    app.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.clear();
    run(app);
}

fn draft_exists() -> bool {
    config::read_draft().is_some()
}

fn reset() {
    let _ = config::remove_draft();
    Updater::forget();
    let _ = fs::remove_file(config::path());
    let _ = fs::remove_dir_all(config::layout_path("left").parent().unwrap());
}

/// 所有步驟共用同一個資料夾，所以是一個測試。
#[test]
fn edits_reach_the_files_only_when_saved() {
    reset();
    arranging_and_groups();
    reset();
    scaling();
    reset();
    gamepads();
    reset();
    painting();
    reset();
    saving();
    reset();
    updating();
    if std::env::var_os("OVERKEY_DOCS").is_some() {
        reset();
        documentation();
    }
}

fn updating() {
    let mut app = launch();
    let ctx = app.ctx.clone();
    let next = {
        let (major, rest) = env!("CARGO_PKG_VERSION").split_once('.').unwrap();
        let minor: u32 = rest.split('.').next().unwrap().parse().unwrap();
        move |by: u32| format!("{major}.{}.0", minor + by)
    };
    let offer = |by: u32| format!("有新版本 v{}", next(by));

    // 沒有快取又離線：不顯示其他專案；自動檢查失敗不出聲，手動的才說。
    app.state_mut().updater.pretend_offline(&ctx, false);
    click(&mut app, "關於");
    assert!(app.query_by_label("作者的其他專案").is_none() && app.query_by_label("無法檢查更新").is_none());
    app.state_mut().updater.pretend_offline(&ctx, true);
    run(&mut app);
    assert!(app.query_by_label("重試").is_some());
    shot(&mut app, "about_offline");

    app.state_mut().updater.load_projects(projects::tests::online);
    app.state_mut().updater.pretend(&ctx, env!("CARGO_PKG_VERSION"));
    run(&mut app);
    assert!(app.query_by_label_contains("已是最新版（上次檢查：今天 ").is_some());
    assert!(app.query_by_label("作者的其他專案").is_some());
    shot(&mut app, "about");
    app.key_press(Shortcut::Escape);
    run(&mut app);
    assert!(app.query_by_label("檢查更新").is_none());

    // 次版較新時出現橫幅；「稍後」只管這次執行，「略過」管整個次版。
    app.state_mut().updater.pretend(&ctx, &next(1));
    run(&mut app);
    shot(&mut app, "banner");
    app.get_by_label(&offer(1));
    click(&mut app, "稍後");
    assert!(app.query_by_label(&offer(1)).is_none());
    let mut app = launch();
    let ctx = app.ctx.clone();
    click(&mut app, "略過此版本");
    assert!(app.query_by_label(&offer(1)).is_none());
    let mut app2 = launch();
    assert!(app2.query_by_label(&offer(1)).is_none());
    click(&mut app2, "關於");
    app2.get_by_label(&offer(1));
    drop(app2);

    // 切換版面不影響更新狀態。
    app.state_mut().updater.pretend(&ctx, &next(2));
    app.state_mut().updater.pretend_download(&ctx, Ok(0.68));
    app.state_mut().open("full".into());
    run(&mut app);
    app.get_by_label(&format!("正在下載 v{}", next(2)));
    shot(&mut app, "banner_progress");
    app.state_mut().updater.pretend_download(&ctx, Err("簽章驗證失敗"));
    run(&mut app);
    shot(&mut app, "banner_failed");
    app.get_by_label("手動下載");

    // 有未存檔的修改時，重新啟動前先問。
    app.state_mut().updater.pretend_download(&ctx, Ok(1.0));
    run(&mut app);
    click(&mut app, "W");
    shot(&mut app, "banner_ready");
    click(&mut app, "立即重新啟動");
    assert!(matches!(app.state().dialog, Some(Dialog::Unsaved(Next::Restart))));
    click(&mut app, "取消");
}

/// 產生 `docs/screenshots/` 的圖：`OVERKEY_DOCS=1 cargo test --bin overkey-editor`。
fn documentation() {
    /// 測試工具在四周留的空白。
    const EDGE: f32 = 8.0;
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/screenshots");
    fs::create_dir_all(&folder).unwrap();
    let start = || {
        let mut app = launch();
        app.set_size(vec2(1280.0, 800.0) + vec2(EDGE, EDGE) * 2.0);
        run(&mut app);
        app
    };
    let keep = |app: &mut App, name: &str| {
        app.event(egui::Event::PointerGone);
        run(app);
        let image = app.render().unwrap();
        let edge = EDGE as u32;
        let image = image::imageops::crop_imm(&image, edge, edge, 1280, 800).to_image();
        image.save(folder.join(format!("{name}.png"))).unwrap();
    };

    let mut app = start();
    let paint = |app: &mut App, color: usize, names: &[&str]| {
        for name in names {
            let index = saved_index(app, name);
            app.state_mut().document.keys[index].set_paint(0, color);
        }
    };
    paint(&mut app, 1, &["W", "A", "S", "D"]);
    paint(&mut app, 2, &["Q", "E", "R"]);
    app.state_mut().save();
    run(&mut app);
    keep(&mut app, "01-editor");

    Config { layout: "gamepad".into(), ..Config::load() }.save().unwrap();
    let mut app = start();
    for name in ["PS5", "Switch Pro"] {
        click(&mut app, "＋ 加入");
        click(&mut app, name);
    }
    app.state_mut().selected.clear();
    app.state_mut().document.look.style = Style::Flat;
    app.state_mut().save();
    run(&mut app);
    keep(&mut app, "02-gamepads");

    let mut app = start();
    app.state_mut().updater.load_projects(|url| net::get(url)?.ok_or_else(|| "找不到檔案".into()));
    let ctx = app.ctx.clone();
    app.state_mut().updater.pretend(&ctx, env!("CARGO_PKG_VERSION"));
    click(&mut app, "關於");
    keep(&mut app, "03-about");
}

fn arranging_and_groups() {
    let mut app = launch();
    shot(&mut app, "start");
    assert!(!config::path().exists() && !draft_exists(), "沒有修改就不寫檔");
    assert!(!app.state().advanced);

    // 簡易模式：8 出現在 5 的右邊三格，滑鼠讓位；還沒存檔，只寫暫存。
    click(&mut app, "8");
    assert_eq!((current(&app, "8").x, current(&app, "8").y), (current(&app, "5").x + 3.0, current(&app, "5").y));
    assert_eq!(current(&app, "Mouse").x, 9.25);
    assert!(draft_exists() && !config::layout_path("left").exists());
    shot(&mut app, "simple");

    // 拖曳任何一顆鍵都是移動整組。
    let before = (current(&app, "Mouse").y, current(&app, "Q").y);
    let (from, unit) = app.state().canvas.locate(saved_index(&app, "W"), &app.state().document.keys);
    drag(&mut app, from, from + vec2(0.0, unit));
    assert_eq!((current(&app, "Mouse").y, current(&app, "Q").y), (before.0, before.1 + 1.0));
    assert!(layout::is_arranged(&app.state().document.keys));
    app.key_press_modifiers(Modifiers::COMMAND, Shortcut::Z);
    run(&mut app);
    assert_eq!(current(&app, "Q").y, before.1);
    click(&mut app, "重做");
    assert_eq!(current(&app, "Q").y, before.1 + 1.0);
    click(&mut app, "復原");

    // 同一個版面放第二組鍵盤；剛加入的那組是編輯對象。
    click(&mut app, "＋ 加入");
    click(&mut app, "數字區");
    assert_eq!(layout::groups(&app.state().document.keys).len(), 3);
    let count = |app: &App, name: &str| app.state().document.keys.iter().filter(|k| k.name == name).count();
    click(&mut app, "W");
    assert_eq!(count(&app, "W"), 2);
    click(&mut app, "W");
    assert_eq!(count(&app, "W"), 1);
    shot(&mut app, "numpad");

    // 按住滑過去，整排切換成和第一顆一樣；只算一次操作。
    let center = |app: &App, name: &str| app.get_by_label(name).rect().center();
    let (from, to) = (center(&app, "F1"), center(&app, "F12"));
    drag(&mut app, from, to);
    assert!((1..=12).all(|n| count(&app, &format!("F{n}")) == 1));
    shot(&mut app, "swept");
    app.key_press_modifiers(Modifiers::COMMAND, Shortcut::Z);
    run(&mut app);
    assert!((1..=12).all(|n| count(&app, &format!("F{n}")) == 0), "一次復原");
    click(&mut app, "重做");
    drag(&mut app, to, from);
    assert!((1..=12).all(|n| count(&app, &format!("F{n}")) == 0), "從亮著的開始就是關掉");
    drag(&mut app, from, from);
    assert_eq!(count(&app, "F1"), 1, "滑鼠點一下只切換一次");
    drag(&mut app, from, from);
    assert_eq!(count(&app, "F1"), 0);

    // 滑鼠選擇要顯示的按鈕。
    click(&mut app, "＋ 加入");
    click(&mut app, "滑鼠");
    assert_eq!(count(&app, "Mouse"), 2);
    click(&mut app, "前側鍵");
    click(&mut app, "後側鍵");
    let mice: Vec<u32> = app.state().document.keys.iter().filter(|k| k.device().is_some()).map(|k| k.hidden).collect();
    assert_eq!(mice, [0, 0b11_0000], "只影響選取的那隻");
    shot(&mut app, "mouse");
    app.key_press(Shortcut::Delete);
    run(&mut app);
    assert_eq!(count(&app, "Mouse"), 1);

    // 進階模式逐鍵擺放；切回簡易前先確認，而且可以復原。
    click(&mut app, "進階");
    app.state_mut().selected = [saved_index(&app, "Q")].into();
    app.key_press(Shortcut::ArrowUp);
    run(&mut app);
    let moved = current(&app, "Q").y;
    assert_eq!(moved, current(&app, "W").y - 0.25);
    shot(&mut app, "advanced");
    click(&mut app, "簡易");
    shot(&mut app, "simplify");
    click(&mut app, "取消");
    assert!(app.state().advanced);
    assert_eq!(current(&app, "Q").y, moved);
    click(&mut app, "簡易");
    click(&mut app, "清掉並改成簡易");
    assert_eq!(current(&app, "Q").y, current(&app, "W").y);
    click(&mut app, "復原");
    assert!(app.state().advanced, "復原到自由擺放的內容時要回到進階模式");
    assert_eq!(current(&app, "Q").y, moved);
    click(&mut app, "重做");
    click(&mut app, "簡易");
    assert!(app.state().dialog.is_none() && !app.state().advanced, "沒有東西會被清掉就不詢問");
}

fn scaling() {
    let mut app = launch();
    click(&mut app, "＋ 加入");
    shot(&mut app, "add");
    click(&mut app, "數字區");
    let frame = |app: &App| {
        let editor = app.state();
        editor.canvas.selection(&editor.document.keys, &editor.selected, editor.advanced)
    };
    let bounds = |app: &App, group: usize| {
        layout::bounds(app.state().document.keys.iter().filter(|k| k.group == group)).unwrap()
    };
    let close = |a: f32, b: f32| (a - b).abs() < 0.01;
    let group = current(&app, "Num8").group;

    // 拉選取框的八個節點：只有那一組改變；角維持比例，邊只改一個方向，對面不動。
    for node in canvas::Node::ALL {
        let selection = frame(&app);
        let old = bounds(&app, group);
        let way = (node.of(selection) - selection.center()) / (selection.size() / 2.0);
        drag(&mut app, node.of(selection), node.of(selection) + way * selection.size() / 2.0);
        let (scale, new) = (current(&app, "Num8").scale, bounds(&app, group));
        for (axis, way) in [way.x, way.y].into_iter().enumerate() {
            let name = format!("節點 {way:?} 軸 {axis}：{scale:?}");
            assert!((scale[axis] - if way == 0.0 { 1.0 } else { 1.5 }).abs() < 0.06, "{name}");
            assert!(way > 0.0 || close(old[axis + 2], new[axis + 2]), "{name}");
            assert!(way < 0.0 || close(old[axis], new[axis]), "{name}");
        }
        assert!(way.x == 0.0 || way.y == 0.0 || scale[0] == scale[1]);
        assert_eq!((current(&app, "W").w, current(&app, "Mouse").w), (1.0, 4.0));
        assert!(layout::is_arranged(&app.state().document.keys));
        if way == vec2(1.0, 0.0) {
            shot(&mut app, "scaled");
        }
        click(&mut app, "復原");
        app.state_mut().select_group(group);
        run(&mut app);
    }

    // 進階模式拉單一顆鍵只改寬高，不改文字大小。
    click(&mut app, "進階");
    app.state_mut().selected = [saved_index(&app, "W")].into();
    run(&mut app);
    let selection = frame(&app);
    let old = current(&app, "W").clone();
    drag(&mut app, selection.left_center(), selection.left_center() - vec2(selection.width(), 0.0));
    let new = current(&app, "W");
    assert_eq!((new.w, new.h, new.x + new.w, new.scale), (2.0, 1.0, old.x + old.w, [1.0; 2]));
    shot(&mut app, "advanced_key");
}

fn gamepads() {
    let mut app = launch();
    app.state_mut().document.keys.clear();
    run(&mut app);
    shot(&mut app, "empty");
    for (i, (name, part)) in [("Xbox", "A"), ("PS5", "觸控板"), ("Switch Pro", "截圖")].into_iter().enumerate() {
        click(&mut app, "＋ 加入");
        click(&mut app, name);
        click(&mut app, part);
        let keys = &app.state().document.keys;
        assert_eq!((keys.len(), keys[i].hidden.count_ones()), (i + 1, 1), "{name}");
        shot(&mut app, &format!("pad{i}"));
    }
    click(&mut app, "存檔");
    assert!(layout::same(&config::read_layout("left"), &app.state().document.keys));
}

fn painting() {
    let mut app = launch();
    let paint = |app: &App, name: &str, part: usize| current(app, name).paint(part);
    // 從一顆鍵拖到另一顆；相同時就是點一下。
    let sweep = |app: &mut App, names: [&str; 2]| {
        let [from, to] = names.map(|n| app.state().canvas.locate(saved_index(app, n), &app.state().document.keys).0);
        drag(app, from, to);
    };

    // 選了顏色之後，點或拖過的鍵都上色，位置不變。
    click(&mut app, "重點色 1");
    let before = app.state().document.keys.clone();
    sweep(&mut app, ["W"; 2]);
    sweep(&mut app, ["A", "D"]);
    assert_eq!(["W", "A", "S", "D", "Q"].map(|k| paint(&app, k, 0)), [1, 1, 1, 1, 0]);
    assert!(app.state().document.keys.iter().zip(&before).all(|(a, b)| (a.x, a.y) == (b.x, b.y)));
    assert!(app.state().selected.is_empty() && !app.state().advanced);

    // 滑鼠只塗點到的部位；新加入的鍵也能接著塗。
    click(&mut app, "重點色 2");
    sweep(&mut app, ["Mouse"; 2]);
    let mouse = current(&app, "Mouse");
    let parts: Vec<usize> = (0..6).map(|i| mouse.paint(i)).collect();
    assert_eq!(parts.iter().sum::<usize>(), 2, "{parts:?}");
    click(&mut app, "8");
    sweep(&mut app, ["8"; 2]);
    assert_eq!((paint(&app, "8", 0), paint(&app, "W", 0)), (2, 1));
    shot(&mut app, "painting");

    // 恢復原色、復原、離開上色。
    click(&mut app, "原色");
    sweep(&mut app, ["A"; 2]);
    assert_eq!(paint(&app, "A", 0), 0);
    click(&mut app, "復原");
    assert_eq!(paint(&app, "A", 0), 1);
    app.key_press(Shortcut::Escape);
    run(&mut app);
    assert!(app.state().brush.is_none());
    sweep(&mut app, ["S"; 2]);
    assert!(!app.state().selected.is_empty() && paint(&app, "S", 0) == 1);

    // 進階模式共用，切回簡易不會清掉顏色。
    click(&mut app, "進階");
    click(&mut app, "重點色 3");
    sweep(&mut app, ["E"; 2]);
    click(&mut app, "重點色 3");
    assert!(app.state().brush.is_none(), "再點一次結束上色");
    click(&mut app, "簡易");
    assert!(app.state().dialog.is_none());
    click(&mut app, "存檔");
    assert_eq!((saved("left", "E").paint(0), saved("left", "W").paint(0)), (3, 1));
    shot(&mut app, "painted");
}

fn saving() {
    let mut app = launch();
    click(&mut app, "8");
    app.key_press_modifiers(Modifiers::COMMAND, Shortcut::S);
    run(&mut app);
    saved("left", "8");
    assert!(!draft_exists() && !app.state().is_dirty());

    // 改回原樣不算修改。
    click(&mut app, "5");
    assert!(app.state().is_dirty());
    click(&mut app, "5");
    assert!(!app.state().is_dirty() && !draft_exists());

    // 沒存就結束程式：下次接著編輯，復原可回到存檔的內容。
    click(&mut app, "平面");
    click(&mut app, "F5");
    drop(app);
    let mut app = launch();
    assert!(app.state().is_dirty());
    assert_eq!(app.state().document.look.style, Style::Flat);
    current(&app, "F5");
    click(&mut app, "復原");
    assert!(!app.state().is_dirty() && !draft_exists());
    click(&mut app, "重做");

    // 按 X：取消留在原處，另存會建立新版面並關閉，原版面不變。
    press_close(&mut app);
    shot(&mut app, "close");
    click(&mut app, "取消");
    assert!(!app.state().closing && app.state().is_dirty());
    press_close(&mut app);
    click(&mut app, "另存新版面");
    app.get_by_label("版面名稱");
    shot(&mut app, "save_as");
    click(&mut app, "儲存");
    assert!(app.state().closing);
    saved("我的版面 1", "F5");
    assert!(config::read_layout("left").iter().all(|k| k.name != "F5"));
    assert_eq!((Config::load().layout.as_str(), Config::load().look.style), ("我的版面 1", Style::Flat));

    // 不儲存。
    let mut app = launch();
    click(&mut app, "F6");
    press_close(&mut app);
    click(&mut app, "不儲存");
    assert!(app.state().closing && !draft_exists());
    assert!(config::read_layout("我的版面 1").iter().all(|k| k.name != "F6"));

    // 覆蓋；overlay 期間移動過視窗、OBS 換過版面，都不能被蓋掉。
    let mut app = launch();
    click(&mut app, "F6");
    Config { position: Some((12, 34)), key_size: [80, 64], hidden: true, layout: "full".into(), ..Config::load() }.save().unwrap();
    press_close(&mut app);
    click(&mut app, "覆蓋");
    assert!(app.state().closing);
    saved("我的版面 1", "F6");
    let config = Config::load();
    assert_eq!((config.position, config.layout.as_str()), (Some((12, 34)), "full"));
    assert_eq!((config.key_size, config.hidden), ([80, 64], true));

    // 沒有修改就直接關閉，不詢問。
    let mut app = launch();
    press_close(&mut app);
    assert!(app.state().dialog.is_none());

    // 切換版面也會詢問。
    click(&mut app, "W");
    app.get_by_label("選擇版面").click();
    run(&mut app);
    click(&mut app, "我的版面 1");
    assert!(matches!(app.state().dialog, Some(Dialog::Unsaved(Next::Open(_)))));
    click(&mut app, "不儲存");
    assert_eq!(app.state().layout, "我的版面 1");
    assert!(!config::layout_path("full").exists());

    // 重新命名不影響未存檔的修改；名稱不能用時留在對話框。
    click(&mut app, "F7");
    shot(&mut app, "custom");
    click(&mut app, "重新命名");
    for (bad, good) in [("a/b", false), ("full", false), ("直播用", true)] {
        app.state_mut().dialog = Some(Dialog::Rename { name: bad.into() });
        run(&mut app);
        click(&mut app, "改名");
        assert_eq!(app.state().dialog.is_none(), good, "{bad}");
        if bad == "full" {
            shot(&mut app, "error");
        }
    }
    assert!(app.state().is_dirty() && !config::layout_path("我的版面 1").exists());
    click(&mut app, "存檔");
    saved("直播用", "F7");

    // 從 overlay 選單切換版面後，回到設定視窗要跟上。
    Config { layout: "full".into(), ..Config::load() }.save().unwrap();
    app.event(egui::Event::WindowFocused(true));
    run(&mut app);
    assert_eq!(app.state().layout, "full");

    // 內建版面改過才能回復原狀。
    assert!(app.query_by_label("回復原始版面").is_none() && app.query_by_label("刪除").is_none());
    click(&mut app, "W");
    click(&mut app, "存檔");
    click(&mut app, "回復原始版面");
    shot(&mut app, "discard");
    click(&mut app, "取消");
    assert!(config::layout_path("full").exists());
    click(&mut app, "回復原始版面");
    click(&mut app, "回復");
    assert!(!config::layout_path("full").exists());
    current(&app, "W");
}

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod gamepad;
mod input;
mod resizer;

use gamepad::Pad;
use input::Event;
use overkey::{
    APP_NAME, EDITOR_TITLE, OVERLAY_TITLE, app_icon,
    config::{self, Config},
    device::AXES,
    keys::{self, PAD_CODES},
    layout,
    render::{self, AXIS_COUNT, Cell, Image, Rect, Sheet, State},
    wide,
};
use std::{cell::RefCell, ptr::null_mut, thread, time::Duration};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        Storage::FileSystem::*,
        System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::*},
        UI::{Accessibility::*, HiDpi::*, Shell::*, WindowsAndMessaging::*},
    },
    w,
};

const WM_TRAY: u32 = WM_APP;
const WM_RELEASE_ALL: u32 = WM_APP + 1;
const WM_RELOAD: u32 = WM_APP + 2;

/// `WM_COPYDATA` 的種類：內容是 UTF-8 的版面名稱。`obs/overkey-obs.lua` 用同一個值。
const COPY_LAYOUT: usize = 0x6F76_6B31;

const CMD_TOPMOST: usize = 1;
const CMD_SETTINGS: usize = 2;
const CMD_HIDDEN: usize = 3;
const CMD_EXIT: usize = 4;
const CMD_RESET_SIZE: usize = 5;
const CMD_LAYOUT: usize = 100;

const WHEEL_FLASH_MS: u32 = 120;

/// 滾輪計時器以按鍵代碼為編號，這個編號避開所有代碼。
const TIMER_REPRESENT: usize = 0x1_0000;
const REPRESENT_MS: u32 = 150;
/// 搖桿每秒可回報上千次，累積到這個間隔才重畫一次。
const TIMER_AXES: usize = 0x1_0001;
const AXES_MS: u32 = 15;
/// 通知可能比 XInput 的狀態早到，過一下再讀一次，才不會漏掉最後的放開。
const TIMER_XINPUT: usize = 0x1_0002;
const XINPUT_MS: u32 = 30;
/// 軸的變化小於這個幅度時畫面看不出來，不重畫。
const AXIS_STEP: f32 = 1.0 / 64.0;

/// 隱藏時放在所有螢幕之外；視窗仍然存在，OBS 照樣擷取得到。
const OFF_SCREEN: i32 = -32000;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// 會跑巢狀訊息迴圈的呼叫（選單、對話框）不能放在 `f` 裡。
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

struct App {
    hwnd: HWND,
    resizer: HWND,
    config: Config,
    keys: Vec<layout::Key>,
    sheet: Sheet,
    /// 目前按下的代碼。
    pressed: Vec<u16>,
    /// 各種搖桿最後回報的按鍵。
    pads: [u32; PAD_CODES.len()],
    /// 編號見 `render::axis`。
    axes: [f32; AXIS_COUNT],
    /// 已經改變、還沒重畫的軸。
    stale_axes: [bool; AXIS_COUNT],
    frame: Frame,
}

/// 交給視窗管理員合成的畫面。
struct Frame {
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    pixels: *mut u32,
    width: usize,
    height: usize,
}

impl Frame {
    fn new(image: &Image) -> Self {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let (bitmap, pixels) = render::dib(image.width as i32, image.height as i32);
            let old_bitmap = SelectObject(dc, bitmap);
            let mut frame = Self { dc, bitmap, old_bitmap, pixels, width: image.width, height: image.height };
            frame.pixels().copy_from_slice(&image.pixels);
            frame
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // GDI 可能還沒讀完上一次的內容。
        unsafe { GdiFlush() };
        unsafe { std::slice::from_raw_parts_mut(self.pixels, self.width * self.height) }
    }

    fn present(&self, hwnd: HWND, dirty: Option<Rect>) {
        let size = SIZE { cx: self.width as i32, cy: self.height as i32 };
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dirty = dirty.map(|r| RECT {
            left: r.x as i32,
            top: r.y as i32,
            right: (r.x + r.w) as i32,
            bottom: (r.y + r.h) as i32,
        });
        unsafe {
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                psize: &size,
                hdcSrc: self.dc,
                pptSrc: &origin,
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: dirty.as_ref().map_or(std::ptr::null(), |r| r),
                ..std::mem::zeroed()
            };
            UpdateLayeredWindowIndirect(hwnd, &info);
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_bitmap);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

impl App {
    fn new(hwnd: HWND, resizer: HWND, config: Config) -> Self {
        let keys = config.keys();
        let sheet = render::draw(&keys, &config.look, config.key_size, config::KEY_SIZE);
        let frame = Frame::new(&sheet.idle);
        Self {
            hwnd,
            resizer,
            config,
            keys,
            sheet,
            pressed: Vec::new(),
            pads: [0; PAD_CODES.len()],
            axes: [0.0; AXIS_COUNT],
            stale_axes: [false; AXIS_COUNT],
            frame,
        }
    }

    /// 套用目前的設定；啟動、選單操作與設定檔變更都走這裡。
    fn apply(&mut self) {
        self.keys = self.config.keys();
        self.redraw();
        let codes = || self.keys.iter().filter_map(|k| k.code);
        input::listen(self.hwnd, codes().any(keys::is_mouse), codes().any(|c| PAD_CODES.contains(&c)));
        self.place();
    }

    /// 重新繪製整張圖，保留目前按著的鍵。
    fn redraw(&mut self) {
        self.sheet = render::draw(&self.keys, &self.config.look, self.config.key_size, config::KEY_SIZE);
        self.frame = Frame::new(&self.sheet.idle);
        let state = State { is_down: &|c| self.pressed.contains(&c), axis: &|a| self.axes[a] };
        for cell in &self.sheet.cells {
            self.sheet.paint(self.frame.pixels(), cell, cell.whole(), &state);
        }
        self.frame.present(self.hwnd, None);
        // 尺寸改變時，OBS 要收到下一張畫面才會換成新尺寸。
        unsafe { SetTimer(self.hwnd, TIMER_REPRESENT, REPRESENT_MS, None) };
    }

    fn size(&self) -> (i32, i32) {
        (self.frame.width as i32, self.frame.height as i32)
    }

    fn place(&mut self) {
        let (w, h) = self.size();
        // 螢幕拔掉或解析度變更後，記住的位置可能已經看不到。
        let visible = self.config.position.filter(|&(x, y)| unsafe {
            let rect = RECT { left: x, top: y, right: x + w, bottom: y + h };
            !MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_null()
        });
        let (x, y) = visible.unwrap_or_else(|| unsafe {
            ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2)
        });
        self.config.position = Some((x, y));
        let (x, y) = if self.config.hidden { (OFF_SCREEN, OFF_SCREEN) } else { (x, y) };
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let through = WS_EX_TRANSPARENT as isize;
            let style = if self.config.topmost { style | through } else { style & !through };
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style);
            let layer = if self.config.topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
            SetWindowPos(self.hwnd, layer, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        // 固定在最上層時滑鼠會穿透，拉不到節點。
        if self.config.hidden || self.config.topmost {
            resizer::hide(self.resizer);
        } else if resizer::is_visible(self.resizer) {
            resizer::show(self.resizer, self.hwnd);
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Down(code) => self.set(code, true),
            Event::Up(code) => self.set(code, false),
            Event::Pulse(code) => {
                self.set(code, true);
                unsafe { SetTimer(self.hwnd, code as usize, WHEEL_FLASH_MS, None) };
            }
            Event::Pad(kind, pad) => {
                self.set_pad(kind, pad);
                if kind == gamepad::XBOX {
                    unsafe { SetTimer(self.hwnd, TIMER_XINPUT, XINPUT_MS, None) };
                }
            }
        }
    }

    fn set(&mut self, code: u16, down: bool) {
        // 按住時鍵盤會重複送出按下事件，狀態沒變就不重畫。
        if self.pressed.contains(&code) == down {
            return;
        }
        if down {
            self.pressed.push(code);
        } else {
            self.pressed.retain(|&c| c != code);
        }
        self.repaint(|cell| cell.changed_by_code(code));
    }

    fn set_pad(&mut self, kind: usize, pad: Pad) {
        let changed = self.pads[kind] ^ pad.buttons;
        self.pads[kind] = pad.buttons;
        for bit in (0..u32::BITS).filter(|bit| changed & 1 << bit != 0) {
            self.set(PAD_CODES[kind] + bit as u16, pad.buttons & 1 << bit != 0);
        }
        let waiting = self.stale_axes.contains(&true);
        for (i, value) in pad.axes.into_iter().enumerate() {
            let axis = render::axis(kind, i);
            // 回到靜止或推到底時一定要更新，不受最小幅度限制。
            let settled = value != self.axes[axis] && (value == 0.0 || value.abs() == 1.0);
            if settled || (value - self.axes[axis]).abs() >= AXIS_STEP {
                self.axes[axis] = value;
                self.stale_axes[axis] = true;
            }
        }
        if !waiting && self.stale_axes.contains(&true) {
            unsafe { SetTimer(self.hwnd, TIMER_AXES, AXES_MS, None) };
        }
    }

    fn repaint_axes(&mut self) {
        let stale = std::mem::take(&mut self.stale_axes);
        for kind in 0..PAD_CODES.len() {
            // 同一支搖桿的軸一起重畫，只送出一次。
            let axes = (0..AXES).map(|i| render::axis(kind, i)).filter(|&a| stale[a]);
            let changed: Vec<usize> = axes.collect();
            if !changed.is_empty() {
                self.repaint(|cell| changed.iter().filter_map(|&a| cell.changed_by_axis(a)).reduce(Rect::union));
            }
        }
    }

    fn repaint(&mut self, changed: impl Fn(&Cell) -> Option<Rect>) {
        let state = State { is_down: &|c| self.pressed.contains(&c), axis: &|a| self.axes[a] };
        for cell in &self.sheet.cells {
            if let Some(area) = changed(cell) {
                let area = self.sheet.paint(self.frame.pixels(), cell, area, &state);
                self.frame.present(self.hwnd, Some(area));
            }
        }
    }

    fn release_all(&mut self) {
        for code in self.pressed.clone() {
            self.set(code, false);
        }
        for kind in 0..PAD_CODES.len() {
            self.set_pad(kind, Pad::default());
        }
    }

    /// 回傳 false 表示設定寫不進去。
    fn change(&mut self, edit: impl FnOnce(&mut Config)) -> bool {
        edit(&mut self.config);
        self.apply();
        self.config.save().is_ok()
    }
}

fn main() {
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, wide(format!("Local\\{OVERLAY_TITLE}")).as_ptr());
        if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            if let Some(layout) = std::env::args().nth(1) {
                request_layout(&layout);
            }
            return;
        }
        // 固定像素大小，OBS 裡的來源才不會因為螢幕縮放而變大變小。
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let instance = GetModuleHandleW(std::ptr::null());
        let icon = app_icon(SM_CXSMICON);
        let title = wide(OVERLAY_TITLE);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: title.as_ptr(),
            lpfnWndProc: Some(wndproc),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icon,
            ..std::mem::zeroed()
        };
        RegisterClassW(&class);
        // NOACTIVATE 讓它不搶焦點、不出現在工作列；不能用 TOOLWINDOW，OBS 的視窗清單會略過。
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE,
            title.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0, 0, 0, 0,
            null_mut(), null_mut(), instance, std::ptr::null(),
        );
        assert!(!hwnd.is_null(), "無法建立視窗");

        let mut app = App::new(hwnd, resizer::create(hwnd, instance), Config::load());
        app.apply();
        if !config::path().exists() {
            // 寫不進去時仍可使用，等使用者改設定時再提示。
            let _ = app.config.save();
        }
        APP.set(Some(app));

        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        tray(hwnd, icon, NIM_ADD);
        // 鎖定畫面與 UAC 會切換桌面，期間放開的按鍵收不到通知。
        SetWinEventHook(
            EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH,
            null_mut(), Some(on_desktop_switch), 0, 0, WINEVENT_OUTOFCONTEXT,
        );
        watch_config(hwnd);

        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
        tray(hwnd, icon, NIM_DELETE);
    }
}

/// 請執行中的 overkey 切換版面；`overkey.exe 版面名稱` 與 OBS 腳本都走這裡。
fn request_layout(layout: &str) {
    let data = COPYDATASTRUCT { dwData: COPY_LAYOUT, cbData: layout.len() as u32, lpData: layout.as_ptr() as _ };
    let title = wide(OVERLAY_TITLE);
    unsafe {
        let hwnd = FindWindowW(title.as_ptr(), title.as_ptr());
        SendMessageTimeoutW(hwnd, WM_COPYDATA, 0, &raw const data as LPARAM, SMTO_ABORTIFHUNG, 1000, null_mut());
    }
}

thread_local! {
    static TASKBAR_CREATED: std::cell::Cell<u32> = const { std::cell::Cell::new(u32::MAX) };
}

unsafe extern "system" fn on_desktop_switch(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    if let Some(hwnd) = with_app(|app| app.hwnd) {
        unsafe { PostMessageW(hwnd, WM_RELEASE_ALL, 0, 0) };
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_INPUT => {
                input::read(lparam, |event| _ = with_app(|app| app.handle(event)));
                // 前景輸入需要 DefWindowProc 收尾。
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            WM_INPUT_DEVICE_CHANGE => {
                let arrived = wparam as u32 == GIDC_ARRIVAL;
                if let Some(kind) = gamepad::device_changed(lparam as HANDLE, arrived) {
                    with_app(|app| app.set_pad(kind, Pad::default()));
                }
                0
            }
            WM_TIMER => {
                KillTimer(hwnd, wparam);
                with_app(|app| match wparam {
                    TIMER_REPRESENT => app.frame.present(app.hwnd, None),
                    TIMER_AXES => app.repaint_axes(),
                    TIMER_XINPUT => app.set_pad(gamepad::XBOX, gamepad::read_xinput()),
                    code => app.set(code as u16, false),
                });
                0
            }
            WM_COPYDATA => {
                let data = &*(lparam as *const COPYDATASTRUCT);
                if data.dwData != COPY_LAYOUT || data.lpData.is_null() {
                    return 0;
                }
                let bytes = std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize);
                let wanted = String::from_utf8_lossy(bytes);
                // 對方可能還留著已刪除的版面；認不得就維持原樣。
                let found = config::layouts().into_iter().find(|(id, name)| *id == wanted || *name == wanted);
                if let Some((id, _)) = found {
                    with_app(|app| app.config.layout == id || app.change(|c| c.layout = id));
                }
                1
            }
            WM_RELEASE_ALL => {
                with_app(App::release_all);
                0
            }
            WM_RELOAD => {
                with_app(|app| {
                    let config = Config::load();
                    // 自己存檔也會觸發通知，內容沒變就不重畫。
                    if config != app.config || config.keys() != app.keys {
                        app.config = config;
                        app.apply();
                    }
                });
                0
            }
            // 整個視窗都是拖曳把手。
            WM_NCHITTEST => HTCAPTION as LRESULT,
            WM_NCLBUTTONDBLCLK => 0,
            WM_NCMOUSEMOVE => {
                with_app(|app| {
                    if !resizer::is_visible(app.resizer) {
                        resizer::show(app.resizer, app.hwnd);
                    }
                });
                0
            }
            // 系統拖曳期間沒有經過 `place`，外框自己跟上。
            WM_MOVE => {
                with_app(|app| {
                    if resizer::is_visible(app.resizer) {
                        resizer::show(app.resizer, app.hwnd);
                    }
                });
                0
            }
            // 螢幕增減時，位置可能已經看不到。
            WM_DISPLAYCHANGE => {
                with_app(App::place);
                0
            }
            WM_EXITSIZEMOVE => {
                let mut rect: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut rect);
                let saved = with_app(|app| {
                    app.config.position = Some((rect.left, rect.top));
                    app.place();
                    app.config.save().is_ok()
                });
                warn_if_unsaved(saved);
                0
            }
            WM_NCRBUTTONUP => {
                show_menu(hwnd);
                0
            }
            WM_TRAY => {
                if matches!(lparam as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
                    show_menu(hwnd);
                }
                0
            }
            WM_DESTROY => {
                // 有未存檔的修改時，由設定視窗自己詢問。
                let editor = FindWindowW(std::ptr::null(), wide(EDITOR_TITLE).as_ptr());
                if !editor.is_null() {
                    // 讓它能把詢問視窗帶到前面。
                    let mut process = 0;
                    GetWindowThreadProcessId(editor, &mut process);
                    AllowSetForegroundWindow(process);
                    PostMessageW(editor, WM_CLOSE, 0, 0);
                }
                PostQuitMessage(0);
                0
            }
            _ if message == TASKBAR_CREATED.get() => {
                tray(hwnd, GetClassLongPtrW(hwnd, GCLP_HICON) as HICON, NIM_ADD);
                0
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

fn show_menu(hwnd: HWND) {
    let Some(current) = with_app(|app| app.config.clone()) else { return };
    let layouts = config::layouts();
    let command = unsafe {
        let item = |menu, id, text: &str, checked| {
            let flags = if checked { MF_CHECKED } else { 0 };
            AppendMenuW(menu, flags, id, wide(text).as_ptr());
        };
        let choices = CreatePopupMenu();
        for (i, (id, name)) in layouts.iter().enumerate() {
            item(choices, CMD_LAYOUT + i, name, *id == current.layout);
        }
        let display = CreatePopupMenu();
        item(display, CMD_RESET_SIZE, "回復原本大小", false);
        if current.key_size == Config::default().key_size {
            EnableMenuItem(display, CMD_RESET_SIZE as u32, MF_GRAYED);
        }
        item(display, CMD_TOPMOST, "固定在最上層", current.topmost);
        item(display, CMD_HIDDEN, "隱藏", current.hidden);
        let menu = CreatePopupMenu();
        item(menu, CMD_SETTINGS, "設定", false);
        AppendMenuW(menu, MF_POPUP, display as usize, w!("顯示"));
        AppendMenuW(menu, MF_POPUP, choices as usize, w!("版面選擇"));
        item(menu, CMD_EXIT, "結束", false);

        let mut cursor = POINT { x: 0, y: 0 };
        GetCursorPos(&mut cursor);
        // 不先成為前景視窗，點選單外面時選單不會關閉。
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, cursor.x, cursor.y, 0, hwnd, std::ptr::null());
        DestroyMenu(menu);
        command as usize
    };

    let change = |edit: &dyn Fn(&mut Config)| warn_if_unsaved(with_app(|app| app.change(edit)));
    match command {
        CMD_RESET_SIZE => change(&|c| c.key_size = Config::default().key_size),
        CMD_TOPMOST => change(&|c| c.topmost = !c.topmost),
        CMD_HIDDEN => change(&|c| c.hidden = !c.hidden),
        CMD_SETTINGS => unsafe {
            // 找不到檔案時由系統顯示錯誤訊息。
            let editor = wide(config::dir().join("overkey-editor.exe"));
            ShellExecuteW(hwnd, std::ptr::null(), editor.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        },
        CMD_EXIT => unsafe { _ = DestroyWindow(hwnd) },
        n if n >= CMD_LAYOUT => change(&|c| c.layout = layouts[n - CMD_LAYOUT].0.clone()),
        _ => {}
    }
}

fn warn_if_unsaved(saved: Option<bool>) {
    if saved == Some(false) {
        unsafe {
            MessageBoxW(
                null_mut(),
                w!("設定無法儲存。請把 overkey.exe 移到可以寫入的資料夾。"),
                w!("Overkey"),
                MB_ICONWARNING,
            );
        }
    }
}

/// 等待 exe 所在資料夾的變更，讓編輯設定檔或版面時立即看到結果。
fn watch_config(hwnd: HWND) {
    let hwnd = hwnd as usize;
    let path = wide(config::dir());
    let watch = move || unsafe {
        let changes = FindFirstChangeNotificationW(
            path.as_ptr(), 1, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
        );
        if changes == INVALID_HANDLE_VALUE {
            return;
        }
        while WaitForSingleObject(changes, INFINITE) == WAIT_OBJECT_0 {
            // 編輯器存檔會連續觸發數次，等它寫完。
            thread::sleep(Duration::from_millis(100));
            if FindNextChangeNotification(changes) == 0 {
                return;
            }
            PostMessageW(hwnd as HWND, WM_RELOAD, 0, 0);
        }
    };
    // 監看失敗只是少了即時更新，不影響使用。
    let _ = thread::Builder::new().stack_size(64 * 1024).spawn(watch);
}

fn tray(hwnd: HWND, icon: HICON, action: NOTIFY_ICON_MESSAGE) {
    unsafe {
        let mut data: NOTIFYICONDATAW = std::mem::zeroed();
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = icon;
        for (to, from) in data.szTip.iter_mut().zip(wide(APP_NAME)) {
            *to = from;
        }
        Shell_NotifyIconW(action, &data);
    }
}

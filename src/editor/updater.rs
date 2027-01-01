//! 檢查更新、新版本橫幅與「關於」頁，規則與用詞照 zoo-release 的 docs/UPDATE.md 與 docs/UI.md。
//! 網路工作在背景執行緒，結果經由 channel 在 `poll` 收回。

use crate::{
    install, modal, name_widget,
    net::{self, Result},
    primary_button,
    projects::{self, Cache},
};
use eframe::egui::{self, Align, Layout, RichText, Sense, vec2};
use overkey::{OVERLAY_TITLE, config, wide};
use std::{
    collections::HashMap,
    fs,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Threading::{CREATE_NO_WINDOW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    },
    UI::{
        Shell::ShellExecuteW,
        WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW, SW_SHOWNORMAL, WM_CLOSE},
    },
};
use zoo_update::{Availability, Manifest, UpdateState, Version, current_platform, keys, manifest_url, release_page_url};

const REPOSITORY: &str = "zoosewu/overkey";
/// 更新後重新開啟時帶的參數：先等上一個設定視窗結束。
pub const UPDATED: &str = "--updated";
/// 自動檢查失敗後隔多久再試。
const RETRY: Duration = Duration::from_secs(10 * 60);
const MARGIN: f32 = 16.0;

enum Event {
    /// 還沒有任何 Release 時是 `Ok(None)`。
    Checked { manual: bool, result: Result<Option<Manifest>> },
    Progress(f32),
    /// 已經解壓在 exe 旁邊的版本；取消時是 `Ok(None)`。
    Downloaded(std::result::Result<Option<Version>, String>),
    /// 這個平台沒有檔案，只能開啟 Release 頁面。
    NoDownload,
    Projects,
}

enum Phase {
    Idle,
    Downloading(f32),
    Ready(Version),
    Failed(String),
}

/// 按下之後要由設定視窗處理的事。
#[derive(Clone, Copy, PartialEq)]
pub enum Request {
    Restart,
}

pub struct Updater {
    pub about: bool,
    state: UpdateState,
    phase: Phase,
    checking: bool,
    check_failed: bool,
    /// 按了「稍後」，這次執行期間不再提示。
    dismissed: bool,
    next_check: Instant,
    cancel: Arc<AtomicBool>,
    loading_projects: bool,
    projects: Vec<projects::Project>,
    covers: HashMap<String, egui::TextureHandle>,
    sender: Sender<Event>,
    receiver: Receiver<Event>,
}

fn state_path() -> PathBuf {
    config::dir().join("update.json")
}

fn cache() -> Cache {
    Cache::new(config::dir().join("cache"))
}

fn current_version() -> Version {
    // 測試版（0.7.0-test.1）當成 0.7.0。
    let text = env!("CARGO_PKG_VERSION");
    Version::parse(text.split('-').next().unwrap_or(text)).unwrap_or(Version::new(0, 0, 0))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn open(url: &str) {
    let url = wide(url);
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), std::ptr::null(), url.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
    };
}

fn fetch_manifest() -> Result<Option<Manifest>> {
    let Some(body) = net::get(&manifest_url(REPOSITORY))? else { return Ok(None) };
    Ok(Some(Manifest::parse(&String::from_utf8(body)?).map_err(|e| format!("{e:?}"))?))
}

/// 下載、驗證並解壓到 exe 旁邊。
fn download(progress: impl FnMut(f32) -> bool) -> Event {
    const NETWORK: &str = "無法連線";
    let fail = |reason: &str| Event::Downloaded(Err(reason.to_owned()));
    let Ok(Some(manifest)) = fetch_manifest() else { return fail(NETWORK) };
    let Some(version) = manifest.version().filter(|&v| v > current_version()) else { return Event::Downloaded(Ok(None)) };
    let Some(asset) = manifest.asset(current_platform()) else { return Event::NoDownload };
    if asset.check_url(REPOSITORY).is_err() {
        return fail("下載網址不正確");
    }
    let data = match net::download(&asset.url, progress) {
        Ok(Some(data)) => data,
        Ok(None) => return Event::Downloaded(Ok(None)),
        Err(_) => return fail(NETWORK),
    };
    if asset.verify(&data, keys::ALL).is_err() {
        return fail("簽章驗證失敗");
    }
    match install::stage(&config::dir(), data) {
        Ok(()) => Event::Downloaded(Ok(Some(version))),
        Err(error) => fail(&error.to_string()),
    }
}

impl Updater {
    pub fn new() -> Self {
        let (sender, receiver) = channel();
        Self {
            about: false,
            state: fs::read(state_path()).ok().and_then(|json| serde_json::from_slice(&json).ok()).unwrap_or_default(),
            phase: Phase::Idle,
            checking: false,
            check_failed: false,
            dismissed: false,
            next_check: Instant::now(),
            cancel: Arc::default(),
            loading_projects: false,
            projects: cache().projects(),
            covers: HashMap::new(),
            sender,
            receiver,
        }
    }

    fn save(&self) {
        // 寫不進去只會再檢查一次。
        let _ = serde_json::to_vec_pretty(&self.state).map(|json| fs::write(state_path(), json));
    }

    fn spawn(&self, ctx: &egui::Context, work: impl FnOnce(&dyn Fn(Event)) + Send + 'static) {
        let (sender, ctx) = (self.sender.clone(), ctx.clone());
        std::thread::spawn(move || {
            work(&|event| {
                let _ = sender.send(event);
                ctx.request_repaint();
            });
        });
    }

    /// 收回背景工作的結果，時候到了就自動檢查。
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.receiver.try_recv() {
            self.handle(ctx, event);
        }
        if self.state.check_due(now()) && !self.checking {
            let wait = self.next_check.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.check(ctx, false);
            } else {
                ctx.request_repaint_after(wait);
            }
        } else if self.state.auto_check {
            // 視窗一直開著時，每小時醒來看一次。
            ctx.request_repaint_after(Duration::from_secs(60 * 60));
        }
        if self.about {
            self.update_projects(ctx);
        }
    }

    fn check(&mut self, ctx: &egui::Context, manual: bool) {
        self.checking = true;
        self.check_failed = false;
        self.next_check = Instant::now() + RETRY;
        self.spawn(ctx, move |send| send(Event::Checked { manual, result: fetch_manifest() }));
    }

    fn update_projects(&mut self, ctx: &egui::Context) {
        if self.loading_projects || !cache().needs_update() {
            return;
        }
        self.loading_projects = true;
        self.spawn(ctx, |send| {
            let _ = cache().update(|url| net::get(url)?.ok_or_else(|| "找不到檔案".into()));
            send(Event::Projects);
        });
    }

    fn handle(&mut self, ctx: &egui::Context, event: Event) {
        match event {
            Event::Checked { manual, result } => {
                self.checking = false;
                match result {
                    Ok(manifest) => {
                        self.check_failed = false;
                        // 沒有 Release 等於沒有新版。
                        self.state.record_check(now(), &manifest.unwrap_or_default());
                        self.save();
                        if !manual {
                            self.update_projects(ctx);
                        }
                    }
                    // 自動檢查失敗時不顯示，之後再試。
                    Err(_) => self.check_failed = manual,
                }
            }
            Event::Progress(progress) => {
                if let Phase::Downloading(shown) = &mut self.phase {
                    *shown = progress;
                }
            }
            Event::Downloaded(Ok(Some(version))) => self.phase = Phase::Ready(version),
            Event::Downloaded(Ok(None)) => self.phase = Phase::Idle,
            Event::Downloaded(Err(reason)) => self.phase = Phase::Failed(reason),
            Event::NoDownload => {
                self.phase = Phase::Idle;
                self.open_release();
            }
            // 失敗時這次執行期間不再重試，`loading_projects` 維持 true。
            Event::Projects => {
                self.projects = cache().projects();
                self.loading_projects = cache().needs_update();
            }
        }
    }

    fn open_release(&self) {
        open(&release_page_url(REPOSITORY, self.state.latest_version()));
    }

    fn start_download(&mut self, ctx: &egui::Context) {
        self.phase = Phase::Downloading(0.0);
        self.cancel = Arc::default();
        let cancel = self.cancel.clone();
        self.spawn(ctx, move |send| {
            let mut shown = 0.0;
            send(download(|progress| {
                if progress - shown >= 0.01 {
                    shown = progress;
                    send(Event::Progress(progress));
                }
                !cancel.load(Ordering::Relaxed)
            }));
        });
    }

    /// 結束時把下載好的版本換上，下次開啟就是新版。
    pub fn finish(&self) {
        if matches!(self.phase, Phase::Ready(_)) {
            let _ = install::install(&config::dir());
        }
    }

    /// 換上新版，重新開啟 overlay 與設定視窗。成功後這個程式必須立刻結束。
    pub fn restart(&mut self) -> bool {
        let folder = config::dir();
        let result = install::install(&folder).and_then(|()| {
            if close_overlay() {
                Command::new(folder.join("overkey.exe")).spawn()?;
            }
            Command::new(folder.join("overkey-editor.exe")).arg(UPDATED).creation_flags(CREATE_NO_WINDOW).spawn()?;
            Ok(())
        });
        self.phase = match result {
            Ok(()) => Phase::Idle,
            Err(error) => Phase::Failed(error.to_string()),
        };
        matches!(self.phase, Phase::Idle)
    }

    /// 一行狀態與按鈕：橫幅與「關於」頁共用。由右往左排按鈕。
    fn progress(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        let mut request = None;
        ui.horizontal_wrapped(|ui| match &self.phase {
            Phase::Idle => {}
            &Phase::Downloading(progress) => {
                let version = self.state.latest_version().map(|v| format!(" v{v}")).unwrap_or_default();
                ui.label(format!("正在下載{version}"));
                ui.add(egui::ProgressBar::new(progress).desired_width(180.0).show_percentage());
                if ui.button("取消").clicked() {
                    self.cancel.store(true, Ordering::Relaxed);
                }
            }
            Phase::Ready(version) => {
                ui.label(format!("v{version} 已下載，重新啟動後完成更新"));
                if primary_button(ui, "立即重新啟動").clicked() {
                    request = Some(Request::Restart);
                }
            }
            Phase::Failed(reason) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("更新失敗：{reason}"));
                if ui.button("手動下載").clicked() {
                    self.open_release();
                }
                if later_button(ui).clicked() {
                    self.phase = Phase::Idle;
                    self.dismissed = true;
                }
            }
        });
        request
    }

    /// 浮在 `area` 右下角，不擋其他操作。
    pub fn banner(&mut self, ui: &egui::Ui, area: egui::Rect) -> Option<Request> {
        let idle = matches!(self.phase, Phase::Idle);
        let offered = !self.dismissed && self.state.should_show_banner(current_version());
        // 「關於」頁開著時由它顯示進度。
        if self.about || (idle && !offered) {
            return None;
        }
        let version = self.state.latest_version()?;
        egui::Area::new(egui::Id::unique("update"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(area.right_bottom() - vec2(MARGIN, MARGIN))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).inner_margin(10.0).show(ui, |ui| {
                    ui.set_max_width(area.width() - MARGIN * 4.0);
                    if !idle {
                        return self.progress(ui);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("有新版本 v{version}"));
                        if ui.button("版本說明").clicked() {
                            self.open_release();
                        }
                        if ui.button("略過此版本").clicked() {
                            self.state.skip(version);
                            self.save();
                        }
                        if primary_button(ui, "更新").clicked() {
                            self.start_download(ui.ctx());
                        }
                        if later_button(ui).clicked() {
                            self.dismissed = true;
                        }
                    });
                    None
                })
                .inner
            })
            .inner
    }

    pub fn about_page(&mut self, ctx: &egui::Context) -> Option<Request> {
        if !self.about {
            return None;
        }
        let response = modal(ctx, "about").show(ctx, |ui| {
            ui.set_width(640.0);
            ui.horizontal(|ui| {
                ui.heading("Overkey");
                ui.label(concat!("v", env!("CARGO_PKG_VERSION")));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("關閉").clicked() {
                        self.about = false;
                    }
                    if ui.add_enabled(!self.checking, egui::Button::new("檢查更新")).clicked() {
                        self.check(ui.ctx(), true);
                    }
                });
            });
            ui.label("給 OBS 用的鍵盤、滑鼠、搖桿 overlay");
            ui.add_space(8.0);
            let request = self.status(ui);
            if ui.checkbox(&mut self.state.auto_check, "自動檢查更新").changed() {
                self.save();
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let page = format!("https://github.com/{REPOSITORY}");
                for (name, url) in [
                    ("版本說明", format!("{page}/releases")),
                    ("原始碼", page.clone()),
                    ("回報問題", format!("{page}/issues")),
                    ("授權 AGPL-3.0", format!("{page}/blob/main/LICENSE")),
                ] {
                    if ui.link(name).clicked() {
                        open(&url);
                    }
                }
            });
            self.other_projects(ui);
            request
        });
        self.about &= !response.should_close();
        response.inner
    }

    fn status(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        if !matches!(self.phase, Phase::Idle) {
            return self.progress(ui);
        }
        ui.horizontal(|ui| {
            if self.checking {
                ui.label("檢查中…");
            } else if self.check_failed {
                ui.label("無法檢查更新");
                if ui.button("重試").clicked() {
                    self.check(ui.ctx(), true);
                }
            } else if let Availability::Patch(version) | Availability::Feature(version) =
                self.state.availability(current_version())
            {
                ui.label(format!("有新版本 v{version}"));
                if ui.button("版本說明").clicked() {
                    self.open_release();
                }
                if primary_button(ui, "更新").clicked() {
                    self.start_download(ui.ctx());
                }
            } else if let Some(time) = self.state.last_check.and_then(describe_time) {
                ui.label(format!("已是最新版（上次檢查：{time}）"));
            } else {
                ui.label("還沒檢查過更新");
            }
        });
        None
    }

    fn other_projects(&mut self, ui: &mut egui::Ui) {
        const COVER: egui::Vec2 = vec2(96.0, 60.0);
        const GAP: f32 = 16.0;
        if self.projects.is_empty() {
            return;
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("作者的其他專案");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.link("查看全部").clicked() {
                    open(projects::ALL_URL);
                }
            });
        });
        // 矮視窗裡只有清單捲動，上面的更新按鈕一直看得到。
        let height = (ui.ctx().content_rect().height() - 320.0).max(120.0);
        egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| {
            let width = (ui.available_width() - GAP) / 2.0;
            for row in self.projects.chunks(2) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for project in row {
                        ui.allocate_ui_with_layout(vec2(width, COVER.y), Layout::left_to_right(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
                            // 圖還沒載入時先留位置。
                            let (rect, cover) = ui.allocate_exact_size(COVER, Sense::click());
                            name_widget(&cover, egui::Role::Image, &format!("{} 的封面", project.name));
                            ui.painter().rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
                            if let Some(texture) = project.cover.as_ref().and_then(|url| load_cover(ui.ctx(), &mut self.covers, url)) {
                                egui::Image::new((texture.id(), COVER)).corner_radius(4.0).paint_at(ui, rect);
                            }
                            ui.vertical(|ui| {
                                ui.set_width(width - COVER.x - 8.0);
                                let name = ui.link(RichText::new(&project.name).strong());
                                if name.clicked() || cover.clicked() {
                                    open(&project.repo);
                                }
                                ui.add(egui::Label::new(&project.tagline).wrap());
                                ui.weak(&project.platforms);
                            });
                        });
                    }
                });
                ui.add_space(4.0);
            }
        });
    }
}

fn load_cover<'a>(
    ctx: &egui::Context,
    covers: &'a mut HashMap<String, egui::TextureHandle>,
    url: &str,
) -> Option<&'a egui::TextureHandle> {
    if !covers.contains_key(url) {
        let image = cache().cover(url)?;
        let size = [image.width() as usize, image.height() as usize];
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
        covers.insert(url.to_owned(), ctx.load_texture(url, pixels, egui::TextureOptions::LINEAR));
    }
    covers.get(url)
}

fn later_button(ui: &mut egui::Ui) -> egui::Response {
    let response = ui.button("✕").on_hover_text("稍後");
    name_widget(&response, egui::Role::Button, "稍後");
    response
}

/// 請 overlay 結束並等它離開。回傳它原本有沒有在執行。
fn close_overlay() -> bool {
    let title = wide(OVERLAY_TITLE);
    unsafe {
        let window = FindWindowW(title.as_ptr(), title.as_ptr());
        if window.is_null() {
            return false;
        }
        let mut id = 0;
        GetWindowThreadProcessId(window, &mut id);
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
        PostMessageW(window, WM_CLOSE, 0, 0);
        if !process.is_null() {
            WaitForSingleObject(process, 5000);
            CloseHandle(process);
        }
        true
    }
}

/// 「今天 14:31」「昨天 09:05」或「2026-12-30 14:31」。
fn describe_time(unix: u64) -> Option<String> {
    let then = local_time(unix)?;
    let same_day = |t: &SYSTEMTIME| (t.wYear, t.wMonth, t.wDay) == (then.wYear, then.wMonth, then.wDay);
    let mut today: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut today) };
    let day = if same_day(&today) {
        "今天".to_owned()
    } else if local_time(now() - 24 * 60 * 60).is_some_and(|t| same_day(&t)) {
        "昨天".to_owned()
    } else {
        format!("{}-{:02}-{:02}", then.wYear, then.wMonth, then.wDay)
    };
    Some(format!("{day} {:02}:{:02}", then.wHour, then.wMinute))
}

fn local_time(unix: u64) -> Option<SYSTEMTIME> {
    // FILETIME 從 1601 年起算，單位是 100 奈秒。
    let ticks = unix.checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
    let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    unsafe {
        let (mut utc, mut local): (SYSTEMTIME, SYSTEMTIME) = std::mem::zeroed();
        let converted = FileTimeToSystemTime(&file_time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0;
        converted.then_some(local)
    }
}

#[cfg(test)]
impl Updater {
    /// 假裝檢查到這個版本。
    pub fn pretend(&mut self, ctx: &egui::Context, version: &str) {
        let manifest = Manifest { version: version.into(), ..Default::default() };
        self.handle(ctx, Event::Checked { manual: true, result: Ok(Some(manifest)) });
    }

    pub fn pretend_download(&mut self, ctx: &egui::Context, result: std::result::Result<f32, &str>) {
        match result {
            Ok(progress) if progress < 1.0 => self.phase = Phase::Downloading(progress),
            Ok(_) => self.handle(ctx, Event::Downloaded(Ok(self.state.latest_version()))),
            Err(reason) => self.handle(ctx, Event::Downloaded(Err(reason.into()))),
        }
    }

    pub fn pretend_offline(&mut self, ctx: &egui::Context, manual: bool) {
        self.handle(ctx, Event::Checked { manual, result: Err("離線".into()) });
    }

    pub fn load_projects(&mut self, fetch: impl Fn(&str) -> Result<Vec<u8>>) {
        cache().update(fetch).unwrap();
        self.projects = cache().projects();
    }

    pub fn forget() {
        let _ = fs::remove_file(state_path());
        let _ = fs::remove_dir_all(config::dir().join("cache"));
    }
}

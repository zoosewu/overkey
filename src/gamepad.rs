//! 搖桿的辨識與報告解讀。
//!
//! PS5 與 Switch Pro 直接解讀 HID 報告，格式對照 SDL 的 hidapi 驅動。Xbox 搖桿的 HID 報告
//! 把兩個扳機混成一個軸，所以只把它當成「有變化」的通知，再向 XInput 讀取完整狀態。

use overkey::{
    device::AXES,
    keys::pad,
    wide,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    mem::transmute,
    ptr::null_mut,
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        UI::Input::*,
    },
    w,
};

/// 與 `keys::PAD_CODES` 的順序相同。
pub const XBOX: usize = 0;
const PS5: usize = 1;
const SWITCH_PRO: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pad {
    /// 第 n 個位元對應 `keys::pad` 的代碼 n。
    pub buttons: u32,
    /// 左右搖桿的 x、y（-1 到 1，向下為正），再來是左右扳機（0 到 1）。
    pub axes: [f32; AXES],
}

impl Pad {
    fn press(&mut self, code: u16, down: bool) {
        self.buttons |= u32::from(down) << code;
    }

    /// `bits` 的每一項是（位元遮罩, 代碼）。
    fn press_bits(&mut self, value: u8, bits: &[(u8, u16)]) {
        bits.iter().for_each(|&(mask, code)| self.press(code, value & mask != 0));
    }

    /// 十字鍵的八個方向從上方起順時針編號，其他值是放開。
    fn press_hat(&mut self, hat: u8) {
        self.press(pad::UP, matches!(hat, 7 | 0 | 1));
        self.press(pad::RIGHT, matches!(hat, 1..=3));
        self.press(pad::DOWN, matches!(hat, 3..=5));
        self.press(pad::LEFT, matches!(hat, 5..=7));
    }

    fn merge(self, other: Self) -> Self {
        let stronger = |i: usize| {
            let (a, b) = (self.axes[i], other.axes[i]);
            if b.abs() > a.abs() { b } else { a }
        };
        Self { buttons: self.buttons | other.buttons, axes: std::array::from_fn(stronger) }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    XInput,
    Ps5,
    SwitchPro,
    Other,
}

impl Source {
    fn kind(self) -> Option<usize> {
        match self {
            Self::XInput => Some(XBOX),
            Self::Ps5 => Some(PS5),
            Self::SwitchPro => Some(SWITCH_PRO),
            Self::Other => None,
        }
    }
}

thread_local! {
    static SOURCES: RefCell<HashMap<usize, Source>> = RefCell::default();
    /// 可能接著搖桿的 XInput 編號；查詢空的編號很慢，查過沒有就不再查。
    static SLOTS: Cell<u32> = const { Cell::new(0b1111) };
}

/// 解讀一份報告，回傳（第幾種搖桿, 狀態）。
pub fn read(device: HANDLE, report: &[u8]) -> Option<(usize, Pad)> {
    let source = SOURCES.with_borrow_mut(|known| *known.entry(device as usize).or_insert_with(|| identify(device).0));
    let pad = match source {
        Source::XInput => read_xinput(),
        Source::Ps5 => parse_ps5(report)?,
        Source::SwitchPro => parse_switch_pro(report)?,
        Source::Other => return None,
    };
    Some((source.kind()?, pad))
}

/// 搖桿接上或拔除；回傳拔除的是第幾種，讓畫面放開所有按鍵。
pub fn device_changed(device: HANDLE, arrived: bool) -> Option<usize> {
    SLOTS.set(0b1111);
    if !arrived {
        return SOURCES.with_borrow_mut(|known| known.remove(&(device as usize)))?.kind();
    }
    let (source, path) = identify(device);
    SOURCES.with_borrow_mut(|known| known.insert(device as usize, source));
    // 藍牙裝置的路徑以服務的 GUID 開頭。
    if source == Source::SwitchPro && !path.contains("{00001124") {
        // 寫入可能卡住，不能擋住輸入。
        let _ = thread::Builder::new().stack_size(64 * 1024).spawn(move || wake_switch_pro(&path));
    }
    None
}

fn identify(device: HANDLE) -> (Source, String) {
    unsafe {
        let mut info: RID_DEVICE_INFO = std::mem::zeroed();
        info.cbSize = size_of::<RID_DEVICE_INFO>() as u32;
        let mut size = info.cbSize;
        GetRawInputDeviceInfoW(device, RIDI_DEVICEINFO, (&raw mut info).cast(), &mut size);
        let mut name = [0u16; 512];
        let mut length = name.len() as u32;
        let copied = GetRawInputDeviceInfoW(device, RIDI_DEVICENAME, name.as_mut_ptr().cast(), &mut length);
        let copied = if copied == u32::MAX { 0 } else { copied as usize };
        let path = String::from_utf16_lossy(&name[..copied.min(name.len())]).trim_end_matches('\0').to_owned();
        let hid = if info.dwType == RIM_TYPEHID { info.Anonymous.hid } else { std::mem::zeroed() };
        let source = match (hid.dwVendorId, hid.dwProductId) {
            // XInput 裝置的路徑都有這個標記。
            _ if path.to_ascii_uppercase().contains("IG_") => Source::XInput,
            // DualSense 與 DualSense Edge。
            (0x054C, 0x0CE6 | 0x0DF2) => Source::Ps5,
            (0x057E, 0x2009) => Source::SwitchPro,
            _ => Source::Other,
        };
        (source, path)
    }
}

/// Switch Pro 用 USB 連接時，要先握手才會開始送出輸入。
fn wake_switch_pro(path: &str) {
    const HANDSHAKE: u8 = 0x02;
    const HIGH_SPEED: u8 = 0x03;
    const USB_ONLY: u8 = 0x04;
    unsafe {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let file =
            CreateFileW(wide(path).as_ptr(), GENERIC_WRITE, share, std::ptr::null(), OPEN_EXISTING, 0, null_mut());
        if file == INVALID_HANDLE_VALUE {
            return;
        }
        for command in [HANDSHAKE, HIGH_SPEED, HANDSHAKE, USB_ONLY] {
            let mut packet = [0u8; 64];
            packet[..2].copy_from_slice(&[0x80, command]);
            let mut written = 0;
            WriteFile(file, packet.as_ptr(), packet.len() as u32, &mut written, null_mut());
            // 回覆會混在輸入報告裡，直接等它處理完。
            thread::sleep(Duration::from_millis(50));
        }
        CloseHandle(file);
    }
}

fn centered(value: u8) -> f32 {
    ((value as f32 - 127.5) / 127.5).clamp(-1.0, 1.0)
}

fn parse_ps5(report: &[u8]) -> Option<Pad> {
    // 藍牙在遊戲啟用完整功能前送簡單格式；它的長度固定是 10，或補零到 78。
    let simple = matches!(report.len(), 10 | 78);
    let (data, [buttons, left_trigger, right_trigger]) = match *report.first()? {
        0x01 if simple => (&report[1..], [4, 7, 8]),
        0x01 => (&report[1..], [7, 4, 5]),
        0x31 => (report.get(2..)?, [7, 4, 5]),
        _ => return None,
    };
    if data.len() < 10 && !simple {
        return None;
    }
    let mut pad = Pad::default();
    let [first, second, third] = [data[buttons], data[buttons + 1], data[buttons + 2]];
    pad.press_hat(first & 0x0F);
    pad.press_bits(first, &[(0x10, pad::WEST), (0x20, pad::SOUTH), (0x40, pad::EAST), (0x80, pad::NORTH)]);
    pad.press_bits(second, &[(0x01, pad::LB), (0x02, pad::RB), (0x10, pad::BACK), (0x20, pad::START)]);
    pad.press_bits(second, &[(0x40, pad::LS), (0x80, pad::RS)]);
    pad.press_bits(third, &[(0x01, pad::GUIDE), (0x02, pad::TOUCHPAD)]);
    if !simple {
        // 簡單格式的這個位元是計數器。
        pad.press_bits(third, &[(0x04, pad::EXTRA)]);
    }
    let trigger = |i: usize| data[i] as f32 / 255.0;
    pad.axes = [
        centered(data[0]),
        centered(data[1]),
        centered(data[2]),
        centered(data[3]),
        trigger(left_trigger),
        trigger(right_trigger),
    ];
    Some(pad)
}

fn parse_switch_pro(report: &[u8]) -> Option<Pad> {
    let mut pad = Pad::default();
    let held = |down: bool| if down { 1.0 } else { 0.0 };
    let shared = [(0x01, pad::BACK), (0x02, pad::START), (0x10, pad::GUIDE), (0x20, pad::EXTRA)];
    match *report.first()? {
        // 藍牙剛連上時的簡單格式。
        0x3F if report.len() >= 12 => {
            let [first, second] = [report[1], report[2]];
            pad.press_bits(first, &[(0x01, pad::SOUTH), (0x02, pad::EAST), (0x04, pad::WEST), (0x08, pad::NORTH)]);
            pad.press_bits(first, &[(0x10, pad::LB), (0x20, pad::RB)]);
            pad.press_bits(second, &shared);
            pad.press_bits(second, &[(0x04, pad::LS), (0x08, pad::RS)]);
            pad.press_hat(report[3]);
            let stick = |i: usize| ((u16::from_le_bytes([report[i], report[i + 1]]) as f32 - 32768.0) / 32767.0).max(-1.0);
            pad.axes = [stick(4), stick(6), stick(8), stick(10), held(first & 0x40 != 0), held(first & 0x80 != 0)];
        }
        // USB，或已經有遊戲啟用完整功能。
        0x30 | 0x31 if report.len() >= 12 => {
            let [right, middle, left] = [report[3], report[4], report[5]];
            pad.press_bits(right, &[(0x01, pad::WEST), (0x02, pad::NORTH), (0x04, pad::SOUTH), (0x08, pad::EAST)]);
            pad.press_bits(right, &[(0x40, pad::RB)]);
            pad.press_bits(middle, &shared);
            pad.press_bits(middle, &[(0x04, pad::RS), (0x08, pad::LS)]);
            pad.press_bits(left, &[(0x01, pad::DOWN), (0x02, pad::UP), (0x04, pad::RIGHT), (0x08, pad::LEFT)]);
            pad.press_bits(left, &[(0x40, pad::LB)]);
            // 12 位元的原始值，推到底約離中心 1500；每支的校正值不同，示意用不必讀取。
            let axis = |raw: u16| ((raw as f32 - 2048.0) / 1500.0).clamp(-1.0, 1.0);
            let stick = |i: usize| {
                let [a, b, c] = [report[i], report[i + 1], report[i + 2]].map(u16::from);
                (axis(a | (b & 0x0F) << 8), -axis(b >> 4 | c << 4))
            };
            let ((lx, ly), (rx, ry)) = (stick(6), stick(9));
            pad.axes = [lx, ly, rx, ry, held(left & 0x80 != 0), held(right & 0x80 != 0)];
        }
        _ => return None,
    }
    // 未校正的中心會偏一點，靜止時當成正中央。
    pad.axes.iter_mut().filter(|v| v.abs() < 0.12).for_each(|v| *v = 0.0);
    Some(pad)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct XInputState {
    packet: u32,
    buttons: u16,
    triggers: [u8; 2],
    /// 左 x、左 y、右 x、右 y；向上為正。
    sticks: [i16; 4],
}

type GetState = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

/// 用到才載入。編號 100 是含 Xbox 鍵的版本，沒有公開名稱，找不到就用一般版本。
fn get_state() -> Option<GetState> {
    thread_local! {
        static FUNCTION: Option<GetState> = unsafe {
            let library = LoadLibraryExW(w!("xinput1_4.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library.is_null() {
                None
            } else {
                GetProcAddress(library, 100 as _)
                    .or_else(|| GetProcAddress(library, c"XInputGetState".as_ptr().cast()))
                    .map(|f| transmute::<unsafe extern "system" fn() -> isize, GetState>(f))
            }
        };
    }
    FUNCTION.with(|f| *f)
}

/// 所有 XInput 搖桿合併後的狀態；常有虛擬搖桿佔著第一個編號，不能只讀一支。
pub fn read_xinput() -> Pad {
    let Some(get_state) = get_state() else { return Pad::default() };
    let mut merged = Pad::default();
    for slot in (0..4).filter(|slot| SLOTS.get() & 1 << slot != 0) {
        let mut state = XInputState::default();
        if unsafe { get_state(slot, &mut state) } == ERROR_SUCCESS {
            merged = merged.merge(from_xinput(&state));
        } else {
            SLOTS.set(SLOTS.get() & !(1 << slot));
        }
    }
    merged
}

fn from_xinput(state: &XInputState) -> Pad {
    let mut pad = Pad::default();
    for (mask, code) in [
        (0x0001, pad::UP),
        (0x0002, pad::DOWN),
        (0x0004, pad::LEFT),
        (0x0008, pad::RIGHT),
        (0x0010, pad::START),
        (0x0020, pad::BACK),
        (0x0040, pad::LS),
        (0x0080, pad::RS),
        (0x0100, pad::LB),
        (0x0200, pad::RB),
        (0x0400, pad::GUIDE),
        (0x1000, pad::SOUTH),
        (0x2000, pad::EAST),
        (0x4000, pad::WEST),
        (0x8000, pad::NORTH),
    ] {
        pad.press(code, state.buttons & mask != 0);
    }
    let [lx, ly, rx, ry] = state.sticks.map(|v| (v as f32 / 32767.0).max(-1.0));
    let [left, right] = state.triggers.map(|v| v as f32 / 255.0);
    pad.axes = [lx, -ly, rx, -ry, left, right];
    pad
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(pad: Pad) -> Vec<u16> {
        (0..32).filter(|c| pad.buttons & 1 << c != 0).collect()
    }

    /// 在長度 `length` 的報告裡填入幾個位元組。
    fn report(length: usize, bytes: &[(usize, u8)]) -> Vec<u8> {
        let mut report = vec![0; length];
        bytes.iter().for_each(|&(i, b)| report[i] = b);
        report
    }

    #[test]
    fn ps5_usb_and_bluetooth_formats_agree() {
        // 搖桿左上、○ 加右下方向、R1 加 Options、PS 鍵，L2 半按。
        let values = |sticks: usize, buttons: usize, triggers: usize, id: u8| {
            [(0, id), (sticks, 0), (sticks + 1, 0), (sticks + 2, 255), (sticks + 3, 255), (buttons, 0x43)]
                .into_iter()
                .chain([(buttons + 1, 0x22), (buttons + 2, 0x01), (triggers, 128), (triggers + 1, 255)])
                .collect::<Vec<_>>()
        };
        let usb = parse_ps5(&report(64, &values(1, 8, 5, 0x01))).unwrap();
        assert_eq!(pressed(usb), [pad::EAST, pad::RB, pad::START, pad::DOWN, pad::RIGHT, pad::GUIDE]);
        assert_eq!(usb.axes[..4], [-1.0, -1.0, 1.0, 1.0]);
        assert!((usb.axes[4] - 0.5).abs() < 0.01 && usb.axes[5] == 1.0);
        assert_eq!(parse_ps5(&report(78, &values(2, 9, 6, 0x31))), Some(usb));
        assert_eq!(parse_ps5(&report(78, &values(1, 5, 8, 0x01))), Some(usb));
        assert_eq!(parse_ps5(&report(10, &values(1, 5, 8, 0x01))), Some(usb));
    }

    #[test]
    fn ps5_counter_bits_are_not_the_mute_button() {
        let idle = [(1, 128), (2, 128), (3, 128), (4, 128), (5, 8), (7, 0xFC)];
        let pad = parse_ps5(&report(78, &[&[(0, 0x01)], &idle[..]].concat())).unwrap();
        assert_eq!(pressed(pad), []);
        let muted = parse_ps5(&report(64, &[(0, 0x01), (8, 8), (10, 0x04)])).unwrap();
        assert_eq!(pressed(muted), [pad::EXTRA]);
    }

    #[test]
    fn switch_pro_simple_and_full_formats_agree() {
        // A 加 ZR、Plus、十字鍵左、左搖桿推到右上。
        let simple = [(0, 0x3F), (1, 0x82), (2, 0x02), (3, 6), (4, 0xFF), (5, 0xFF), (9, 0x80), (11, 0x80)];
        let simple = parse_switch_pro(&report(12, &simple)).unwrap();
        // x、y 都是 0xFFF；右搖桿在 0x800。
        let full = [(0, 0x30), (3, 0x88), (4, 0x02), (5, 0x08), (6, 0xFF), (7, 0xFF), (8, 0xFF), (10, 0x08), (11, 0x80)];
        let full = parse_switch_pro(&report(64, &full)).unwrap();
        assert_eq!(pressed(simple), [pad::EAST, pad::START, pad::LEFT]);
        assert_eq!(simple.axes, [1.0, -1.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(full, simple);
    }

    #[test]
    fn xinput_state_is_converted_and_merged() {
        let state = XInputState { packet: 1, buttons: 0x1401, triggers: [255, 0], sticks: [0, 32767, -32768, 0] };
        let pad = from_xinput(&state);
        assert_eq!(pressed(pad), [pad::SOUTH, pad::UP, pad::GUIDE]);
        assert_eq!(pad.axes, [0.0, -1.0, -1.0, 0.0, 1.0, 0.0]);
        assert_eq!(pad.merge(Pad::default()), pad);
        assert_eq!(Pad::default().merge(pad), pad);
    }

    #[test]
    fn unknown_and_short_reports_are_ignored() {
        for bad in [&[][..], &[0x01], &[0x31], &[0x31, 0, 0], &[0x30, 1, 2], &[0x3F], &[0x81, 1], &[0x01, 2, 3, 4, 5]] {
            assert_eq!(parse_ps5(bad), None, "{bad:?}");
            assert_eq!(parse_switch_pro(bad), None, "{bad:?}");
        }
    }
}

//! 全域鍵盤、滑鼠與搖桿輸入。用 Raw Input 旁聽，不裝 hook，不會拖慢或攔截遊戲的輸入。

use crate::gamepad::{self, Pad};
use overkey::keys;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::*,
    UI::{Input::*, WindowsAndMessaging::*},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Down(u16),
    Up(u16),
    /// 滾輪只有「動了一下」，沒有放開。
    Pulse(u16),
    /// 第幾種搖桿（`keys::PAD_CODES` 的順序）的完整狀態。
    Pad(usize, Pad),
}

const DESKTOP_PAGE: u16 = 1;
const MOUSE: u16 = 2;
/// Switch Pro 自稱 joystick，其他搖桿是 gamepad。
const JOYSTICK: u16 = 4;
const GAMEPAD: u16 = 5;
const KEYBOARD: u16 = 6;

/// 滑鼠移動與 PS5 搖桿每秒可達上千則，版面用不到的裝置就完全不接收。
pub fn listen(hwnd: HWND, mouse: bool, pads: bool) -> bool {
    let register = |usage, flags, target| unsafe {
        let device = RAWINPUTDEVICE { usUsagePage: DESKTOP_PAGE, usUsage: usage, dwFlags: flags, hwndTarget: target };
        RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0
    };
    let listen = |usage, wanted: bool, flags| {
        if wanted {
            register(usage, RIDEV_INPUTSINK | flags, hwnd)
        } else {
            // 沒註冊過時移除會失敗，不影響結果。
            register(usage, RIDEV_REMOVE, null_mut());
            true
        }
    };
    let results = [
        listen(KEYBOARD, true, 0),
        listen(MOUSE, mouse, 0),
        // 註冊後會先通知已經接上的搖桿。
        listen(JOYSTICK, pads, RIDEV_DEVNOTIFY),
        listen(GAMEPAD, pads, RIDEV_DEVNOTIFY),
    ];
    results.iter().all(|ok| *ok)
}

/// 解讀 WM_INPUT；一則滑鼠訊息可能同時帶有多個按鍵變化。
pub fn read(lparam: LPARAM, mut emit: impl FnMut(Event)) {
    /// 搖桿的報告最長不到 100 位元組，一則訊息通常只有一份。
    const CAPACITY: usize = 1024;
    unsafe {
        // 以 u64 配置，位址才符合 RAWINPUT 的對齊。
        let mut buffer = [0u64; CAPACITY / 8];
        let mut size = CAPACITY as u32;
        let header = size_of::<RAWINPUTHEADER>() as u32;
        let read = GetRawInputData(lparam as HRAWINPUT, RID_INPUT, buffer.as_mut_ptr().cast(), &mut size, header);
        if read == u32::MAX || read < header {
            return;
        }
        let raw = &*buffer.as_ptr().cast::<RAWINPUT>();
        match raw.header.dwType {
            RIM_TYPEKEYBOARD => {
                let k = raw.data.keyboard;
                if let Some(event) = keyboard_event(k.MakeCode, k.Flags as u32, k.VKey) {
                    emit(event);
                }
            }
            RIM_TYPEMOUSE => {
                let buttons = raw.data.mouse.Anonymous.Anonymous;
                mouse_events(buttons.usButtonFlags as u32, buttons.usButtonData as i16, emit);
            }
            RIM_TYPEHID => {
                let hid = &raw.data.hid;
                let (length, count) = (hid.dwSizeHid as usize, hid.dwCount as usize);
                let start = (&raw const hid.bRawData).cast::<u8>();
                let offset = start as usize - buffer.as_ptr() as usize;
                if length > 0 && offset + length * count <= read as usize {
                    for report in std::slice::from_raw_parts(start, length * count).chunks_exact(length) {
                        if let Some((kind, pad)) = gamepad::read(raw.header.hDevice, report) {
                            emit(Event::Pad(kind, pad));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn keyboard_event(scan: u16, flags: u32, vkey: u16) -> Option<Event> {
    // VKey 255 是 Pause 等按鍵序列的填充碼。
    if vkey == 0xFF || scan == 0 {
        return None;
    }
    let code = if flags & RI_KEY_E1 != 0 {
        keys::PAUSE
    } else if flags & RI_KEY_E0 != 0 {
        // Num Lock 開啟時，鍵盤會在導覽鍵前後補送假的 Shift。
        if matches!(scan, 0x2A | 0x36) {
            return None;
        }
        // Ctrl+Pause 送出的是 E0 46。
        if scan == 0x46 { keys::PAUSE } else { 0xE000 | scan }
    } else if scan == 0x54 {
        // Alt+PrintScreen 送出的是 SysRq。
        0xE037
    } else {
        scan
    };
    Some(if flags & RI_KEY_BREAK != 0 { Event::Up(code) } else { Event::Down(code) })
}

fn mouse_events(flags: u32, data: i16, mut emit: impl FnMut(Event)) {
    for (down, up, code) in [
        (RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP, keys::MOUSE_LEFT),
        (RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP, keys::MOUSE_RIGHT),
        (RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP, keys::MOUSE_MIDDLE),
        (RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP, keys::MOUSE_4),
        (RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP, keys::MOUSE_5),
    ] {
        if flags & down != 0 {
            emit(Event::Down(code));
        }
        if flags & up != 0 {
            emit(Event::Up(code));
        }
    }
    if flags & RI_MOUSE_WHEEL != 0 && data != 0 {
        emit(Event::Pulse(if data > 0 { keys::WHEEL_UP } else { keys::WHEEL_DOWN }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_keyboard_quirks() {
        assert_eq!(keyboard_event(0x11, 0, 0x57), Some(Event::Down(0x11)));
        assert_eq!(keyboard_event(0x11, RI_KEY_BREAK, 0x57), Some(Event::Up(0x11)));
        assert_eq!(keyboard_event(0x1D, RI_KEY_E0, 0x11), Some(Event::Down(0xE01D)));
        assert_eq!(keyboard_event(0x2A, RI_KEY_E0, 0x10), None);
        assert_eq!(keyboard_event(0x1D, RI_KEY_E1, 0x13), Some(Event::Down(keys::PAUSE)));
        assert_eq!(keyboard_event(0x45, 0, 0xFF), None);
        assert_eq!(keyboard_event(0x54, 0, 0x2C), Some(Event::Down(0xE037)));
    }

    #[test]
    fn splits_combined_mouse_flags() {
        let mut events = Vec::new();
        mouse_events(RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_UP | RI_MOUSE_WHEEL, -120, |e| events.push(e));
        assert_eq!(
            events,
            [Event::Down(keys::MOUSE_LEFT), Event::Up(keys::MOUSE_RIGHT), Event::Pulse(keys::WHEEL_DOWN)]
        );
    }
}

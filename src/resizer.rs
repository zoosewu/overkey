//! 滑鼠停在 overlay 上時出現的縮放外框。
//!
//! 它是另一個視窗，所以不會被 OBS 擷取進去。

use crate::{App, Frame, with_app};
use overkey::{config::KEY_SIZES, render::Image};
use std::{cell::Cell, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::PtInRect,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    w,
};

/// 節點的邊長，也是外框比 overlay 多出來的寬度。
const NODE: usize = 14;
const WATCH_MS: u32 = 200;
const TIMER_WATCH: usize = 1;

/// 外框上的節點；每一項是 -1（左、上）、0 或 1（右、下）。
type Node = [i32; 2];

const NODES: [Node; 8] = [[-1, -1], [0, -1], [1, -1], [-1, 0], [1, 0], [-1, 1], [0, 1], [1, 1]];

#[derive(Clone, Copy)]
struct Drag {
    node: Node,
    from: POINT,
    /// 開始時的 overlay 範圍與一顆鍵的大小。
    rect: RECT,
    key_size: [u32; 2],
}

thread_local! {
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
}

pub fn create(owner: HWND, instance: HINSTANCE) -> HWND {
    unsafe {
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: w!("overkey-resizer"),
            lpfnWndProc: Some(wndproc),
            ..std::mem::zeroed()
        };
        RegisterClassW(&class);
        // 由 overlay 擁有，永遠疊在它上面；TOOLWINDOW 讓 OBS 的視窗清單略過。
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("overkey-resizer"),
            w!(""),
            WS_POPUP,
            0, 0, 0, 0,
            owner, null_mut(), instance, std::ptr::null(),
        )
    }
}

pub fn is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) != 0 }
}

/// 顯示或更新外框，讓它貼著 overlay。
pub fn show(hwnd: HWND, overlay: HWND) {
    let rect = window_rect(overlay);
    let (w, h) = ((rect.right - rect.left) as usize + NODE * 2, (rect.bottom - rect.top) as usize + NODE * 2);
    unsafe {
        SetWindowPos(
            hwnd, null_mut(),
            rect.left - NODE as i32, rect.top - NODE as i32, 0, 0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        Frame::new(&draw(w, h)).present(hwnd, None);
        SetTimer(hwnd, TIMER_WATCH, WATCH_MS, None);
    }
}

pub fn hide(hwnd: HWND) {
    unsafe {
        KillTimer(hwnd, TIMER_WATCH);
        ShowWindow(hwnd, SW_HIDE);
    }
}

/// 節點在外框視窗裡的左上角。
fn corner([x, y]: Node, w: usize, h: usize) -> (usize, usize) {
    let along = |side: i32, length: usize| (length - NODE) * (side + 1) as usize / 2;
    (along(x, w), along(y, h))
}

fn draw(w: usize, h: usize) -> Image {
    const WHITE: u32 = 0xFFFF_FFFF;
    const DARK: u32 = 0xFF30_3030;
    let mut image = Image { width: w, height: h, pixels: vec![0; w * h] };
    let mut fill = |x: usize, y: usize, fw: usize, fh: usize, color: u32| {
        for row in image.pixels[y * w..(y + fh) * w].chunks_exact_mut(w) {
            row[x..x + fw].fill(color);
        }
    };
    // 黑白並排的線，在任何桌面背景上都看得到。
    let middle = NODE / 2;
    for (inset, color) in [(middle - 1, DARK), (middle, WHITE)] {
        let (right, bottom) = (w - 1 - inset, h - 1 - inset);
        fill(inset, inset, right - inset, 1, color);
        fill(inset, bottom, right - inset, 1, color);
        fill(inset, inset, 1, bottom - inset, color);
        fill(right, inset, 1, bottom - inset, color);
    }
    for node in NODES {
        let (x, y) = corner(node, w, h);
        fill(x, y, NODE, NODE, DARK);
        fill(x + 2, y + 2, NODE - 4, NODE - 4, WHITE);
    }
    image
}

fn node_at(hwnd: HWND, cursor: POINT) -> Option<Node> {
    let r = window_rect(hwnd);
    let (w, h) = ((r.right - r.left) as usize, (r.bottom - r.top) as usize);
    let inside = |at: i32, start: usize| (start as i32..(start + NODE) as i32).contains(&at);
    NODES.into_iter().find(|&node| {
        let (x, y) = corner(node, w, h);
        inside(cursor.x - r.left, x) && inside(cursor.y - r.top, y)
    })
}

fn window_rect(hwnd: HWND) -> RECT {
    unsafe {
        let mut rect = std::mem::zeroed();
        GetWindowRect(hwnd, &mut rect);
        rect
    }
}

fn cursor() -> POINT {
    unsafe {
        let mut point = std::mem::zeroed();
        GetCursorPos(&mut point);
        point
    }
}

/// 拖曳之後一顆鍵的大小。四角等比縮放，四邊只改一個方向。
fn resized(drag: &Drag, cursor: POINT) -> [u32; 2] {
    let size = [(drag.rect.right - drag.rect.left) as f32, (drag.rect.bottom - drag.rect.top) as f32];
    let moved = [(cursor.x - drag.from.x) as f32, (cursor.y - drag.from.y) as f32];
    let outward = [moved[0] * drag.node[0] as f32, moved[1] * drag.node[1] as f32];
    let factor = if drag.node.contains(&0) {
        [1.0 + outward[0] / size[0], 1.0 + outward[1] / size[1]]
    } else {
        [1.0 + (outward[0] * size[0] + outward[1] * size[1]) / (size[0] * size[0] + size[1] * size[1]); 2]
    };
    // 先限制倍率再套用，到達上下限時長寬比例才不會跑掉。
    let (min, max) = (*KEY_SIZES.start() as f32, *KEY_SIZES.end() as f32);
    let keys = drag.key_size.map(|k| k as f32);
    let limit = |f: f32, k: f32| f.max(min / k).min(max / k);
    let factor = if drag.node.contains(&0) {
        [limit(factor[0], keys[0]), limit(factor[1], keys[1])]
    } else {
        let f = factor[0].max(min / keys[0]).max(min / keys[1]).min(max / keys[0]).min(max / keys[1]);
        [f; 2]
    };
    [0, 1].map(|i| ((keys[i] * factor[i]).round() as u32).clamp(*KEY_SIZES.start(), *KEY_SIZES.end()))
}

/// 拖曳節點對面的邊留在原地。
fn apply(app: &mut App, drag: &Drag, key_size: [u32; 2]) {
    if app.config.key_size == key_size {
        return;
    }
    app.config.key_size = key_size;
    app.redraw();
    let (w, h) = app.size();
    let x = if drag.node[0] < 0 { drag.rect.right - w } else { drag.rect.left };
    let y = if drag.node[1] < 0 { drag.rect.bottom - h } else { drag.rect.top };
    app.config.position = Some((x, y));
    app.place();
}

unsafe extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_SETCURSOR => {
                let node = DRAG.get().map(|d| d.node).or_else(|| node_at(hwnd, cursor()));
                let shape = match node {
                    Some([0, _]) => IDC_SIZENS,
                    Some([_, 0]) => IDC_SIZEWE,
                    Some([x, y]) if x == y => IDC_SIZENWSE,
                    Some(_) => IDC_SIZENESW,
                    None => IDC_ARROW,
                };
                SetCursor(LoadCursorW(null_mut(), shape));
                1
            }
            WM_LBUTTONDOWN => {
                let from = cursor();
                if let Some(node) = node_at(hwnd, from) {
                    DRAG.set(with_app(|app| Drag {
                        node,
                        from,
                        rect: window_rect(app.hwnd),
                        key_size: app.config.key_size,
                    }));
                    SetCapture(hwnd);
                }
                0
            }
            WM_MOUSEMOVE => {
                if let Some(drag) = DRAG.get() {
                    let size = resized(&drag, cursor());
                    with_app(|app| apply(app, &drag, size));
                }
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                0
            }
            WM_CAPTURECHANGED => {
                if DRAG.take().is_some() {
                    crate::warn_if_unsaved(with_app(|app| app.config.save().is_ok()));
                }
                0
            }
            WM_TIMER => {
                if DRAG.get().is_none() && PtInRect(&window_rect(hwnd), cursor()) == 0 {
                    hide(hwnd);
                }
                0
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(node: Node, key_size: [u32; 2]) -> Drag {
        let rect = RECT { left: 100, top: 100, right: 500, bottom: 300 };
        Drag { node, from: POINT { x: 0, y: 0 }, rect, key_size }
    }

    #[test]
    fn corners_keep_the_ratio_and_edges_change_one_side() {
        let at = |x, y| POINT { x, y };
        assert_eq!(resized(&drag([1, 1], [64, 64]), at(400, 200)), [128, 128]);
        assert_eq!(resized(&drag([-1, -1], [64, 64]), at(-200, -100)), [96, 96]);
        assert_eq!(resized(&drag([1, -1], [60, 90]), at(-200, 100)), [30, 45]);
        assert_eq!(resized(&drag([1, 0], [64, 64]), at(200, 999)), [96, 64]);
        assert_eq!(resized(&drag([0, -1], [64, 64]), at(999, -100)), [64, 96]);
    }

    #[test]
    fn limits_keep_the_ratio() {
        let far = |v| POINT { x: v, y: v };
        assert_eq!(resized(&drag([1, 1], [50, 100]), far(9999)), [100, 200]);
        assert_eq!(resized(&drag([1, 1], [50, 100]), far(-9999)), [24, 48]);
        assert_eq!(resized(&drag([1, 0], [50, 100]), far(-9999)), [24, 100]);
    }

    #[test]
    fn nodes_stay_inside_the_frame() {
        let image = draw(60, 50);
        for node in NODES {
            let (x, y) = corner(node, 60, 50);
            assert!(x + NODE <= 60 && y + NODE <= 50);
            assert_eq!(image.pixels[(y + NODE / 2) * 60 + x + NODE / 2], 0xFFFF_FFFF);
        }
    }
}

//! overlay 與編輯器共用的部分。

pub mod config;
pub mod device;
pub mod keys;
pub mod layout;

pub mod render;

use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr::null};
use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};

/// 測試版（debug 建置）用另一組名稱，才能和正式版同時執行、互不干擾。
const TEST: bool = cfg!(debug_assertions);
/// 系統匣顯示的名稱。
pub const APP_NAME: &str = if TEST { "Overkey 測試版" } else { "Overkey" };
/// overlay 視窗的標題與類別名稱；OBS 的來源靠它認視窗，正式版的不能改。
pub const OVERLAY_TITLE: &str = if TEST { "overkey-test" } else { "overkey" };
/// 設定視窗的標題，兩個程式靠它找到對方。
pub const EDITOR_TITLE: &str = if TEST { "Overkey 測試版設定" } else { "Overkey 設定" };

/// exe 裡的圖示；`metric` 是 `SM_CXICON` 或 `SM_CXSMICON`，決定取哪個尺寸。
pub fn app_icon(metric: SYSTEM_METRICS_INDEX) -> HICON {
    // winresource 的 `set_icon` 使用的資源編號。
    const ID: usize = 1;
    unsafe {
        let size = GetSystemMetrics(metric);
        LoadImageW(GetModuleHandleW(null()), ID as _, IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
    }
}

/// Win32 用的零結尾 UTF-16 字串。
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

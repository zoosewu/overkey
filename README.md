# Overkey

繁體中文 | [English](README.en.md)

給實況主的 OBS 鍵盤、滑鼠、搖桿 overlay：免安裝、背景透明，不需要瀏覽器來源或色鍵。

![設定視窗](docs/screenshots/01-editor.png)

## 安裝

支援 Windows 10（1903 以上）與 11（x64），介面是繁體中文。從 [Releases](https://github.com/zoosewu/overkey/releases/latest) 下載 `overkey-windows-x64.zip`，解壓縮到可以寫入的資料夾（不要放在 Program Files）。

- `overkey.exe`：overlay 本體，直播時只需要它。
- `overkey-editor.exe`：設定視窗，用完即可關閉，要和本體放在同一個資料夾。

## 在 OBS 使用

1. 執行 `overkey.exe`。
2. OBS 新增來源「視窗擷取」，視窗選 `[overkey.exe]: overkey`。
3. **擷取方式選「Windows 10（1903 以上）」**。「自動」會得到一片黑。
4. 取消勾選「擷取游標」。

overlay 可以被遊戲或其他視窗蓋住，OBS 仍然擷取得到。

遊戲若以系統管理員身分執行，overkey 也要以系統管理員身分執行才收得到按鍵。

直播輸入密碼前，請先在 OBS 隱藏這個來源。

## 操作

- 拖曳任何一顆鍵可移動 overlay。
- 在 overlay 或系統匣圖示上按右鍵開啟選單：設定、顯示、版面選擇、結束。結束時會一起關閉設定視窗。
- 滑鼠停在 overlay 上會出現八個節點：拉四角等比縮放，拉四邊只改寬或高，文字與圓角不會變形。縮小時文字維持原本大小，放不下才跟著縮。節點不會被 OBS 擷取。「顯示 → 回復原本大小」會取消縮放與拉伸。
- 「顯示 → 固定在最上層」時滑鼠會穿透，此時不能拉節點，選單從系統匣圖示開啟。
- 「顯示 → 隱藏」後，桌面上看不到 overlay，OBS 仍會顯示；從系統匣圖示開啟選單可以叫回來。

## 設定

修改先留在設定視窗，按「存檔」（Ctrl+S）或「另存」（Ctrl+Shift+S）後 overlay 才會更新。關閉時若有未存的修改會詢問；當機或關機後重開會接續上次的修改。

- **簡易**：在下方點選要顯示的按鍵或部位，按住滑過可以一次切換很多個；位置照標準鍵盤排列；拖曳則移動整組。
- **進階**：每顆鍵都能拖曳、拉節點改大小、改文字；拖曳空白處可框選。切回簡易會排回標準位置，會先詢問，也可以復原。
- 拉選取框的節點，只縮放那一組。整個 overlay 的大小在桌面上直接拉。
- 「＋ 加入」可放入鍵盤、滑鼠與搖桿。一個版面可以有很多組，例如左手區加數字區。下方面板編輯的是選取中的那一組。
- 「圓角」：按鍵圓角的大小，不隨縮放改變。滑鼠側鍵與搖桿的方形按鈕也會跟著變。
- 「按鍵上色」：選一個顏色，再點或拖過預覽裡的按鍵、滑鼠或搖桿部位；選第一格則恢復原色。再點一次同一個顏色或按 Esc 結束。修改重點色時，用到它的按鍵會一起變。
- 方向鍵微調、Delete 移除、Shift 或 Ctrl 加選、Ctrl+Z 復原、Ctrl+Y 重做、Ctrl+A 全選。
- 自訂版面可重新命名、刪除；內建版面改過後可以回復原狀。刪除的版面在資源回收筒。

設定存在 `overkey.ini`，版面存在 `layouts` 資料夾，都在 exe 旁邊，也可以手動編輯。版面檔格式見 [`src/layout.rs`](src/layout.rs)。

## 更新

設定視窗每天檢查一次更新，有新功能時在右下角提示；按「更新」才會下載，驗證簽章後換上，設定與版面不變。「關於」可以手動檢查或關閉自動檢查。檢查只從 GitHub 讀取版本資訊與作者的專案清單，不送出任何使用者資料。overlay 本體不連網。

## 搖桿

支援 Xbox、PS5（DualSense）與 Switch Pro，USB 與藍牙都可以，接上就能用。同一種搖桿接了兩支時，會一起顯示在同一個圖上。

以 Steam 或其他工具把搖桿轉成 Xbox 時，請加入 Xbox 的圖。

## 自動切換版面

**OBS 場景**：把 [`overkey-obs.lua`](obs/overkey-obs.lua) 放在 `overkey.exe` 旁邊，在 OBS 的「工具 → 腳本」按「＋」加入，再為每個場景選擇版面。新增場景或版面後，按「重新載入腳本」更新清單。

**其他工具**：overkey 執行時，再執行 `overkey.exe 版面名稱` 就會切換，可用於 Stream Deck 或 AutoHotkey。

## 建置

```
cargo test
cargo build --release
```

## 素材

圖示由 [`assets/icon.py`](assets/icon.py) 產生。搖桿外形是自行繪製的。滑鼠外形取自 [Kenney「Input Prompts」](https://kenney.nl/assets/input-prompts)，CC0 授權。

## 授權

本專案以 [AGPL-3.0](LICENSE) 授權。如需以 AGPL-3.0 以外的條款使用（例如閉源的商業產品），可另外取得商業授權，請透過 [GitHub Issues](https://github.com/zoosewu/overkey/issues) 聯絡。

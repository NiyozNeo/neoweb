# NeoWeb

A fast, modern, privacy-focused multi-tab desktop web browser written in **Rust** using **CEF (Off-Screen Rendering)**, **winit**, **wgpu**, and **egui**.

Website & Downloads: **https://neoweb.neow.pro**

## Highlights
- **Frameless Modern UI:** Merged titlebar + connected tab strip, plus toggleable Arc/Zen-style vertical sidebar (`Ctrl+B`).
- **Split View (`Ctrl+\`):** Side-by-side interactive panes with a draggable divider.
- **Built-in Ad & Tracker Shield:** Blocks ad/tracker domains before requests fire, with a live counter in the toolbar.
- **Omnibox Autocomplete & History (`Ctrl+H`):** Persistent local bookmarks, session restore, and history search.
- **Daily-Driver Controls:** Real site favicons, Find in Page (`Ctrl+F`), custom dark right-click context menu, Downloads shelf, Page Zoom (`Ctrl+`/`-`/`0`), Fullscreen video, Tab Mute (`Ctrl+M`), Settings drawer (`Ctrl+,`), and DevTools (`F12`).

## Build from Source (Windows x64)
```powershell
cargo build --release --bin NeoWeb
```
Single-file Windows installer:
```powershell
cargo build --release --bin NeoWeb-Setup --features installer
```

# Overkey

[繁體中文](README.md) | English

A keyboard, mouse and gamepad overlay for OBS streamers: portable, with a transparent background and no browser source or chroma key.

![Editor](docs/screenshots/01-editor.png)

## Install

Runs on Windows 10 (1903 or later) and 11, x64. The interface is in Traditional Chinese. Download `overkey-windows-x64.zip` from [Releases](https://github.com/zoosewu/overkey/releases/latest) and extract it to a writable folder, not Program Files.

- `overkey.exe` is the overlay, the only program needed while streaming.
- `overkey-editor.exe` is the editor. Keep both in the same folder.

## Use in OBS

1. Run `overkey.exe`.
2. Add a **Window Capture** source and pick `[overkey.exe]: overkey`.
3. Set **Capture Method** to **Windows 10 (1903 and up)**. Automatic gives a black picture.
4. Turn off **Capture Cursor**.

Other windows may cover the overlay, and it can be hidden from the desktop while OBS still shows it. If a game runs as administrator, run Overkey as administrator too. Hide the source before typing a password on stream.

## Features

- Lights up keys, mouse buttons and the wheel, and Xbox, PS5 (DualSense) and Switch Pro gamepads over USB or Bluetooth.
- Built-in layouts for the left hand with a mouse, a full keyboard and a gamepad. Choose which keys to show, or place and resize each one freely.
- Keycap, flat and outline styles, colour themes, and accent colours for single keys.
- Switch layouts with the OBS scene using [`overkey-obs.lua`](obs/overkey-obs.lua), or by running `overkey.exe <layout name>`.
- Settings stay beside the program in `overkey.ini` and the `layouts` folder.
- The editor checks for updates once a day and installs one only when asked. The overlay itself never goes online.

## Build

```
cargo test
cargo build --release
```

## Credits

The mouse shape comes from [Kenney's Input Prompts](https://kenney.nl/assets/input-prompts), licensed CC0.

## License

Licensed under [AGPL-3.0](LICENSE). A commercial license is available for use outside the terms of the AGPL-3.0 (for example in closed-source products); please get in touch through [GitHub Issues](https://github.com/zoosewu/overkey/issues).

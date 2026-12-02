<p align="center">
  <img src="assets/icon/heartkelp-tile.png" width="160" alt="Heartkelp logo">
</p>

<h1 align="center">💚 Heartkelp</h1>

<p align="center">
  <a href="https://github.com/dend/heartkelp/releases/latest"><img src="https://img.shields.io/github/v/release/dend/heartkelp?label=release" alt="Latest release"></a>
  <a href="https://github.com/dend/heartkelp/releases"><img src="https://img.shields.io/github/downloads/dend/heartkelp/total?label=downloads" alt="Downloads"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-blue" alt="License: AGPL-3.0-or-later"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%28Wayland%29-lightgrey" alt="Platform: Linux (Wayland)">
  <img src="https://img.shields.io/badge/rust-1.88%2B-orange" alt="Rust 1.88+">
</p>

A Wayland-compatible screen recorder for Linux (primarily developed and tested on Ubuntu with GNOME). Record your full screen or a selected region, trim the result, blur anything private, put it on a background, and save it as a GIF, MP4, WebM or animated WebP.

>[!NOTE]
>This application is **very much experimental**. There might be things that aren't working properly - if you find something like this, [open an issue](https://github.com/dend/heartkelp/issues).

![Heartkelp demo on Ubuntu](media/demo.gif)

## Recording

Pick **Screen** or **Region** in the toolbar and press **Record**.

For a region, drag a rectangle on the desktop. You can resize it with the handles or nudge it with the arrow keys, then press <kbd>Enter</kbd> to start. Heartkelp remembers the region for next time.

On GNOME there is no permission dialog. Other desktops use the XDG desktop portal, which asks once.

While you record, a small bar with a timer, pause and stop sits outside the region. You can also stop from GNOME's screen-sharing indicator in the top bar. Frames go to disk as they arrive, so a long recording doesn't fill up memory.

The gear button has the frame rate, a countdown, whether to show the pointer, and where files are saved.

## Editing

![The editor](media/editor.png)

The editor opens when you stop recording. In it you can:

- Trim the start and end by dragging the ends of the timeline.
- Crop to part of the picture, in any shape or at a fixed ratio.
- Hide an area for the whole recording with a blur, pixels or a solid block.
- Put the recording on a background (a gradient or one of sixteen 3D scenes) and set the padding, corner radius and shadow.
- Choose the shape of the canvas (16:9, 4:3, 1:1 or 9:16).

<kbd>Ctrl</kbd>+<kbd>Z</kbd> undoes the last change.

![Hiding part of a recording](media/blur.png)

Use the solid block for passwords and keys. A blur can leave enough behind to guess from.

## Exporting

![Export options, progress and the saved file](media/export.png)

GIF and animated WebP export are built in. MP4 (H.264) and WebM (VP9) need `ffmpeg` or GStreamer on your system, and are greyed out if Heartkelp can't find an encoder.

You can set the size, frame rate and quality of the export.

## Keyboard shortcuts

| Where | Key | Action |
| --- | --- | --- |
| Toolbar | <kbd>Enter</kbd> | Record |
| | <kbd>Ctrl</kbd>+<kbd>Q</kbd> | Quit |
| Selecting a region | Arrow keys | Nudge the selection (<kbd>Shift</kbd> moves it ten pixels) |
| | <kbd>Enter</kbd> | Record |
| | <kbd>Esc</kbd> | Cancel |
| Recording, while the controls have focus | <kbd>Space</kbd> | Pause or resume |
| | <kbd>Enter</kbd> | Stop |
| Editor | <kbd>Space</kbd> | Play or pause |
| | <kbd>←</kbd> <kbd>→</kbd> | Step one frame (<kbd>Shift</kbd> steps one second) |
| | <kbd>I</kbd> <kbd>O</kbd> | Set the start and the end of the trim |
| | <kbd>Delete</kbd> | Remove the selected blur area |
| | <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Undo (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> redoes) |
| | <kbd>Ctrl</kbd>+<kbd>E</kbd> | Export |
| | <kbd>Esc</kbd> | Close |

## Dependencies

You will need these if you want to build the application locally.

### System packages (Ubuntu/Debian)

```bash
sudo apt install build-essential libpipewire-0.3-dev libclang-dev pkg-config
```

MP4 and WebM export also need `ffmpeg` when you run the application:

```bash
sudo apt install ffmpeg
```

### Rust

Requires Rust 1.88+ (edition 2024). Install via [rustup](https://rustup.rs/):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

## Building

From the root project folder, run:

```bash
cargo build --release
```

The binary will be at `target/release/heartkelp`.

## Running

Also from the root project folder, run:

```bash
cargo run --release
```

## Requirements

- A Wayland compositor. GNOME is the only one it has been tested on. Others need XDG Desktop Portal screen-cast support and `wp_viewporter`
- PipeWire
- X11 is **not supported**

Settings are stored in `~/.config/heartkelp/config.toml`.

## Known limitations

- A region can't include the top bar or a fixed dock. Use Screen mode for those.
- Wayland has no "always on top", so a window you click can cover the recording controls. Stop from the top bar indicator, or <kbd>Alt</kbd>+<kbd>Tab</kbd> back to Heartkelp.
- In Screen mode the recording controls are part of the recording.

## Backgrounds

![The sixteen 3D backgrounds](media/backgrounds.webp)

The 3D backgrounds are Blender scenes built from code in `tools/blender/backgrounds.py`. There are no `.blend` files or downloaded assets, so you can change them or add your own. To render a quick draft of one:

```bash
blender --background --factory-startup --python tools/blender/backgrounds.py -- --scene forest --draft
```

The icon is rendered the same way by `tools/blender/icon.py`.

## Credits

The UI font is [Inter](https://rsms.me/inter/) by Rasmus Andersson, bundled under the SIL Open Font License 1.1 (see `assets/fonts/Inter-OFL.txt`).

The screenshots show a made-up application (`examples/demo_scene.rs`), not a real product.

## License

AGPL-3.0-or-later

# Recordy

A small screen recorder for Windows. It records one area of the screen and makes a small MP4 that is ready to paste into a chat.

![The recording frame with its panel, an arrow, a box and a circle drawn over a landscape](docs/frame.png)

- **One frame, one panel.** Start Recordy, and the frame is on the screen. Drag its corners to resize it, and its sides or the panel to move it. Press F9 to record, and F9 again to stop.
- **Two files.** The original stays in a folder of your choice. A web copy, 4 to 5 times smaller in our tests, is made at once and lands in the clipboard.
- **Work in the background.** You can close the panel, record again or quit while a web copy is being made. A notification tells you when it is ready. If you quit, Recordy finishes the copy first and then closes.
- **Hardware encoding.** Capture, encoding and export stay on the NVIDIA graphics card (NVENC). There is no FFmpeg inside.
- **Drawing.** A pen, an arrow and a box, right over what you record.
- **With or without the mouse cursor.** A button on the panel shows or hides the cursor in the video, also while you record.
- **Simple editing.** Cut parts out, make the video faster, and mute the voice or the computer's sound. The original never changes.

![The list of videos and the editor, with one part cut out and another selected](docs/editor.png)

## Requirements

Windows 10 1903 or later, 64-bit, and an NVIDIA graphics card with driver 531.61 or later.

## Build and install

You need Rust 1.99.1 or later and the Visual Studio C++ build tools.

```powershell
cargo build --release
.\target\release\recordy.exe --install
```

`--install` copies the program to `%LOCALAPPDATA%\Programs\Recordy` and adds it to the Start menu. `--uninstall` takes both away and leaves your videos and settings.

## Keys

| Key | What it does | When |
| --- | --- | --- |
| Ctrl+Shift+R | Opens the frame on the display with the mouse | Always |
| F9 | Records and stops | While the frame is open |
| F10 | Pauses and resumes | While recording |
| F8 | Starts and stops drawing | While the frame is open |
| Ctrl+Z, Ctrl+Y | Undoes and redoes drawing, clearing included | While drawing |
| Shift+F8 | Clears the drawing | While the frame is open |

You can change all of them in the settings. A key that another program uses too, such as Shift+PrintScreen of a screenshot program, goes to Recordy first.

In the list of videos, Space plays, the arrows jump by 5 seconds (1 with Shift), Delete cuts the selected part, and Ctrl+C copies the web file.

<img src="docs/settings.png" width="420" alt="The settings: folders, web copy, microphone, keys and behavior">

## The files

An original is H.264 with up to three sound tracks: the mix of both sources, which players play, then the voice alone and the computer's sound alone, which the editor uses. It is written in fragments, so after a crash it still plays up to the last second.

A web copy is H.264 (High, BT.709) and AAC, with its index first, so it starts to play before it is downloaded. The export encodes up to three parts of the video at once, because one encoder session cannot keep a newer graphics card busy. On an RTX 5070 Ti, a recording of 9 minutes at 1506 × 1122 takes about 46 seconds.

Settings and edits are in `%APPDATA%\Recordy`.

## How the code is laid out

| Path | What is there |
| --- | --- |
| `crates/engine` | Capture, sound, NVENC, MP4 and export. It has no user interface. |
| `crates/app` | The windows, built with [Rune](https://github.com/anomalyco/rune). |

The engine has two examples for work without the app: `record` and `export`. To look at the windows as pictures, without a screen:

```powershell
cargo run --features preview -- --snap out.png --settle --scene editing --size 1200x820
```

Rune has no releases yet, so `Cargo.toml` pins one revision of it.

## License

MIT. The Geist fonts in `crates/app/assets/fonts` are under the SIL Open Font License.

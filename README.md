# Dual-Stick Cursor

Control the Windows desktop cursor with an XINPUT gamepad's two sticks: Primary stick is anchored to center of screen and reaches out in a circle that reaches the top of the screen.  Second stick is anchored to the position of the primary stick, so you can use both for fine control at the screen edges... Mouse clicks, scrolling and monitor switching can be bound to any gamepad button from the built-in menu, so the app works standalone.   You can test out how it works in a browser if you have an Xbox controller that is sending the PC joystick input : https://ocybin-solo.github.io/Gamepad-sticks-cursor-test/

This app is the same thing but for the whole desktop!
Built with [Tauri 2](https://tauri.app) (Rust) and a plain HTML/JS settings overlay.

## How it works

- **Primary stick (left by default)** sets a coarse position. Pushing it to its edge reaches the top edge of the screen, and horizontally convers the central area.
- **Secondary stick (right by default)** adds an offset around the primary stick's cursor position, for pixel-level precision.
- The real OS cursor is moved with those two values. Releasing the sticks pops the cursor to the center, and your physical mouse or trackpad should still work normally while sticks aren't tilted.
- A transparent, click-through overlay window sits on top of the desktop. It is invisible by default and only draws guides if you turn them on in the options (press Select or Start for options menu)

## Controls

| Input | Action |
| --- | --- |
| Left / right stick | Move the cursor (primary / secondary) |
| **View** or **Menu** button | Open / close the settings menu |
| Bound buttons | Left / right / middle click, scroll up / down, switch monitor |
| `F2` | Open / close the menu from the keyboard (needs the window focused) |


Default bindings: **RT** = left click, **LT** = right click. Everything else is unbound until you assign it.

### Inside the settings menu

- **D-pad up / down** moves the highlight.
- **A** toggles a checkbox or presses a button. On a slider, dropdown or color swatch it selects the control.
- **D-pad left / right** adjusts the selected control (hold to repeat).
- **A** or **B** leaves the control. Changes apply live.
- To bind a button, select its row, press **A**, then press the gamepad button you want. **View** cancels.

## Settings

- Primary and secondary stick range
- Deadzone and smoothing (jitter filter)
- Swap left / right sticks
- Optional overlay graphics, all off by default: guide rings, primary pointer, secondary pointer (several shapes and colors), the line from screen center to the primary pointer, and the line from primary to secondary pointer
- Geometry debug view (frame, center markers and a numbers panel) for troubleshooting
- Button bindings
- Multi-monitor: **Switch Monitor** cycles the overlay and stick range through your monitors and moves the cursor to the middle of the new one

Settings are saved automatically in the webview's local storage.

## Requirements

- Windows 10 or 11 with the [WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (already installed on most systems)
- An XInput-style gamepad (Xbox controllers, or anything that presents itself as one)

Tested on Windows only. The code is written to build on other platforms, but that is untested.

## Building

Prerequisites: [Rust](https://rustup.rs) and the Tauri CLI.

```bash
cargo install tauri-cli --version "^2"
```

Run in development:

```bash
cd src-tauri
cargo tauri dev
```

Build a release executable:

```bash
cd src-tauri
cargo tauri build
```

The executable is written to `src-tauri/target/release/dual-stick-cursor.exe`. Installers (if bundling succeeds) go in `src-tauri/target/release/bundle/`.

Bundling needs an icon at `src-tauri/icons/icon.ico`. If you don't have one, `cargo tauri icon path/to/image.png` generates a full set.

### Project layout

```
src/index.html                   Overlay and settings menu (HTML/CSS/JS)
src-tauri/src/main.rs            Gamepad loop, cursor control, monitor handling
src-tauri/tauri.conf.json        Window and bundle configuration
src-tauri/capabilities/          Tauri permission for the overlay's event listener
src-tauri/Cargo.toml             Rust dependencies (gilrs, enigo, tauri)
```

## Using it with Steam

You can add the exe to your Steam library as a non-Steam game, but note:

- When Steam is running, **Steam Input** may take over the controller and present it as a mouse and keyboard (the Desktop layout) whenever this app's window is not focused. The app then receives nothing. For reliable use, either run the exe outside Steam, or disable Steam Input for this shortcut (Properties, then Controller).
- The Steam Controller in "lizard mode" acts as a mouse and does not appear as a gamepad. Tools that expose it as a virtual XInput gamepad (for example SC Mapper) make it work with this app.

## Known limitations

- The executable is unsigned, so Windows SmartScreen will warn on first run. Software that moves the mouse and sends clicks can also trigger antivirus false positives. The full source is in this repository.
- Windows that are running as administrator may ignore the synthetic mouse input unless this app is also run as administrator.
- The overlay covers one monitor at a time. Use the Switch Monitor binding to move it.
- Trigger bindings rely on the pad reporting triggers as button presses.

## License

MIT. See `LICENSE` (add one before publishing).

## Credits

Uses [gilrs](https://gitlab.com/gilrs-project/gilrs) for gamepad input and [enigo](https://github.com/enigo-rs/enigo) for mouse control.
Gemini coded a prototype as an HTML (dual-cursor-test, another repo on my git page), Claude coded this desktop version.  
The idea was something that occurred to me long ago, & I just had AI build it..  

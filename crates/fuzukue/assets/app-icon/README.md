# App icon

The icon17 vector master is in `src/icon.svg`; its 48 px optical artwork is
also preserved there. The 16 px hand-drawn icon18 dots and the 32 px icon19 B
antialiased artwork, including their separate @2x versions, are fixed PNG
sources in `src/`. `build.py` and `build_dots.py` document the original
geometry and dot grids. The fixed PNGs are the authoritative small-size cuts.

Regenerate from the repository root with Python 3, Pillow and CairoSVG
(tested with Pillow 13.0.0 and CairoSVG 2.9.1, with Cairo installed):

```sh
python3 crates/fuzukue/assets/app-icon/generate.py
```

| Output | Use |
| --- | --- |
| `windows/fuzukue.ico` | Windows executable, window and taskbar; 16, 32, 48, 64, 128 and 256 px |
| `linux/window-icon.png` | X11 window icon (128 px) |
| `macos/fuzukue.iconset/` | macOS release script builds the app's ICNS using iconutil |
| `macos/fuzukue.icns` | Standalone ICNS with the same iconset images |
| `android/app/src/main/res/mipmap-*dpi/ic_launcher.png` | Android legacy launcher |
| `android/app/src/main/res/mipmap-*dpi/ic_launcher_{foreground,monochrome}.png` | Android adaptive layers |

The adaptive background is teal. The generator checks that visible foreground
pixels fit within the 66 dp diameter safe circle on the 108 dp layer. Android
XML resource references and background color are maintained separately.
The macOS iconset preserves the actual small-size artwork at each logical
size, including its @2x cut. Larger macOS icons retain the existing 81/1024
transparent inset on each side.

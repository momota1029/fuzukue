# App icon

The Bold vector master is in `src/icon.svg`. The fixed `bold-{16,20,24,32}.png`
sources are the authoritative small-size cuts: pink pixels in the upper bar
and lower feet are reinforced individually for legibility. The older icon17,
icon18 and icon19 source files and their build scripts are retained as historical
artwork. The older dots and medium cuts also supply the original small-icon
alpha silhouettes; their colors and motifs are not used.

Regenerate from the repository root with Python 3, Pillow and CairoSVG.
The generated assets were verified on Linux x86-64 with Python 3.12.3,
Pillow 13.0.0, CairoSVG 2.9.1, cairocffi 1.7.1 and Cairo runtime 1.18.0:

```sh
python3 crates/fuzukue/assets/app-icon/generate.py
```

| Output | Use |
| --- | --- |
| `windows/fuzukue.ico` | Windows executable, window and taskbar; 16, 20, 24, 32, 48, 64, 128 and 256 px |
| `linux/window-icon.png` | X11 window icon (128 px) |
| `macos/fuzukue.iconset/` | macOS release script builds the app's ICNS using iconutil |
| `macos/fuzukue.icns` | Standalone ICNS with the same iconset images |
| `android/app/src/main/res/mipmap-*dpi/ic_launcher.png` | Android legacy launcher |
| `android/app/src/main/res/mipmap-*dpi/ic_launcher_{foreground,monochrome}.png` | Android adaptive layers |

The adaptive background is teal. The generator checks that visible foreground
pixels fit within the 66 dp diameter safe circle on the 108 dp layer. Android
XML resource references and background color are maintained separately.
The macOS iconset uses the small-size artwork matching the physical pixel size.
Larger macOS icons retain the existing 81/1024 transparent inset on each side.

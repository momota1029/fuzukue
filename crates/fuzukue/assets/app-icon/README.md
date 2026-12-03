# App icon

The vector master in `src/icon.svg` and the six fixed
`src/small-{16,20,24,32,40,48}.png` cuts are the approved angular trial 3
artwork from commit `9479044`. The generator uses the tuned cuts at their
native pixel sizes and rasterizes the vector master for the remaining sizes.
The older Bold cuts and icon17, icon18 and icon19 sources are historical artwork.

Regenerate from the repository root with Python 3.12.3, Pillow 13.0.0,
CairoSVG 2.9.1, cairocffi 1.7.1 and Cairo runtime 1.18.0. The generated assets
were verified with these versions on Linux x86-64.

```sh
python3 crates/fuzukue/assets/app-icon/generate.py
```

| Output | Use |
| --- | --- |
| `windows/fuzukue.ico` | Windows executable, window and taskbar. Contains 16, 20, 24, 32, 40, 48, 64, 128 and 256 px frames. |
| `linux/window-icon.png` | X11 window icon (128 px) |
| `macos/fuzukue.iconset/` | macOS release script builds the app's ICNS using iconutil |
| `macos/fuzukue.icns` | Standalone ICNS with the same iconset images |
| `android/app/src/main/res/mipmap-*dpi/ic_launcher.png` | Android legacy launcher |
| `android/app/src/main/res/mipmap-*dpi/ic_launcher_{foreground,monochrome}.png` | Android adaptive layers |

The Android adaptive layers use the same 55% viewport, shifted down 3% of the
layer height to give the upper halo room. In the monochrome layer the halo
creates a transparent gap where it covers the pink strokes. The generator
checks that every nontransparent pixel center fits within the 66 dp safe
circle on the 108 dp layer. Android XML resource references and the teal
background are maintained separately. The larger macOS icons retain the
81/1024 transparent inset on each side.

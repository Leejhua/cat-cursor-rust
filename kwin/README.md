# KWin bridge script (Linux / KDE Plasma 6 Wayland)

`catcursor-bridge.js` is loaded **at runtime by the app itself** — no manual installation
is required. The app calls, over the session bus:

```
service:   org.kde.KWin
path:      /Scripting
interface: org.kde.kwin.Scripting
method:    loadScript("/absolute/path/to/catcursor-bridge.js", "catcursor-bridge")
```

and `unloadScript("catcursor-bridge")` on exit. The script then pushes, fire-and-forget
via async `callDBus`, into the app's own service `org.catcursor.App`:

| Method | When | Payload |
|---|---|---|
| `setCursorPos(x: i32, y: i32)` | every `cursorPosChanged` (event-driven) | KWin global **logical** pixels |
| `setOutputGeometry(name, output_rect, work_area_rect, dpr)` | load / screensChanged / geometryChanged / scaleChanged | rects as `"x,y,w,h"` strings, same logical space |

Notes:
- KWin scripting has **no timers**; `cursorPosChanged` is the clock. The app runs its own
  60 Hz render loop and simply reads the latest pushed position.
- Geometry payloads are strings on purpose (QJSEngine marshals integral JS numbers as
  int32 and fractional ones as double, which would make a fixed numeric D-Bus signature
  unreliable). The Rust side parses them.
- If loading fails (scripting disabled by user/distro), the app degrades gracefully:
  the cat idles at its last known position. There is no alternative cursor source on
  Wayland (libei is input-injection only).
- Manual loading for debugging:
  `qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting loadScript /abs/path/catcursor-bridge.js catcursor-bridge`

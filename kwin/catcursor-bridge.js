// catcursor-bridge.js — KWin script bridge for the cat-cursor Rust app (KDE Plasma 6, Wayland).
//
// PURPOSE
//   Wayland does not let regular applications read the global cursor position. KWin
//   scripting CAN (workspace.cursorPos + the cursorPosChanged signal), so the Rust app
//   loads this script at runtime via D-Bus:
//     org.kde.KWin  /Scripting  org.kde.kwin.Scripting
//       loadScript("/path/to/catcursor-bridge.js", "catcursor-bridge")  -> int script id
//       unloadScript("catcursor-bridge")                                -> bool
//       isScriptLoaded("catcursor-bridge")                              -> bool
//
//   The script pushes values fire-and-forget (async callDBus) into the app's own
//   session-bus service:
//     service:   org.catcursor.App
//     path:      /org/catcursor/App
//     interface: org.catcursor.App
//     methods:
//       setCursorPos(x: i32, y: i32)
//           Called on EVERY cursorPosChanged (event-driven; KWin scripting has no
//           timers, none are needed). Coordinates are KWin global LOGICAL
//           (device-independent) pixels — the same space as
//           workspace.virtualScreenGeometry. QPoint is integral, so i32 is exact.
//       setOutputGeometry(name: s, output_rect: s, work_area_rect: s, device_pixel_ratio: s)
//           Called on load, on screensChanged, and on per-output geometry/scale changes.
//           rects are "x,y,width,height" comma-separated strings in the same global
//           logical space; work_area = clientArea(WorkArea) = output minus panel struts.
//           Strings (not numbers) are used deliberately: QJSEngine marshals integral
//           JS numbers as D-Bus int32 and fractional ones as double, which would make
//           a fixed numeric signature unreliable across Qt versions. The Rust side
//           parses the strings.
//
// FALLBACK
//   If this script cannot be loaded (scripting disabled), the app degrades gracefully:
//   the cat idles at its last known position. There is no alternative cursor source
//   on Wayland (libei is input-injection only, not monitoring).

var DBUS_SERVICE = "org.catcursor.App";
var DBUS_PATH = "/org/catcursor/App";
var DBUS_INTERFACE = "org.catcursor.App";

function pushCursor() {
    var p = workspace.cursorPos; // QPoint, global logical compositor space
    callDBus(DBUS_SERVICE, DBUS_PATH, DBUS_INTERFACE, "setCursorPos", p.x, p.y);
}

// ClientAreaOption enum access differs between KWin versions; try known spellings.
function workAreaOption() {
    var opt = undefined;
    try { opt = WorkspaceWrapper.ClientAreaOption.WorkArea; } catch (e) {}
    if (opt === undefined) {
        try { opt = workspace.ClientAreaOption.WorkArea; } catch (e) {}
    }
    if (opt === undefined) {
        try { opt = KWin.ClientAreaOption.WorkArea; } catch (e) {}
    }
    return opt;
}

function rectString(r) {
    return String(r.x) + "," + String(r.y) + "," + String(r.width) + "," + String(r.height);
}

function pushOutput(output) {
    var g = output.geometry; // QRect, global logical space
    var wa = g;              // fallback: full output geometry
    var opt = workAreaOption();
    if (opt !== undefined) {
        try {
            wa = workspace.clientArea(opt, output, workspace.currentDesktop); // QRectF
        } catch (e) {}
    }
    callDBus(DBUS_SERVICE, DBUS_PATH, DBUS_INTERFACE, "setOutputGeometry",
             String(output.name),
             rectString(g),
             rectString(wa),
             String(output.devicePixelRatio));
}

function pushAllOutputs() {
    var screens = workspace.screens;
    for (var i = 0; i < screens.length; i++) {
        pushOutput(screens[i]);
    }
}

// --- signal wiring -----------------------------------------------------------

// Cursor: event-driven, fires on every cursor move (coalesced by KWin per frame).
workspace.cursorPosChanged.connect(pushCursor);

// Outputs: hotplug + per-output geometry/scale changes.
workspace.screensChanged.connect(pushAllOutputs);
(function connectOutputSignals() {
    var screens = workspace.screens;
    for (var i = 0; i < screens.length; i++) {
        var out = screens[i];
        out.geometryChanged.connect(pushAllOutputs);
        out.scaleChanged.connect(pushAllOutputs);
    }
})();

// --- initial push ------------------------------------------------------------

pushCursor();
pushAllOutputs();

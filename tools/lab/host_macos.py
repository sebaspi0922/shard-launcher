"""What desktop.py needs from macOS. The mouse is real input (CoreGraphics); the elements, the
icon of the menu bar and its menu come from the accessibility of the system."""

import ctypes
import subprocess
import time

import Quartz
from ApplicationServices import (
    AXIsProcessTrusted,
    AXUIElementCopyAttributeValue,
    AXUIElementCreateApplication,
    AXUIElementSetMessagingTimeout,
    AXValueGetValue,
    kAXValueCGPointType,
    kAXValueCGSizeType,
)
from PIL import Image

EXE = "Shard.app/Contents/MacOS/shard-ui"
SCALE = 1.0  # pixels of a screenshot in each point; `setup` measures it
BUTTONS = {
    "left": (Quartz.kCGEventLeftMouseDown, Quartz.kCGEventLeftMouseUp, Quartz.kCGMouseButtonLeft),
    "right": (Quartz.kCGEventRightMouseDown, Quartz.kCGEventRightMouseUp, Quartz.kCGMouseButtonRight),
}
libproc = ctypes.CDLL("/usr/lib/libproc.dylib")


def setup():
    global SCALE
    # The biggest screen it offers, to have room to move and resize the window.
    modes = Quartz.CGDisplayCopyAllDisplayModes(Quartz.CGMainDisplayID(), None) or []
    sizes = sorted({(Quartz.CGDisplayModeGetWidth(m), Quartz.CGDisplayModeGetHeight(m)) for m in modes})
    print("display modes:", sizes, flush=True)
    now = Quartz.CGDisplayBounds(Quartz.CGMainDisplayID()).size
    best = max(modes, key=lambda m: Quartz.CGDisplayModeGetWidth(m) * Quartz.CGDisplayModeGetHeight(m), default=None)
    if best is not None and Quartz.CGDisplayModeGetWidth(best) > now.width:
        Quartz.CGDisplaySetDisplayMode(Quartz.CGMainDisplayID(), best, None)
        time.sleep(3)
    bounds = Quartz.CGDisplayBounds(Quartz.CGMainDisplayID())
    found = {"screen": (bounds.size.width, bounds.size.height),
             "accessibility allowed": bool(AXIsProcessTrusted()),
             "screen recording allowed": bool(Quartz.CGPreflightScreenCaptureAccess())}
    shot("/tmp/shard-lab-setup.png")
    with Image.open("/tmp/shard-lab-setup.png") as im:
        SCALE = found["scale"] = im.width / bounds.size.width
    if not found["accessibility allowed"]:
        raise RuntimeError(f"macOS does not let this session drive other apps (Accessibility): {found}")
    return found


def start(app, args, env, log, direct=False):
    """As the Finder does: LaunchServices opens the app, which is not a child of this script. With
    `direct`, the program of the app itself, without waiting for `open`."""
    if direct:
        return subprocess.Popen([str(app / EXE), *args], env=env, stdout=log, stderr=log).pid
    own = []
    for k, v in env.items():
        if k.startswith("SHARD_") or k.lower().endswith("_proxy"):
            own += ["--env", f"{k}={v}"]
    # Two files: `open` opens each one on its own, and in the same one they would step on each other.
    subprocess.run(["open", "-n", "--stdout", log.name.replace(".log", ".out.log"), "--stderr", log.name, *own,
                    str(app / "Shard.app"), "--args", *args], check=True)
    data = args[args.index("--data-dir") + 1]
    end = time.monotonic() + 20
    while time.monotonic() < end:
        found = subprocess.run(["pgrep", "-f", f"shard-ui .*{data}"], capture_output=True, text=True).stdout.split()
        if found:
            return int(found[0])
    raise RuntimeError("`open` did not start the app")


def _on_screen(pid, layer=0):
    options = Quartz.kCGWindowListOptionOnScreenOnly | Quartz.kCGWindowListExcludeDesktopElements
    out = []
    for i in Quartz.CGWindowListCopyWindowInfo(options, Quartz.kCGNullWindowID) or []:
        if i["kCGWindowOwnerPID"] == pid and i["kCGWindowLayer"] == layer:
            b = i["kCGWindowBounds"]
            out.append((b["X"], b["Y"], b["Width"], b["Height"]))
    return out


def windows(pid):
    return [b for b in _on_screen(pid) if b[2] > 300 and b[3] > 200]


def _get(element, name):
    error, value = AXUIElementCopyAttributeValue(element, name, None)
    return None if error else value


def _box(element):
    at, size = _get(element, "AXPosition"), _get(element, "AXSize")
    if at is None or size is None:
        return None
    _, at = AXValueGetValue(at, kAXValueCGPointType, None)
    _, size = AXValueGetValue(size, kAXValueCGSizeType, None)
    return (at.x, at.y, size.width, size.height)


def _app(pid):
    app = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(app, 10.0)
    return app


def nodes(pid):
    out = []
    app = _app(pid)
    pending = list(_get(app, "AXWindows") or _get(app, "AXChildren") or [])[::-1]
    while pending and len(out) < 4000:
        e = pending.pop()
        texts = [t for t in (_get(e, a) for a in ("AXTitle", "AXDescription", "AXValue")) if isinstance(t, str) and t]
        box = _box(e)
        role = str(_get(e, "AXRole"))
        for t in dict.fromkeys(texts):
            if box:
                out.append((role, str(t), box))
        pending.extend(list(_get(e, "AXChildren") or [])[::-1])
    return out


def move(x, y):
    event = Quartz.CGEventCreateMouseEvent(None, Quartz.kCGEventMouseMoved, (x, y), Quartz.kCGMouseButtonLeft)
    Quartz.CGEventPost(Quartz.kCGHIDEventTap, event)


def _press(x, y, button, hold):
    down, up, which = BUTTONS[button]
    for kind in (down, up):
        event = Quartz.CGEventCreateMouseEvent(None, kind, (x, y), which)
        Quartz.CGEventSetIntegerValueField(event, Quartz.kCGMouseEventClickState, 1)
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, event)
        time.sleep(hold)


def click(x, y, button="left"):
    move(x, y)
    time.sleep(0.15)
    _press(x, y, button, 0.06)


def close_from_system(_pid):
    return None  # without a frame there is no button of the system, and the app has no Cmd+W


def close_at_once(pid, button):
    """As soon as there is a window, a click on its close button, which is `button` points from
    its top right corner."""
    for x, y, width, _ in windows(pid):
        at = (x + width - button[0], y + button[1])
        move(*at)
        _press(*at, "left", 0.005)


def _status_items(pid):
    bar = _get(_app(pid), "AXExtrasMenuBar")
    return list(_get(bar, "AXChildren") or []) if bar is not None else []


def tray(pid):
    """Where each icon of the process is. macOS keeps outside the screen the ones that do not fit."""
    return [b for b in map(_box, _status_items(pid)) if b and b[0] >= 0 and b[2] > 0]


def _entries(pid):
    out = []
    for item in _status_items(pid):
        for menu in _get(item, "AXChildren") or []:
            for entry in _get(menu, "AXChildren") or []:
                box = _box(entry)
                if box and box[2] > 0:
                    out.append((str(_get(entry, "AXTitle") or ""), box))
    return out


def open_menu(pid):
    x, y, width, height = tray(pid)[0]
    click(x + width / 2, y + height / 2)
    end = time.monotonic() + 8
    while time.monotonic() < end:
        # The menu can be there before it opens, somewhere else: only where it stays counts.
        before = _entries(pid)
        time.sleep(0.4)
        if before and _entries(pid) == before:
            return before
    return []


def open_from_tray(_pid):
    return None  # on macOS a click on the icon opens its menu; the window comes back from there


def shot(path):
    subprocess.run(["screencapture", "-x", str(path)], check=True)


def memory(proc):
    # rusage_info_v0: a UUID and then 64-bit fields; the 7th is ri_resident_size and the 8th
    # ri_phys_footprint, the «Memory» of Activity Monitor.
    info = (ctypes.c_uint64 * 64)()
    if libproc.proc_pid_rusage(proc.pid, 0, ctypes.byref(info)) != 0:
        raise RuntimeError("proc_pid_rusage failed")
    return {"memory (footprint)": info[2 + 7] / 2**20, "memory in use (resident)": info[2 + 6] / 2**20}


def describe():
    out = []
    for i in Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID) or []:
        b = i["kCGWindowBounds"]
        out.append(f"{i['kCGWindowOwnerPID']:>6} {i.get('kCGWindowOwnerName')} layer={i['kCGWindowLayer']} "
                   f"{(b['X'], b['Y'], b['Width'], b['Height'])}")
    return out


# ---------------------------------------------------------------- for wizard.py

KEYS = {"tab": 48, "enter": 36, "space": 49, "esc": 53, "down": 125, "up": 126, "f": 3, "g": 5, "a": 0, "q": 12, "h": 4,
        "ctrl": 59, "cmd": 55, "shift": 56, "pagedown": 121, "f4": 118}
FLAGS = {"ctrl": Quartz.kCGEventFlagMaskControl, "cmd": Quartz.kCGEventFlagMaskCommand,
         "shift": Quartz.kCGEventFlagMaskShift}


def key(name, *mods):
    flags = 0
    for m in mods:
        flags |= FLAGS[m]
        e = Quartz.CGEventCreateKeyboardEvent(None, KEYS[m], True)
        Quartz.CGEventSetFlags(e, flags)
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, e)
        time.sleep(0.03)
    for down in (True, False):
        e = Quartz.CGEventCreateKeyboardEvent(None, KEYS[name], down)
        Quartz.CGEventSetFlags(e, flags)
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, e)
        time.sleep(0.05)
    for m in reversed(mods):
        flags &= ~FLAGS[m]
        e = Quartz.CGEventCreateKeyboardEvent(None, KEYS[m], False)
        Quartz.CGEventSetFlags(e, flags)
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, e)
        time.sleep(0.03)


def text(s):
    for c in s:
        for down in (True, False):
            e = Quartz.CGEventCreateKeyboardEvent(None, 0, down)
            Quartz.CGEventKeyboardSetUnicodeString(e, len(c), c)
            Quartz.CGEventPost(Quartz.kCGHIDEventTap, e)
            time.sleep(0.02)


def drag(x0, y0, x1, y1):
    move(x0, y0)
    time.sleep(0.3)

    def post(kind, x, y):
        e = Quartz.CGEventCreateMouseEvent(None, kind, (x, y), Quartz.kCGMouseButtonLeft)
        Quartz.CGEventSetIntegerValueField(e, Quartz.kCGMouseEventClickState, 1)
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, e)

    post(Quartz.kCGEventLeftMouseDown, x0, y0)
    time.sleep(0.2)
    for i in range(1, 21):
        post(Quartz.kCGEventLeftMouseDragged, x0 + (x1 - x0) * i / 20, y0 + (y1 - y0) * i / 20)
        time.sleep(0.03)
    time.sleep(0.2)
    post(Quartz.kCGEventLeftMouseUp, x1, y1)
    time.sleep(0.6)


def double_click(x, y):
    move(x, y)
    time.sleep(0.15)
    for n in (1, 2):
        for kind in (Quartz.kCGEventLeftMouseDown, Quartz.kCGEventLeftMouseUp):
            e = Quartz.CGEventCreateMouseEvent(None, kind, (x, y), Quartz.kCGMouseButtonLeft)
            Quartz.CGEventSetIntegerValueField(e, Quartz.kCGMouseEventClickState, n)
            Quartz.CGEventPost(Quartz.kCGHIDEventTap, e)
            time.sleep(0.04)


def _main_window(pid):
    found = _get(_app(pid), "AXWindows") or []
    return found[0] if len(found) else None


def frame_buttons(pid):
    """Where the three buttons of the system are, by the attribute each one has in the window."""
    window = _main_window(pid)
    out = {}
    for name in ("AXCloseButton", "AXMinimizeButton", "AXFullScreenButton", "AXZoomButton"):
        b = _get(window, name) if window is not None else None
        if b is not None:
            out[name] = (_box(b), bool(_get(b, "AXEnabled")))
    return out


def fullscreen(pid):
    window = _main_window(pid)
    return bool(_get(window, "AXFullScreen")) if window is not None else None


def minimized(pid):
    window = _main_window(pid)
    return bool(_get(window, "AXMinimized")) if window is not None else None


def resize(pid, w, h):
    from ApplicationServices import AXUIElementSetAttributeValue, AXValueCreate

    size = AXValueCreate(kAXValueCGSizeType, Quartz.CGSizeMake(w, h))
    AXUIElementSetAttributeValue(_main_window(pid), "AXSize", size)


def front(pid):
    from AppKit import NSRunningApplication

    NSRunningApplication.runningApplicationWithProcessIdentifier_(pid).activateWithOptions_(3)
    time.sleep(0.8)

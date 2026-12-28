"""What desktop.py needs from Windows. The mouse and the keyboard are real input; the elements
come from UI Automation and the icon of the tray from the shell itself."""

import ctypes
import subprocess
import time
import winreg
from ctypes import wintypes as w

user32 = ctypes.WinDLL("user32", use_last_error=True)
shell32 = ctypes.WinDLL("shell32")
# Everything here in real pixels, before anything asks for a coordinate.
user32.SetProcessDpiAwarenessContext.argtypes = [ctypes.c_void_p]
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))  # PER_MONITOR_AWARE_V2

from PIL import ImageGrab  # noqa: E402

LRESULT = ctypes.c_ssize_t
WNDENUMPROC = ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
user32.EnumWindows.argtypes = [WNDENUMPROC, w.LPARAM]
user32.FindWindowW.argtypes = [w.LPCWSTR, w.LPCWSTR]
user32.FindWindowW.restype = w.HWND
user32.GetWindowThreadProcessId.argtypes = [w.HWND, ctypes.POINTER(w.DWORD)]
user32.GetClassNameW.argtypes = [w.HWND, w.LPWSTR, ctypes.c_int]
user32.IsWindowVisible.argtypes = [w.HWND]
user32.IsIconic.argtypes = [w.HWND]
user32.GetWindowRect.argtypes = [w.HWND, ctypes.POINTER(w.RECT)]
user32.SetForegroundWindow.argtypes = [w.HWND]
user32.GetForegroundWindow.restype = w.HWND
user32.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
user32.SendMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
user32.SendMessageW.restype = LRESULT
user32.GetMenuItemCount.argtypes = [w.HMENU]
user32.GetMenuStringW.argtypes = [w.HMENU, w.UINT, w.LPWSTR, ctypes.c_int, w.UINT]
user32.GetMenuItemRect.argtypes = [w.HWND, w.HMENU, w.UINT, ctypes.POINTER(w.RECT)]
user32.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
user32.mouse_event.argtypes = [w.DWORD, w.DWORD, w.DWORD, w.DWORD, ctypes.c_size_t]
user32.mouse_event.restype = None
user32.keybd_event.argtypes = [w.BYTE, w.BYTE, w.DWORD, ctypes.c_size_t]
user32.keybd_event.restype = None

WM_CLOSE, MN_GETHMENU, MF_BYPOSITION = 0x10, 0x1E1, 0x400
DOWN_UP = {"left": (0x2, 0x4), "right": (0x8, 0x10)}


class GUID(ctypes.Structure):
    _fields_ = [("a", w.DWORD), ("b", w.WORD), ("c", w.WORD), ("d", w.BYTE * 8)]


class NOTIFYICONIDENTIFIER(ctypes.Structure):
    _fields_ = [("cbSize", w.DWORD), ("hWnd", w.HWND), ("uID", w.UINT), ("guidItem", GUID)]


shell32.Shell_NotifyIconGetRect.argtypes = [ctypes.POINTER(NOTIFYICONIDENTIFIER), ctypes.POINTER(w.RECT)]
shell32.Shell_NotifyIconGetRect.restype = ctypes.c_long  # HRESULT

EXE = "shard-ui.exe"
SCALE = 1.0


def _box(rect):
    return (rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top)


def _top_windows():
    found = []

    def each(hwnd, _):
        pid = w.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        name = ctypes.create_unicode_buffer(256)
        user32.GetClassNameW(hwnd, name, 256)
        rect = w.RECT()
        user32.GetWindowRect(hwnd, ctypes.byref(rect))
        found.append((hwnd, pid.value, name.value, bool(user32.IsWindowVisible(hwnd)), _box(rect)))
        return True

    user32.EnumWindows(WNDENUMPROC(each), 0)
    return found


def setup():
    """A bigger screen, and every icon of the tray in sight instead of behind the arrow."""
    mode = (ctypes.c_byte * 220)()  # DEVMODEW
    ctypes.cast(ctypes.byref(mode, 68), ctypes.POINTER(w.WORD))[0] = 220  # dmSize
    ctypes.cast(ctypes.byref(mode, 72), ctypes.POINTER(w.DWORD))[0] = 0x80000 | 0x100000  # width, height
    ctypes.cast(ctypes.byref(mode, 172), ctypes.POINTER(w.DWORD))[0] = 1920
    ctypes.cast(ctypes.byref(mode, 176), ctypes.POINTER(w.DWORD))[0] = 1080
    change = user32.ChangeDisplaySettingsW(ctypes.byref(mode), 0)
    path = r"Software\Microsoft\Windows\CurrentVersion\Explorer"
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, path) as key:
        winreg.SetValueEx(key, "EnableAutoTray", 0, winreg.REG_DWORD, 0)
    old = user32.FindWindowW("Shell_TrayWnd", None)
    subprocess.run(["taskkill", "/f", "/im", "explorer.exe"], capture_output=True)
    end = time.monotonic() + 60
    steady, started = 0, False
    while steady < 10:  # five seconds in a row with the new one
        bar = user32.FindWindowW("Shell_TrayWnd", None)
        steady = steady + 1 if bar and bar != old else 0
        if time.monotonic() > end:
            raise RuntimeError("this session has no taskbar: explorer.exe does not start")
        if not steady and not started and time.monotonic() > end - 50:
            subprocess.Popen(["explorer.exe"])  # Windows did not open it again by itself
            started = True
        time.sleep(0.5)
    # The windows that the machine opens by itself would cover the one of Shard.
    subprocess.run(["powershell", "-NoProfile", "-Command", "(New-Object -ComObject Shell.Application).MinimizeAll()"],
                   capture_output=True, timeout=60)
    time.sleep(1)
    screen = (user32.GetSystemMetrics(0), user32.GetSystemMetrics(1))
    return {"screen": screen, "ChangeDisplaySettings": change, "dpi": user32.GetDpiForSystem()}


def start(app, args, env, log, direct=False):
    exe = app / EXE
    return subprocess.Popen([str(exe), *args], env=env, stdout=log, stderr=log).pid


def handles(pid):
    return [h for h, p, name, visible, box in _top_windows()
            if p == pid and visible and box[2] > 300 and box[3] > 200 and not user32.IsIconic(h)]


def windows(pid):
    seen = set(handles(pid))
    return [box for h, _, _, _, box in _top_windows() if h in seen]


def nodes(pid):
    import comtypes
    import uiautomation as auto

    out = []
    try:
        for hwnd in handles(pid):
            top = auto.ControlFromHandle(hwnd)
            for c, _ in auto.WalkControl(top, includeTop=False, maxDepth=60) if top else ():
                r = c.BoundingRectangle
                out.append((c.ControlTypeName, c.Name or "", (r.left, r.top, r.width(), r.height())))
                if len(out) > 4000:
                    return out
    except comtypes.COMError:  # the page changed halfway: whoever asks tries again
        return []
    return out


def move(x, y):
    user32.SetCursorPos(int(x), int(y))


def click(x, y, button="left"):
    move(x, y)
    time.sleep(0.15)
    down, up = DOWN_UP[button]
    user32.mouse_event(down, 0, 0, 0, 0)
    time.sleep(0.06)
    user32.mouse_event(up, 0, 0, 0, 0)


def close_from_system(pid):
    """Alt+F4 on the window."""
    hwnd = handles(pid)[0]
    user32.SetForegroundWindow(hwnd)
    time.sleep(0.5)
    assert user32.GetForegroundWindow() == hwnd, "Windows does not give the keyboard to the window"
    for key, up in ((0x12, 0), (0x73, 0), (0x73, 2), (0x12, 2)):
        user32.keybd_event(key, 0, up, 0)
        time.sleep(0.05)
    return "Alt+F4"


def close_at_once(pid, _button):
    """As soon as there is a window, what the taskbar sends to close it."""
    for hwnd in handles(pid):
        user32.PostMessageW(hwnd, WM_CLOSE, 0, 0)


def _icons():
    """Process, result of asking the shell and place, for each icon of Slint."""
    for hwnd, p, name, _, _ in _top_windows():
        if name == "SlintSystemTrayWindow":
            who = NOTIFYICONIDENTIFIER(cbSize=ctypes.sizeof(NOTIFYICONIDENTIFIER), hWnd=hwnd, uID=1)
            rect = w.RECT()
            result = shell32.Shell_NotifyIconGetRect(ctypes.byref(who), ctypes.byref(rect))
            yield p, result, _box(rect)


def tray(pid):
    """Where each icon of the process is."""
    return [box for p, result, box in _icons() if p == pid and result == 0]


def open_menu(pid):
    x, y, width, height = tray(pid)[0]
    click(x + width / 2, y + height / 2, "right")
    end = time.monotonic() + 8
    while time.monotonic() < end:
        # Another program can have one open that is not in sight.
        for hwnd in (h for h, p, name, visible, _ in _top_windows() if name == "#32768" and visible and p == pid):
            menu = user32.SendMessageW(hwnd, MN_GETHMENU, 0, 0)
            out = []
            for i in range(user32.GetMenuItemCount(menu)):
                text, rect = ctypes.create_unicode_buffer(512), w.RECT()
                user32.GetMenuStringW(menu, i, text, 512, MF_BYPOSITION)
                assert user32.GetMenuItemRect(None, menu, i, ctypes.byref(rect)), "Windows does not say where the menu is"
                out.append((text.value.replace("&&", "&"), _box(rect)))
            if out:
                time.sleep(0.4)
                return out
        time.sleep(0.1)
    return []


def open_from_tray(pid):
    """A click on the icon."""
    x, y, width, height = tray(pid)[0]
    click(x + width / 2, y + height / 2)
    return "a click on the icon"


def shot(path):
    ImageGrab.grab().save(path)


def memory(proc):
    m = proc.memory_full_info()
    return {"memory (private working set)": m.uss / 2**20,
            "memory in use (working set)": m.rss / 2**20,
            "memory reserved (private bytes)": m.private / 2**20}


def describe():
    return ([f"{p:>6} {name} {box}" for _, p, name, visible, box in _top_windows() if visible]
            + [f"{p:>6} icon of the tray: {result & 0xFFFFFFFF:#x} {box}" for p, result, box in _icons()])


# ---------------------------------------------------------------- for wizard.py

KEYS = {"tab": 0x09, "enter": 0x0D, "space": 0x20, "esc": 0x1B, "down": 0x28, "up": 0x26, "a": 0x41,
        "ctrl": 0x11, "shift": 0x10, "pagedown": 0x22}
user32.SetWindowPos.argtypes = [w.HWND, w.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, w.UINT]
EXTENDED = {"down", "up", "pagedown"}


def key(name, *mods):
    for m in mods:
        user32.keybd_event(KEYS[m], 0, 0, 0)
    flag = 1 if name in EXTENDED else 0
    user32.keybd_event(KEYS[name], 0, flag, 0)
    time.sleep(0.05)
    user32.keybd_event(KEYS[name], 0, flag | 2, 0)
    for m in reversed(mods):
        user32.keybd_event(KEYS[m], 0, 2, 0)
    time.sleep(0.05)


def text(s):
    user32.VkKeyScanW.argtypes = [w.WCHAR]
    for c in s:
        vk = user32.VkKeyScanW(c)
        shift = vk >> 8 & 1
        if shift:
            user32.keybd_event(0x10, 0, 0, 0)
        user32.keybd_event(vk & 0xFF, 0, 0, 0)
        user32.keybd_event(vk & 0xFF, 0, 2, 0)
        if shift:
            user32.keybd_event(0x10, 0, 2, 0)
        time.sleep(0.03)


def drag(x0, y0, x1, y1):
    move(x0, y0)
    time.sleep(0.3)
    user32.mouse_event(2, 0, 0, 0, 0)
    time.sleep(0.2)
    for i in range(1, 21):
        move(x0 + (x1 - x0) * i / 20, y0 + (y1 - y0) * i / 20)
        time.sleep(0.03)
    user32.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.6)


def double_click(x, y):
    move(x, y)
    time.sleep(0.15)
    for _ in range(2):
        user32.mouse_event(2, 0, 0, 0, 0)
        time.sleep(0.04)
        user32.mouse_event(4, 0, 0, 0, 0)
        time.sleep(0.04)


def resize(pid, width, height):
    user32.SetWindowPos(handles(pid)[0], None, 0, 0, width, height, 0x2 | 0x4)


def front(pid):
    user32.SetForegroundWindow(handles(pid)[0])
    time.sleep(0.5)

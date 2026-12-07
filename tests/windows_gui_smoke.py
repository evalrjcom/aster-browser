"""Exercise the Win32 FLTK window and native Save As dialog on a loopback site."""

import contextlib
import ctypes
from ctypes import wintypes
import http.server
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse


user32 = ctypes.WinDLL("user32", use_last_error=True)
ENUM_WINDOWS = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
user32.EnumWindows.argtypes = [ENUM_WINDOWS, wintypes.LPARAM]
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.ClientToScreen.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.POINT)]
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
user32.mouse_event.argtypes = [wintypes.DWORD] * 4 + [ctypes.c_size_t]


class MouseInput(ctypes.Structure):
    _fields_ = [
        ("dx", wintypes.LONG), ("dy", wintypes.LONG), ("data", wintypes.DWORD),
        ("flags", wintypes.DWORD), ("time", wintypes.DWORD), ("extra", ctypes.c_size_t),
    ]


class KeyboardInput(ctypes.Structure):
    _fields_ = [
        ("vk", wintypes.WORD), ("scan", wintypes.WORD), ("flags", wintypes.DWORD),
        ("time", wintypes.DWORD), ("extra", ctypes.c_size_t),
    ]


class InputData(ctypes.Union):
    _fields_ = [("keyboard", KeyboardInput), ("mouse", MouseInput)]


class Input(ctypes.Structure):
    _fields_ = [("kind", wintypes.DWORD), ("data", InputData)]


user32.SendInput.argtypes = [wintypes.UINT, ctypes.POINTER(Input), ctypes.c_int]
user32.SendInput.restype = wintypes.UINT
VK_CONTROL, VK_MENU, VK_RETURN, VK_TAB = 0x11, 0x12, 0x0D, 0x09
KEY_UP, UNICODE = 2, 4
PAYLOAD = b"Aster Windows native download smoke\x00\xff"


def send(events):
    inputs = (Input * len(events))(
        *(Input(1, InputData(keyboard=KeyboardInput(vk, scan, flags, 0, 0)))
          for vk, scan, flags in events)
    )
    if user32.SendInput(len(inputs), inputs, ctypes.sizeof(Input)) != len(inputs):
        raise ctypes.WinError(ctypes.get_last_error())
    time.sleep(0.08)


def key(vk, modifier=None):
    events = [(vk, 0, 0), (vk, 0, KEY_UP)]
    if modifier:
        events = [(modifier, 0, 0), *events, (modifier, 0, KEY_UP)]
    send(events)


def type_text(text):
    units = text.encode("utf-16-le")
    codes = (int.from_bytes(units[i:i + 2], "little") for i in range(0, len(units), 2))
    send([(0, code, flag) for code in codes for flag in (UNICODE, UNICODE | KEY_UP)])


def windows_for(pid):
    found = []

    @ENUM_WINDOWS
    def visit(hwnd, _):
        owner = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            title = ctypes.create_unicode_buffer(256)
            cls = ctypes.create_unicode_buffer(64)
            user32.GetWindowTextW(hwnd, title, len(title))
            user32.GetClassNameW(hwnd, cls, len(cls))
            found.append((hwnd, title.value, cls.value))
        return True

    user32.EnumWindows(visit, 0)
    return found


def wait_for_window(browser, predicate, description):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if browser.poll() is not None:
            raise AssertionError(f"Aster exited with status {browser.returncode}")
        for hwnd, title, cls in windows_for(browser.pid):
            if predicate(title, cls):
                return hwnd
        time.sleep(0.05)
    raise AssertionError(f"Could not find {description}: {windows_for(browser.pid)!r}")


def wait_title(browser, prefix):
    return wait_for_window(browser, lambda title, _: title.startswith(prefix), prefix)


def click(hwnd, x, y):
    area = wintypes.RECT()
    assert user32.GetClientRect(hwnd, ctypes.byref(area))
    point = wintypes.POINT(round(x * area.right / 1050), round(y * area.bottom / 740))
    assert user32.ClientToScreen(hwnd, ctypes.byref(point))
    user32.SetForegroundWindow(hwnd)
    assert user32.SetCursorPos(point.x, point.y)
    user32.mouse_event(2, 0, 0, 0, 0)
    user32.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.1)


class Fixture(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/":
            mime = "text/html; charset=utf-8"
            payload = (b"<title>Aster Windows form</title><form action='/submit'>"
                       b"<input name=first value=one><input name=second value=two>"
                       b"<button>Send</button></form>")
        elif self.path.startswith("/submit?"):
            self.server.query = urllib.parse.parse_qs(urllib.parse.urlsplit(self.path).query)
            mime = "text/html; charset=utf-8"
            payload = b"<title>Aster Windows submitted</title><p>Submitted</p>"
        elif self.path == "/download":
            mime = "application/octet-stream"
            payload = PAYLOAD
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            self.wfile.write(payload)


def main(binary):
    user32.SetProcessDPIAware()
    with tempfile.TemporaryDirectory(prefix="aster-windows-") as root:
        dest = Path(root) / "download.bin"
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            root_url = f"http://127.0.0.1:{server.server_port}"
            env = dict(os.environ, NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
            browser = subprocess.Popen([binary, root_url], env=env)
            try:
                hwnd = wait_title(browser, "Aster Windows form")
                click(hwnd, 280, 73)
                key(ord("A"), VK_CONTROL)
                type_text("keyboard")
                key(VK_TAB)
                key(ord("A"), VK_CONTROL)
                type_text("navigation")
                key(VK_RETURN)
                wait_title(browser, "Aster Windows submitted")
                assert server.query == {"first": ["keyboard"], "second": ["navigation"]}, server.query

                click(hwnd, 480, 24)
                key(ord("A"), VK_CONTROL)
                type_text(root_url + "/download")
                key(VK_RETURN)
                wait_title(browser, "Error")
                click(hwnd, 995, 24)
                dialog = wait_for_window(browser, lambda _, cls: cls == "#32770", "native Save As")
                user32.SetForegroundWindow(dialog)
                key(ord("N"), VK_MENU)
                key(ord("A"), VK_CONTROL)
                type_text(str(dest))
                key(VK_RETURN)

                deadline = time.monotonic() + 12
                while time.monotonic() < deadline and not dest.exists():
                    time.sleep(0.05)
                assert dest.is_file(), f"Download destination missing: {windows_for(browser.pid)!r}"
                assert dest.read_bytes() == PAYLOAD
                print("Windows GUI smoke passed: Tab and Enter form navigation, native Save As, download bytes")
            finally:
                browser.terminate()
                browser.wait(timeout=5)
                server.shutdown()
                worker.join(timeout=5)


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))

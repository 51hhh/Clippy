"""用独立 X11 server、SNI 主机和合成数据验收 QA 二进制。"""
import ctypes as c
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time
import zlib

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
from gi.repository import Gdk, GdkPixbuf, GdkX11, Gio, GLib, Gtk


TITLE = "Clippy Slint QA"
CAPTURE_TITLE = "Clippy Screenshot"
EDITOR_TITLE = "Clippy Image Editor"
VIEWER_TITLE = "Clippy Image Viewer"
PIN_TITLE = "Clippy Pin"
PIN_EDIT_BAR_TITLE = "Clippy Pin Edit"
PIN_ADJUSTMENTS_TITLE = "Clippy Pin Adjust"
WORKSPACE_TITLE = "Clippy Pinned Workspace"
LONGSHOT_TITLE = "Clippy Scrolling Capture"
LONGSHOT_PREVIEW_TITLE = "Clippy Scrolling Preview"
RECORDING_TITLE = "Clippy Recordings"
RECORDING_CONTROL_TITLE = "Clippy Recording Control"
SETTINGS_TITLE = "Clippy Settings"
LAUNCHER_TITLE = "Clippy Launcher"
TOOLS_TITLE = "Clippy Actions"
CODEC_TITLE = "Clippy Codec"
IMAGE_TEXT_TITLE = "Clippy Image Text"
TEXT = "needle 自动剪贴板 QA"
OTHER = "unrelated fixture"
HTML = "<b>rich-qa</b>".encode()
SENSITIVE = "password=synthetic-clipboard-preview-qa"
WATCHER = "org.kde.StatusNotifierWatcher"
ITEM = "org.kde.StatusNotifierItem"
MENU = "com.canonical.dbusmenu"
WATCHER_XML = """
<node><interface name="org.kde.StatusNotifierWatcher">
<method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
<property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
<property name="ProtocolVersion" type="i" access="read"/>
</interface></node>
"""


def wait_for(predicate, description, timeout=8):
    end = time.monotonic() + timeout
    context = GLib.MainContext.default()
    while time.monotonic() < end:
        while context.pending():
            context.iteration(False)
        value = predicate()
        if value:
            return value
        time.sleep(0.025)
    raise AssertionError(description)


class ClientMessage(c.Structure):
    _fields_ = [
        ("type", c.c_int), ("serial", c.c_ulong), ("send_event", c.c_int),
        ("display", c.c_void_p), ("window", c.c_ulong), ("message_type", c.c_ulong),
        ("format", c.c_int), ("data", c.c_long * 5),
    ]


class XImage(c.Structure):
    _fields_ = [
        ("width", c.c_int), ("height", c.c_int), ("xoffset", c.c_int), ("format", c.c_int),
        ("data", c.c_void_p), ("byte_order", c.c_int), ("bitmap_unit", c.c_int),
        ("bitmap_bit_order", c.c_int), ("bitmap_pad", c.c_int), ("depth", c.c_int),
        ("bytes_per_line", c.c_int), ("bits_per_pixel", c.c_int),
        ("red_mask", c.c_ulong), ("green_mask", c.c_ulong), ("blue_mask", c.c_ulong),
        ("obdata", c.c_void_p),
    ]


class Desktop:
    def __init__(self):
        self.lib = c.CDLL("libX11.so.6")
        xtst = c.CDLL("libXtst.so.6")
        self.lib.XOpenDisplay.restype = c.c_void_p
        self.lib.XOpenDisplay.argtypes = (c.c_char_p,)
        self.display = self.lib.XOpenDisplay(None)
        assert self.display

        def bind(lib, name, args, result=c.c_int):
            function = getattr(lib, name)
            function.argtypes = (c.c_void_p, *args)
            function.restype = result
            return function

        self.keysym = self.lib.XStringToKeysym
        self.keysym.argtypes = (c.c_char_p,)
        self.keysym.restype = c.c_ulong
        self.keycode = bind(self.lib, "XKeysymToKeycode", (c.c_ulong,), c.c_ubyte)
        self.focus_window = bind(self.lib, "XSetInputFocus", (c.c_ulong, c.c_int, c.c_ulong))
        self.sync = bind(self.lib, "XSync", (c.c_int,))
        self.close_display = bind(self.lib, "XCloseDisplay", ())
        self.root_window = bind(self.lib, "XDefaultRootWindow", (), c.c_ulong)
        self.grab_key = bind(self.lib, "XGrabKey", (c.c_int, c.c_uint, c.c_ulong, c.c_int, c.c_int, c.c_int))
        self.ungrab_key = bind(self.lib, "XUngrabKey", (c.c_int, c.c_uint, c.c_ulong))
        self.set_background = bind(self.lib, "XSetWindowBackground", (c.c_ulong, c.c_ulong))
        self.clear_window = bind(self.lib, "XClearWindow", (c.c_ulong,))
        self.atom = bind(self.lib, "XInternAtom", (c.c_char_p, c.c_int), c.c_ulong)
        self.send_event = bind(self.lib, "XSendEvent", (c.c_ulong, c.c_int, c.c_long, c.c_void_p))
        self.create_gc = bind(self.lib, "XCreateGC", (c.c_ulong, c.c_ulong, c.c_void_p), c.c_void_p)
        self.free_gc = bind(self.lib, "XFreeGC", (c.c_void_p,))
        self.foreground = bind(self.lib, "XSetForeground", (c.c_void_p, c.c_ulong))
        self.fill = bind(self.lib, "XFillRectangle",
                         (c.c_ulong, c.c_void_p, c.c_int, c.c_int, c.c_uint, c.c_uint))
        self.key = bind(xtst, "XTestFakeKeyEvent", (c.c_uint, c.c_int, c.c_ulong))
        self.move = bind(xtst, "XTestFakeMotionEvent", (c.c_int, c.c_int, c.c_int, c.c_ulong))
        self.button = bind(xtst, "XTestFakeButtonEvent", (c.c_uint, c.c_int, c.c_ulong))
        self.get_image = bind(
            self.lib, "XGetImage",
            (c.c_ulong, c.c_int, c.c_int, c.c_uint, c.c_uint, c.c_ulong, c.c_int),
            c.POINTER(XImage),
        )
        self.destroy_image = self.lib.XDestroyImage
        self.destroy_image.argtypes = (c.POINTER(XImage),)
        self.destroy_image.restype = c.c_int

    def keys(self, *keys):
        codes = [self.keycode(self.display, self.keysym(key.encode())) for key in keys]
        assert all(codes), keys
        for code in codes:
            self.key(self.display, code, 1, 0)
        for code in reversed(codes):
            self.key(self.display, code, 0, 0)
        self.sync(self.display, 0)

    @contextmanager
    def occupy_control_key(self, key):
        code = self.keycode(self.display, self.keysym(key.encode()))
        root = self.root_window(self.display)
        self.grab_key(self.display, code, 4, root, 0, 1, 1)
        self.sync(self.display, 0)
        try:
            yield
        finally:
            self.ungrab_key(self.display, code, 4, root)
            self.sync(self.display, 0)

    def focus(self, window):
        self.focus_window(self.display, window, 2, 0)
        self.sync(self.display, 0)

    def request_close(self, window):
        storage = (c.c_long * 24)()
        message = ClientMessage.from_buffer(storage)
        message.type = 33
        message.display = self.display
        message.window = window
        message.message_type = self.atom(self.display, b"WM_PROTOCOLS", 0)
        message.format = 32
        message.data[0] = self.atom(self.display, b"WM_DELETE_WINDOW", 0)
        assert self.send_event(self.display, window, 0, 0, c.byref(storage))
        self.sync(self.display, 0)

    def click(self, x, y, button=1):
        self.move(self.display, 0, x, y, 0)
        self.sync(self.display, 0)
        time.sleep(0.04)
        self.button(self.display, button, 1, 0)
        self.sync(self.display, 0)
        time.sleep(0.04)
        self.button(self.display, button, 0, 0)
        self.sync(self.display, 0)

    def drag(self, left, top, right, bottom):
        self.move(self.display, 0, left, top, 0)
        self.button(self.display, 1, 1, 0)
        self.sync(self.display, 0)
        self.move(self.display, 0, right, bottom, 0)
        self.sync(self.display, 0)
        self.button(self.display, 1, 0, 0)
        self.sync(self.display, 0)

    def scroll_down(self, x, y):
        self.move(self.display, 0, x, y, 0)
        for _ in range(16):
            self.button(self.display, 5, 1, 0)
            self.button(self.display, 5, 0, 0)
        self.sync(self.display, 0)
        time.sleep(0.25)

    def wheel(self, x, y, count=1, button=4):
        self.move(self.display, 0, x, y, 0)
        self.sync(self.display, 0)
        time.sleep(0.04)
        for _ in range(count):
            self.button(self.display, button, 1, 0)
            self.button(self.display, button, 0, 0)
        self.sync(self.display, 0)

    def ctrl_wheel(self, x, y, count=1, button=5):
        code = self.keycode(self.display, self.keysym(b"Control_L"))
        assert code
        self.move(self.display, 0, x, y, 0)
        self.key(self.display, code, 1, 0)
        self.sync(self.display, 0)
        time.sleep(0.04)
        try:
            for _ in range(count):
                self.button(self.display, button, 1, 0)
                self.button(self.display, button, 0, 0)
            self.sync(self.display, 0)
        finally:
            self.key(self.display, code, 0, 0)
            self.sync(self.display, 0)

    def window_alpha(self, window, rel_x, rel_y):
        image = self.get_image(self.display, window, rel_x, rel_y, 1, 1, 0xFFFFFFFF, 2)
        assert image, (window, rel_x, rel_y)
        try:
            assert image.contents.depth == 32 and image.contents.bits_per_pixel == 32, (
                image.contents.depth, image.contents.bits_per_pixel,
            )
            pixel = c.cast(image.contents.data, c.POINTER(c.c_uint32))[0]
            return (pixel >> 24) & 0xFF
        finally:
            self.destroy_image(image)

    def background(self, rgb):
        root = self.root_window(self.display)
        self.set_background(self.display, root, rgb)
        self.clear_window(self.display, root)
        self.sync(self.display, 0)

    def scroll_fixture(self, offset):
        root = self.root_window(self.display)
        gc = self.create_gc(self.display, root, 0, None)
        for y in range(0, 100, 4):
            for x in range(0, 140, 4):
                row = (y + offset) // 4
                color = ((row * 10007 + x * x * 31337) ^ (x * row * 46273)) & 0xFFFFFF
                self.foreground(self.display, gc, color)
                self.fill(self.display, root, gc, 440 + x, 200 + y, 4, 4)
        self.free_gc(self.display, gc)
        self.sync(self.display, 0)


class Tray:
    def __init__(self):
        self.connection = Gio.bus_get_sync(Gio.BusType.SESSION)
        self.address = None
        self.connection.register_object(
            "/StatusNotifierWatcher", Gio.DBusNodeInfo.new_for_xml(WATCHER_XML).interfaces[0],
            self.register_item, self.get_property, None,
        )
        assert self.call(
            "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "RequestName", GLib.Variant("(su)", (WATCHER, 0)),
        ) == (1,)

    def call(self, service, path, interface, method, args):
        return self.connection.call_sync(
            service, path, interface, method, args, None, Gio.DBusCallFlags.NONE, 3000, None,
        ).unpack()

    def register_item(self, connection, sender, path, interface, name, params, invocation):
        assert name == "RegisterStatusNotifierItem"
        (item,) = params.unpack()
        self.address = (sender, item) if item.startswith("/") else (item, "/StatusNotifierItem")
        invocation.return_value(GLib.Variant("()", ()))

    def get_property(self, connection, sender, path, interface, prop):
        if prop == "IsStatusNotifierHostRegistered":
            return GLib.Variant("b", True)
        return GLib.Variant("i", 0)

    def menu_items(self):
        service, path = self.address
        (menu_path,) = self.call(service, path, "org.freedesktop.DBus.Properties", "Get",
                                 GLib.Variant("(ss)", (ITEM, "Menu")))
        _, (_, _, children) = self.call(service, menu_path, MENU, "GetLayout",
                                       GLib.Variant("(iias)", (0, -1, ["label", "enabled"])))
        pending = list(children)
        items = []
        while pending:
            number, props, subchildren = pending.pop(0)
            items.append((number, props))
            pending = list(subchildren) + pending
        return menu_path, items

    def activate(self, label):
        service, _ = self.address
        menu_path, items = self.menu_items()
        item, = [number for number, props in items if props.get("label") == label and props.get("enabled", True)]
        self.call(service, menu_path, MENU, "Event",
                  GLib.Variant("(isvu)", (item, "clicked", GLib.Variant("i", 0), 0)))


def titled_window(title):
    # X11 窗口在枚举子树时可能刚好销毁，此时重新读取整棵树。
    for _ in range(4):
        tree = subprocess.run(["xwininfo", "-root", "-tree"], capture_output=True, text=True)
        if tree.returncode == 0 or not any(
            error in tree.stderr for error in ("Bad Drawable", "Bad Window")
        ):
            break
        time.sleep(0.025)
    tree.check_returncode()
    pattern = (
        r'\b(0x[\da-f]+)\s+"' + re.escape(title) + r'(?: #\d+)?"'
        if title in (PIN_TITLE, PIN_EDIT_BAR_TITLE, PIN_ADJUSTMENTS_TITLE)
        else r'\b(0x[\da-f]+)\s+"' + re.escape(title) + '"'
    )
    match = re.search(pattern, tree.stdout)
    if match is None:
        return None
    window = int(match[1], 16)
    info = subprocess.run(["xwininfo", "-id", str(window)], capture_output=True, text=True)
    if info.returncode != 0:
        return None
    geometry = info.stdout
    if "Map State: IsViewable" not in geometry:
        return None
    bounds = tuple(int(re.search(key + r":\s*(-?\d+)", geometry)[1])
                   for key in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"))
    return window, bounds


def set_clipboard(target, data):
    subprocess.run(["xclip", "-selection", "clipboard", "-in", "-target", target],
                   input=data, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)


def get_clipboard(target):
    return subprocess.check_output(
        ["xclip", "-selection", "clipboard", "-out", "-target", target], timeout=3,
    )


def clipboard_png():
    result = subprocess.run(
        ["xclip", "-selection", "clipboard", "-out", "-target", "image/png"],
        capture_output=True, timeout=3,
    )
    return result.stdout if result.returncode == 0 and result.stdout.startswith(b"\x89PNG\r\n\x1a\n") else None


def decode_png(data):
    pixbuf = pixbuf_png(data)
    return (pixbuf.get_width(), pixbuf.get_height()), pixbuf.get_pixels()[:3]


def pixbuf_png(data):
    loader = GdkPixbuf.PixbufLoader.new_with_type("png")
    loader.write(data)
    loader.close()
    return loader.get_pixbuf()

CAPTURE_CORE_BAR_MAX_W = 548
CAPTURE_UNDO_CLUSTER_W = 64
CAPTURE_ROW1_OFFSET = {
    "shapes": 21,
    "brushes": 53,
    "arrow": 84,
    "text": 114,
    "mosaic": 144,
    "object": 174,
    "eraser": 204,
    "style": 234,
    "pin": 267,
    "recognize": 300,
    "longshot": 333,
    "record": 363,
    "edit": 393,
    "save": 423,
    "cancel": 452,
    "copy": 501,
}


def capture_toolbar_rect(
    sel_right,
    sel_bottom,
    sel_top,
    win_w,
    win_h,
    has_history=False,
    subbar=False,
    scale=1.0,
):
    bar_w = min(CAPTURE_CORE_BAR_MAX_W, win_w / scale - 16)
    anchor_x = max(8, min(sel_right / scale - bar_w, win_w / scale - bar_w - 8))
    bar_h = 78 if subbar else 40
    below = sel_bottom / scale + bar_h + 16 <= win_h / scale
    bar_y = (sel_bottom / scale + 8) if below else max(8, sel_top / scale - bar_h - 8)
    undo_w = CAPTURE_UNDO_CLUSTER_W if has_history else 0
    return round(anchor_x), round(bar_y), round(bar_w), round(bar_h), round(undo_w)


def capture_toolbar_left(anchor_x, has_history=False):
    undo_w = CAPTURE_UNDO_CLUSTER_W if has_history else 0
    return round(max(8, anchor_x - undo_w))


def capture_row1_xy(anchor_x, bar_y, name, scale=1.0, has_history=False):
    undo_w = CAPTURE_UNDO_CLUSTER_W if has_history else 0
    toolbar_left = max(8, anchor_x - undo_w)
    core_x = toolbar_left + undo_w
    if name == "undo":
        return round((toolbar_left + 20) * scale), round((bar_y + 20) * scale)
    if name == "redo":
        return round((toolbar_left + 50) * scale), round((bar_y + 20) * scale)
    return round((core_x + CAPTURE_ROW1_OFFSET[name]) * scale), round((bar_y + 20) * scale)


def _capture_recognize_popup_origin(anchor_x, bar_y, bar_h, undo_w=0, scale=1.0, win_h=800, win_w=1280):
    toolbar_left = max(8, anchor_x - undo_w)
    popup_x = max(8, min(win_w / scale - 120 - 8, toolbar_left + undo_w + CAPTURE_ROW1_OFFSET["recognize"] - 60))
    below = (bar_y + bar_h + 108 + 14) <= (win_h / scale)
    popup_y = (bar_y + bar_h + 6) if below else max(8, bar_y - 108 - 6)
    return popup_x, popup_y


def capture_recognize_popup_xy(anchor_x, bar_y, bar_w, bar_h, item_index, undo_w=0, scale=1.0, win_h=800, win_w=1280):
    popup_x, popup_y = _capture_recognize_popup_origin(
        anchor_x, bar_y, bar_h, undo_w=undo_w, scale=scale, win_h=win_h, win_w=win_w,
    )
    return round((popup_x + 60) * scale), round((popup_y + 21 + item_index * 34) * scale)


def capture_recognize_popup_probe_xy(anchor_x, bar_y, bar_w, bar_h, item_index=0, undo_w=0, scale=1.0, win_h=800, win_w=1280):
    popup_x, popup_y = _capture_recognize_popup_origin(
        anchor_x, bar_y, bar_h, undo_w=undo_w, scale=scale, win_h=win_h, win_w=win_w,
    )
    return round((popup_x + 10) * scale), round((popup_y + 21 + item_index * 34) * scale)


def is_dark_capture_bar(pixel_bytes):
    return bool(pixel_bytes) and all(channel <= 52 for channel in pixel_bytes[:3])


def find_bar_color(x, y, width, height, target_rgb):
    rx, ry = round(x), round(y)
    region = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), rx, ry, round(width), round(height))
    if not region:
        return None
    pixels = region.get_pixels()
    stride = region.get_rowstride()
    channels = region.get_n_channels()
    for row in range(region.get_height()):
        base = row * stride
        for col in range(region.get_width()):
            offset = base + col * channels
            if pixels[offset:offset + 3] == target_rgb:
                return rx + col + 2, ry + row + 2
    return None



def save_failure_frame():
    directory = os.environ.get("CLIPPY_SLINT_QA_ARTIFACTS")
    if directory:
        root = Gdk.get_default_root_window()
        pixbuf = Gdk.pixbuf_get_from_window(root, 0, 0, root.get_width(), root.get_height())
        pixbuf.savev(str(Path(directory) / "slint-x11-failure.png"), "png", [], [])


def save_qa_window(name, bounds):
    directory = os.environ.get("CLIPPY_SLINT_QA_ARTIFACTS")
    if directory:
        pixbuf = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), *bounds)
        pixbuf.savev(str(Path(directory) / name), "png", [], [])


def rgba_png():
    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

    pixels = bytes((255, 0, 0, 128, 0, 128, 255, 0))
    header = struct.pack(">IIBBBBB", 2, 1, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(b"\0" + pixels)) + chunk(b"IEND", b"")


def run(binary, root):
    tray = Tray()
    desktop = Desktop()
    target = Gtk.Window(title="Slint Paste Target")
    target.set_default_size(360, 80)
    entry = Gtk.Entry()
    target.add(entry)
    target.show_all()
    entry.grab_focus()
    target_id = GdkX11.X11Window.get_xid(target.get_window())
    env = dict(os.environ, XDG_DATA_HOME=str(root / "data"), XDG_CONFIG_HOME=str(root / "config"),
               XDG_PICTURES_DIR=str(root / "Pictures"), NO_AT_BRIDGE="1")
    data_dir = root / "data" / "com.clippy.qa.slint"
    data_dir.mkdir(parents=True, mode=0o700)
    theme = os.environ.get("CLIPPY_SLINT_QA_THEME", "light")
    # 自动粘贴在全链路用例中显式开启，普通 QA 安装仍使用首次启动默认值。
    (data_dir / "config.json").write_text(json.dumps({
        "auto_paste": True, "max_history": 200, "storage_mode": "disk", "theme": theme,
        "global_shortcut": "Ctrl+Alt+Shift+J", "capture_shortcut": "Ctrl+Alt+Shift+K",
        "screenshot_save_dir": str(root / "shots"), "screenshot_filename_template": "fixture.png",
    }))
    process = subprocess.Popen([binary], env=env)

    def rows():
        assert process.poll() is None, "QA application exited"
        database = data_dir / "clips.db"
        if not database.exists():
            return []
        with sqlite3.connect(f"file:{database}?mode=ro", uri=True) as connection:
            try:
                return connection.execute(
                    "SELECT content_type, text_content, html_content FROM clips ORDER BY use_order"
                ).fetchall()
            except sqlite3.OperationalError as error:
                if "no such table" not in str(error):
                    raise
                return []

    def panel():
        return wait_for(lambda: titled_window(TITLE), "clipboard panel never appeared")

    def panel_width(width):
        def match():
            window = titled_window(TITLE)
            return window if window and window[1][2:] == (width, 500) else None

        return wait_for(match, f"clipboard panel did not resize to {width}×500")

    def preview_pixels(box):
        x, y, width, _ = box
        root_window = Gdk.get_default_root_window()
        image = Gdk.pixbuf_get_from_window(root_window, x + width - 308, y + 152, 218, 1)
        if image is None:
            return False
        pixels = image.get_pixels()
        background = (38, 42, 50) if theme == "dark" else (241, 241, 246)
        red_sample = tuple((bg + rgba) // 2 for bg, rgba in zip(background, (255, 0, 0)))
        return all(abs(actual - expected) < 19 for actual, expected in zip(pixels[:3], red_sample)) and all(
            abs(actual - expected) < 12 for actual, expected in zip(pixels[-3:], background)
        )

    def row_thumbnail(box, *, top=119, height=1):
        x, y, _, _ = box
        sample = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x + 22, y + top, 1, height)
        if sample:
            pixels = sample.get_pixels()
            for offset in range(0, len(pixels), sample.get_rowstride()):
                red, green, blue = pixels[offset:offset + 3]
                if red - max(green, blue) >= 90 and red > 120:
                    return True
        return False

    def painted_pixels(x, y, width, height):
        image = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x, y, width, height)
        pixels, stride, channels = image.get_pixels(), image.get_rowstride(), image.get_n_channels()
        return [
            [pixels[offset:offset + 3]
             for offset in range(row * stride, row * stride + width * channels, channels)]
            for row in range(height)
        ]

    def text_point(pixels, color, start=0):
        return next(((column, row) for row in range(start, len(pixels))
                     for column, pixel in enumerate(pixels[row])
                     if max(abs(a - b) for a, b in zip(pixel, color)) <= 28), None)

    def wait_for_code_palette(x, y, width, height, json_code=False):
        if theme == "dark":
            subject, literal = ("a9e1bd" if json_code else "f4a9dd"), "f6d37b"
        else:
            subject, literal = ("1f6744" if json_code else "86206a"), "825017"
        primary = bytes.fromhex(subject)
        expected = {primary, bytes.fromhex(literal)}
        def rendered():
            hits = {}
            for row, line in enumerate(painted_pixels(x, y, width, height)):
                for column, pixel in enumerate(line):
                    if pixel in expected:
                        hits.setdefault(pixel, (x + column, y + row))
            return hits[primary] if expected <= hits.keys() else None

        return wait_for(rendered, "native code did not render the theme's syntax colors")

    def copy_last_table_cell(x, header_y, expected):
        header_color = bytes.fromhex("262a32" if theme == "dark" else "f1f1f6")
        foreground = bytes.fromhex("ecedf1" if theme == "dark" else "1c1d22")
        left, top = x - 32, header_y - 6
        sample_width, sample_height = 62, 88

        def table_pixels():
            return painted_pixels(left, top, sample_width, sample_height)

        def painted_header():
            pixels = table_pixels()
            return pixels if header_color in pixels[6] else None

        before = wait_for(painted_header, "native table header did not appear")
        desktop.move(desktop.display, 0, x, header_y, 0)
        for _ in range(20):
            desktop.button(desktop.display, 7, 1, 0)
            desktop.button(desktop.display, 7, 0, 0)
        desktop.sync(desktop.display, 0)

        def scrolled_body_point():
            pixels = table_pixels()
            if pixels == before:
                return None
            header_bottom = max((row for row, line in enumerate(pixels) if header_color in line), default=0)
            point = text_point(pixels, foreground, header_bottom + 1)
            return (left + point[0], top + point[1]) if point else None

        # 按真实表格行定位，避免系统字体改变行高后点中表头或空白。
        desktop.click(*wait_for(scrolled_body_point, "the scrolled table body did not paint"))
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == expected,
                 f"native table did not select and copy {expected}")

    def check_titlebar(bounds, name, color=None):
        x, y, width, _ = bounds
        expected = bytes.fromhex(color or ("20232a" if theme == "dark" else "ffffff"))

        def correct_color():
            pixel = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x + width // 2, y + 8, 1, 1)
            return pixel and pixel.get_pixels()[:3] == expected

        wait_for(correct_color, f"{name} did not use the shared {theme} titlebar")
        save_qa_window(f"{name}-{theme}.png", bounds)

    def search(word):
        desktop.keys("Control_L", "f")
        desktop.keys("Control_L", "a")
        for letter in word:
            desktop.keys(letter)
        # 输入事件和 SQLite 返回跨两个线程，等查询结果进入页面再点击。
        time.sleep(0.25)

    def wait_for_single_search_result(box):
        x, y, _, _ = box

        def result_drawn():
            strip = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x + 1, y + 82, 8, 119)
            if strip is None:
                return False
            pixels = strip.get_pixels()
            stride = strip.get_rowstride()

            def pixel(column, row):
                start = row * stride + column * 3
                return pixels[start:start + 3]

            # 搜索栏下方只有一条结果时，第一个分隔线可见，第二个位置是空白区。
            return pixel(0, 0) != pixel(7, 0) and pixel(7, 41) != pixel(7, 118)

        wait_for(result_drawn, "the single history search result was not rendered")

    def launcher_search(word):
        desktop.keys("Control_L", "a")
        for letter in word:
            desktop.keys("space" if letter == " " else letter)

    def close():
        panel_id, _ = panel()
        desktop.focus(panel_id)
        for _ in range(4):
            desktop.keys("Escape")
            time.sleep(0.08)
            if not titled_window(TITLE):
                break
        wait_for(lambda: not titled_window(TITLE), "panel never closed")

    def select_area(near_bottom=False):
        overlay, (x, y, width, height) = wait_for(
            lambda: titled_window(CAPTURE_TITLE), "screenshot overlay never appeared",
        )
        desktop.focus(overlay)
        top = height - 120 if near_bottom else 200
        desktop.drag(x + 440, y + top, x + 580, y + top + 100)
        toolbar_left, toolbar_top, toolbar_width, _, _ = capture_toolbar_rect(
            580, top + 100, top, width, height,
        )
        toolbar_left += x
        toolbar_top += y

        def toolbar_visible():
            pixel = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), toolbar_left + 4, toolbar_top + 20, 1, 1)
            return pixel and is_dark_capture_bar(pixel.get_pixels())

        wait_for(toolbar_visible, "selection toolbar did not appear beside the selected region")
        chip_top = toolbar_top - 26 if near_bottom else y + top - 26

        def dimensions_visible():
            pixel = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x + 444, chip_top + 11, 1, 1)
            return pixel and is_dark_capture_bar(pixel.get_pixels())

        wait_for(dimensions_visible, "the toolbar obscured the selection dimensions")
        if near_bottom:
            save_qa_window("capture-bottom-toolbar.png", (x, y, width, height))
        return toolbar_left, toolbar_top, toolbar_width

    def click_capture_action(toolbar, index, has_history=False):
        x, y, width = toolbar
        mapping = {
            0: "copy",
            1: "save",
            2: "edit",
            3: "longshot",
            4: "record",
            5: "shapes",
            6: "undo",
            7: "cancel",
            8: "redo",
        }
        if index in mapping:
            name = mapping[index]
            desktop.click(*capture_row1_xy(x, y, name, has_history=has_history or name in ("undo", "redo")))
        elif index == 9:
            desktop.click(*capture_row1_xy(x, y, "eraser", has_history=True))
            time.sleep(0.06)
            desktop.click(capture_toolbar_left(x, True) + 34, y + 58)
        else:
            raise ValueError(f"Unsupported capture action index: {index}")

    try:
        wait_for(lambda: tray.address, "no tray registration")
        assert not titled_window(TITLE), "tray-only startup opened a window"
        tray.activate("Open Clipboard")
        _, box = panel()
        assert box[2:] == (380, 500), box
        close()
        print("PASS tray registration, menu and window lifecycle", flush=True)

        tray.activate("Settings")
        _, (x, y, width, height) = wait_for(lambda: titled_window(SETTINGS_TITLE), "settings window never appeared")
        assert (width, height) == (780, 620), (width, height)
        desktop.click(x + width - 28, y + 26)
        wait_for(lambda: not titled_window(SETTINGS_TITLE), "settings titlebar close did not close the window")
        print("PASS settings window has its own size and native titlebar close", flush=True)

        tray.activate("Actions")
        launcher_id, bounds = wait_for(lambda: titled_window(LAUNCHER_TITLE), "tray launcher never appeared")
        assert bounds[2:] == (640, 520), bounds
        desktop.focus(launcher_id)
        launcher_search("missingaction")
        desktop.keys("Return")
        assert titled_window(LAUNCHER_TITLE), "an empty search ran a command"
        launcher_search("settings")
        desktop.keys("Return")
        settings_id, _ = wait_for(lambda: titled_window(SETTINGS_TITLE), "launcher did not open settings")
        wait_for(lambda: not titled_window(LAUNCHER_TITLE), "launcher stayed open after choosing settings")
        desktop.request_close(settings_id)
        wait_for(lambda: not titled_window(SETTINGS_TITLE), "launcher settings did not close")

        set_clipboard("UTF8_STRING", TEXT.encode())
        assert get_clipboard("UTF8_STRING").decode() == TEXT
        try:
            wait_for(lambda: ("text", TEXT, None) in rows(), "Unicode did not reach the history")
        except AssertionError:
            print(f"History fixture rows: {rows()!r}", file=sys.stderr)
            raise
        set_clipboard("text/html", HTML)
        wait_for(lambda: ("html", "rich-qa", HTML.decode()) in rows(), "HTML did not reach the history")
        set_clipboard("image/png", rgba_png())
        wait_for(lambda: ("image", None, None) in rows(), "transparent PNG did not reach the history")
        with sqlite3.connect(data_dir / "clips.db") as connection:
            png, = connection.execute("SELECT image_data FROM clips WHERE content_type='image'").fetchone()
            loader = GdkPixbuf.PixbufLoader.new_with_type("png")
            loader.write(png)
            loader.close()
            assert loader.get_pixbuf().get_pixels()[:8] == bytes((255, 0, 0, 128, 0, 128, 255, 0))
        set_clipboard("UTF8_STRING", OTHER.encode())
        wait_for(lambda: ("text", OTHER, None) in rows(), "second text did not reach the history")

        tray.activate("Open Clipboard")
        panel_id, compact_bounds = panel_width(380)
        x, y, _, _ = compact_bounds
        desktop.focus(panel_id)
        wait_for(lambda: row_thumbnail(compact_bounds), "transparent PNG thumbnail did not appear in the list")
        save_qa_window("history-list-thumbnail.png", compact_bounds)
        desktop.click(x + 356, y + 42)
        time.sleep(0.15)
        save_qa_window("history-row-actions-all.png", compact_bounds)
        desktop.click(x + 356, y + 42)
        desktop.click(x + 120, y + 42, button=3)
        time.sleep(0.15)
        desktop.click(x + 294, y + 42)
        def other_fav():
            with sqlite3.connect(data_dir / "clips.db") as conn:
                row = conn.execute("SELECT is_favorite FROM clips WHERE text_content = ?", (OTHER,)).fetchone()
                return row[0] if row else None
        wait_for(lambda: other_fav() == 1, "right-click overlay Favorite icon did not toggle favorite")
        desktop.click(x + 294, y + 42)
        wait_for(lambda: other_fav() == 0, "right-click overlay Favorite icon did not unfavorite")
        desktop.click(x + 356, y + 42)
        desktop.keys("Tab")
        panel_width(780)
        desktop.keys("Tab")
        panel_width(380)
        desktop.keys("Tab")
        _, expanded = panel_width(780)
        desktop.keys("Down")
        wait_for(lambda: preview_pixels(expanded), "preview did not render the transparent PNG")
        if os.environ.get("CLIPPY_SLINT_QA_ARTIFACTS"):
            x, y, width, height = expanded
            preview = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x, y, width, height)
            preview.savev(str(Path(os.environ["CLIPPY_SLINT_QA_ARTIFACTS"]) / "slint-history-image-preview.png"), "png", [], [])

        desktop.keys("Down")
        x, y, width, height = expanded
        time.sleep(0.2)
        desktop.click(x + width - 330, y + 57)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == "rich-qa",
                 "rich preview did not allow selecting and copying text")
        save_qa_window("slint-history-rich-preview.png", expanded)
        wait_for(lambda: ("text", "rich-qa", None) in rows(), "rich selection did not reach clipboard history")
        time.sleep(0.1)
        desktop.keys("Escape")
        panel_width(380)
        desktop.keys("Tab")
        panel_width(780)
        desktop.click(x + width - 330, y + 57)
        desktop.keys("Control_L", "k")
        launcher_id, _ = wait_for(lambda: titled_window(LAUNCHER_TITLE), "Ctrl+K did not reach the launcher from preview text")
        desktop.focus(launcher_id)
        desktop.keys("Escape")
        wait_for(lambda: not titled_window(LAUNCHER_TITLE), "launcher did not close from preview")
        assert panel_width(780)[0] == panel_id, "opening the launcher replaced the preview"
        desktop.focus(panel_id)
        time.sleep(0.1)
        desktop.keys("Escape")
        panel_width(380)
        desktop.keys("Tab")
        _, (x, y, width, height) = panel_width(780)
        # 历史可能因上一次复制重排。搜索固定夹具来核对侧栏复制仍跟随当前选项。
        search("needle")
        desktop.click(x + 52, y + 79)
        assert not row_thumbnail((x, y, width, height)), "image thumbnail followed a text-only search"
        time.sleep(0.2)
        save_qa_window("slint-history-text-preview.png", (x, y, width, height))
        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(x + width - 350, y + 57)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == TEXT,
                 "side panel plain text selection did not copy the selected Unicode row")
        assert entry.get_text() == "", "Preview selection injected paste input"

        set_clipboard("UTF8_STRING", SENSITIVE.encode())
        wait_for(lambda: ("text", SENSITIVE, None) in rows(), "sensitive fixture did not reach the history")
        search("synthetic")
        desktop.click(x + 52, y + 79)
        desktop.keys("Shift_L", "Tab")
        set_clipboard("UTF8_STRING", OTHER.encode())
        time.sleep(0.2)
        desktop.click(x + width - 200, y + 120)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        time.sleep(0.15)
        assert get_clipboard("UTF8_STRING").decode() == OTHER, "protected preview leaked sensitive content"
        desktop.click(x + 52, y + 79)

        table_html = ("<table><tr><th colspan='6'>Native table</th></tr><tr>"
                      "<td>tabqaleft</td> <td>celltwo</td> <td>cellthree</td> "
                      "<td>cellfour</td> <td>cellfive</td> <td>tabqaright</td></tr></table>")
        set_clipboard("text/html", table_html.encode())
        wait_for(lambda: any(row[2] == table_html for row in rows()), "table HTML did not reach history")
        search("tabqaleft")
        wait_for_single_search_result((x, y, width, height))
        desktop.click(x + 52, y + 79)
        copy_last_table_cell(x + width - 62, y + 55, "tabqaright")
        save_qa_window("table-html-scroll.png", (x, y, width, height))

        rust_code = 'fn nqacodepreview() {\n    let count = 42;\n\t// 中文 <tag>\n\n}\n'
        set_clipboard("UTF8_STRING", rust_code.encode())
        wait_for(lambda: ("text", rust_code, None) in rows(), "code did not reach the history")
        desktop.click(x + 76, y + 20)
        search("nqacodepreview")
        wait_for_single_search_result((x, y, width, height))
        desktop.click(x + 52, y + 79)
        code_point = wait_for_code_palette(x + 410, y + 48, 345, 125)
        save_qa_window("code-history.png", (x, y, width, height))
        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(*code_point)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == rust_code,
                 "selected code did not preserve the original whitespace and Unicode")
        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(x + 52, y + 79)
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == rust_code,
                 "row Ctrl+C changed the original code")
        desktop.click(x + width - 24, y + 25)
        panel_width(380)
        close()
        print("PASS history preview resize, Unicode/HTML/image selection, protected row and close", flush=True)
        print("PASS visible history PNG thumbnail and text-only search", flush=True)

        tray.activate("Actions")
        launcher_id, _ = wait_for(lambda: titled_window(LAUNCHER_TITLE), "clipboard image launcher never appeared")
        desktop.focus(launcher_id)
        launcher_search("image")
        desktop.keys("Down")
        desktop.keys("Up")
        desktop.keys("Return")
        _, image_text_bounds = wait_for(lambda: titled_window(IMAGE_TEXT_TITLE), "launcher did not open image analysis")
        wait_for(lambda: not titled_window(LAUNCHER_TITLE), "launcher stayed open after beginning image analysis")
        check_titlebar(image_text_bounds, "image-text")
        image_x, image_y, image_width, _ = image_text_bounds
        desktop.click(image_x + image_width - 28, image_y + 26)
        wait_for(lambda: not titled_window(IMAGE_TEXT_TITLE), "image analysis did not close")

        tray.activate("Open Clipboard")
        history_id, (x, y, _, _) = panel_width(380)
        desktop.focus(history_id)
        search("needle")
        desktop.click(x + 48, y + 81)
        desktop.keys("Control_L", "k")
        launcher_id, _ = wait_for(lambda: titled_window(LAUNCHER_TITLE), "Ctrl+K did not open the launcher")
        desktop.focus(launcher_id)
        launcher_search("ocr")
        desktop.keys("Return")
        assert not titled_window(IMAGE_TEXT_TITLE), "text selection unexpectedly loaded a different image"
        desktop.keys("Escape")
        wait_for(lambda: not titled_window(LAUNCHER_TITLE), "Escape did not dismiss the launcher")
        assert panel()[0] == history_id, "dismissing the launcher replaced clipboard history"
        desktop.focus(history_id)
        desktop.keys("Control_L", "k")
        launcher_id, _ = wait_for(lambda: titled_window(LAUNCHER_TITLE), "launcher did not reopen")
        desktop.focus(launcher_id)
        launcher_search("codec")
        desktop.keys("Return")
        tools_id, tools_bounds = wait_for(lambda: titled_window(TOOLS_TITLE), "launcher did not open the text tools")
        x, y, width, height = tools_bounds
        desktop.focus(tools_id)
        check_titlebar(tools_bounds, "text-tools")

        def select_text_pane(left, expected):
            desktop.click(x + (80 if left else width // 2 + 80), y + 159)
            desktop.keys("Control_L", "a")
            desktop.keys("Control_L", "c")
            wait_for(lambda: get_clipboard("UTF8_STRING").decode() == expected,
                     f"text tools did not expose the expected {'source' if left else 'result'}")

        select_text_pane(True, TEXT)
        sample = '{"mode":"local","version":2}'
        set_clipboard("UTF8_STRING", sample.encode())
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "v")
        desktop.click(x + 81, y + height - 55)
        desktop.keys("Down")
        desktop.keys("Down")
        desktop.keys("Return")
        desktop.keys("Tab")
        desktop.keys("Return")
        json_point = wait_for_code_palette(x + width // 2 + 20, y + 137, width // 2 - 35, 110, json_code=True)
        desktop.click(*json_point)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == json.dumps(json.loads(sample), indent=2),
                 "highlighted JSON did not preserve formatted clipboard data")

        set_clipboard("UTF8_STRING", b"# Native markup\n\n**bold QA** and `code`.")
        desktop.click(x + 80, y + 159)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "v")
        desktop.click(x + 81, y + height - 55)
        desktop.keys("Up")
        desktop.keys("Return")
        desktop.keys("Tab")
        desktop.keys("Return")
        result_x, result_y = x + width // 2 + 20, y + 132
        result_width = width // 2 - 36
        code_border = bytes.fromhex("2a2e37" if theme == "dark" else "e5e7ec")
        result_color = bytes.fromhex("ecedf1" if theme == "dark" else "1c1d22")

        def painted_markdown():
            pixels = painted_pixels(result_x, result_y, result_width, 74)
            if any(row.count(code_border) > result_width // 2 for row in pixels):
                return None
            return text_point(pixels, result_color)

        px, py = wait_for(painted_markdown, "Markdown did not replace the previous code preview")
        desktop.click(result_x + px, result_y + py)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == "Native markup\nbold QA and code.",
                 "native Markdown did not preserve selection across paragraphs")
        save_qa_window("text-tools-markdown.png", tools_bounds)

        markdown_table = ("| mdqaleft | Head2 | Head3 | Head4 | Head5 | mdqaright |\n"
                          "| --- | ---: | :---: | --- | --- | --- |\n"
                          "| Alpha | 42 | 中 | A | B | Omega |")
        set_clipboard("UTF8_STRING", markdown_table.encode())
        desktop.click(x + 80, y + 159)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "v")
        desktop.click(x + 81, y + height - 55)
        desktop.keys("Return")
        desktop.keys("Tab")
        desktop.keys("Return")
        copy_last_table_cell(x + width - 65, y + 143, "Omega")
        save_qa_window("table-markdown-scroll.png", tools_bounds)
        print("PASS native HTML and Markdown tables scroll horizontally and copy a selected cell", flush=True)

        typescript = 'const count: number = 42;\n\tconst label = "中文 <tag>";\n'
        fenced = "```typescript\n" + typescript + "```"
        set_clipboard("UTF8_STRING", fenced.encode())
        desktop.click(x + 80, y + 159)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "v")
        desktop.click(x + 81, y + height - 55)
        desktop.keys("Return")
        desktop.keys("Tab")
        desktop.keys("Return")
        code_point = wait_for_code_palette(x + width // 2 + 20, y + 137, width // 2 - 35, 110)
        save_qa_window("code-markdown.png", tools_bounds)
        desktop.click(*code_point)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "c")
        wait_for(lambda: get_clipboard("UTF8_STRING").decode() == typescript,
                 "fenced TypeScript selection changed indentation, Unicode or newlines")
        print("PASS native code colors, original copy and selection with Unicode and whitespace", flush=True)

        set_clipboard("UTF8_STRING", b"clippy-b64")
        desktop.click(x + 80, y + 159)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "v")
        desktop.click(x + 81, y + height - 55)
        desktop.keys("Down")
        desktop.keys("Down")
        desktop.keys("Return")
        desktop.keys("Tab")
        desktop.keys("Return")
        select_text_pane(False, "Y2xpcHB5LWI2NA==")

        jwt_sample = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiI0MiIsImlhdCI6MTcwMDAwMDAwMH0.sig"
        set_clipboard("UTF8_STRING", jwt_sample.encode())
        desktop.click(x + 80, y + 159)
        desktop.keys("Control_L", "a")
        desktop.keys("Control_L", "v")
        time.sleep(0.15)
        desktop.click(x + width - 57, y + height - 55)
        set_clipboard("UTF8_STRING", b"")
        desktop.click(x + width // 2 + 48, y + height - 93)
        wait_for(
            lambda: '"sub": "42"' in get_clipboard("UTF8_STRING").decode(errors="replace"),
            "smart suggestion JWT decode did not produce decoded payload",
        )
        print("PASS local codec suite, Base64 encode, smart suggestion and JWT decode", flush=True)

        with sqlite3.connect(data_dir / "clips.db") as connection:
            connection.execute(
                "INSERT INTO translation_history "
                "(provider, source_language, target_language, source_hash, source_text, translated_text, created_at) "
                "VALUES ('libretranslate', 'en', 'zh-CN', 'qa-translation', ?, ?, ?)",
                ("History source", "历史译文", int(time.time())),
            )
        desktop.click(x + width - 78, y + 78)
        time.sleep(0.25)
        desktop.click(x + 100, y + 130)
        select_text_pane(True, "History source")
        select_text_pane(False, "历史译文")
        save_qa_window("text-tools-translation-history.png", tools_bounds)
        desktop.click(x + width - 28, y + 26)
        wait_for(lambda: not titled_window(TOOLS_TITLE), "text tools did not close")
        print("PASS launcher tray and keyboard, search, selection, image analysis and selected text", flush=True)
        print("PASS side-by-side text panes, local formatting and restored translation history", flush=True)
        print("PASS native HTML and Markdown typography with selectable text", flush=True)

        desktop.focus(target_id)
        desktop.keys("Control_L", "Alt_L", "Shift_L", "j")
        panel_id, box = panel()
        desktop.focus(panel_id)
        search("needle")
        wait_for_single_search_result(box)
        x, y, _, _ = box
        desktop.click(x + 50, y + 82)
        desktop.keys("Control_L", "c")
        try:
            wait_for(lambda: get_clipboard("UTF8_STRING").decode() == TEXT,
                     "search and copy did not select Unicode")
        except AssertionError:
            print(f"Clipboard fixture output: {get_clipboard('UTF8_STRING')!r}", file=sys.stderr)
            raise
        assert entry.get_text() == "", "Copy injected paste input"
        close()
        print("PASS global hotkey, Unicode/HTML/PNG history, search and copy-only", flush=True)

        desktop.focus(target_id)
        desktop.keys("Control_L", "Alt_L", "Shift_L", "j")
        panel_id, box = panel()
        desktop.focus(panel_id)
        search("needle")
        wait_for_single_search_result(box)
        desktop.keys("Return")
        wait_for(lambda: not titled_window(TITLE), "panel stayed open after paste")
        # Xvfb 没有窗口管理器，夹具在面板撤下后恢复焦点。
        desktop.focus(target_id)
        wait_for(lambda: entry.get_text() == TEXT, "target did not receive Unicode via Ctrl+V")
        print("PASS automatic paste into the focused GTK application", flush=True)

        third = Gtk.Window(title="Slint Unrelated Window")
        third_entry = Gtk.Entry()
        third.add(third_entry)
        third.show_all()
        third_entry.grab_focus()
        third_id = GdkX11.X11Window.get_xid(third.get_window())
        desktop.focus(target_id)
        desktop.keys("Control_L", "Alt_L", "Shift_L", "j")
        panel_id, box = panel()
        desktop.focus(panel_id)
        search("needle")
        wait_for_single_search_result(box)
        desktop.keys("Return")
        wait_for(lambda: not titled_window(TITLE), "panel stayed open after requesting paste")
        desktop.focus(third_id)
        # 超过应用等待焦点的截止，确认两个输入框都没有收到追加的粘贴。
        deadline = time.monotonic() + 0.6
        while time.monotonic() < deadline:
            while GLib.MainContext.default().pending():
                GLib.MainContext.default().iteration(False)
            time.sleep(0.025)
        assert third_entry.get_text() == "" and entry.get_text() == TEXT
        assert get_clipboard("UTF8_STRING").decode() == TEXT
        third.destroy()
        print("PASS changed focus preserved the copy and suppressed input to both windows", flush=True)

        desktop.background(0x224466)
        desktop.keys("Control_L", "Alt_L", "Shift_L", "k")
        select_area()
        desktop.keys("Return")
        png = wait_for(clipboard_png, "screenshot copy did not publish PNG")
        expected = ((140, 100), bytes.fromhex("224466"))
        assert decode_png(png) == expected, decode_png(png)
        plain_pixels = pixbuf_png(png).get_pixels()
        wait_for(lambda: not titled_window(CAPTURE_TITLE), "overlay stayed open after copy")

        tray.activate("Screenshot")
        select_area()
        overlay, (screen_x, screen_y, _, _) = titled_window(CAPTURE_TITLE)
        screen = Gdk.get_default_root_window()
        inside = Gdk.pixbuf_get_from_window(screen, screen_x + 500, screen_y + 250, 1, 1)
        outside = Gdk.pixbuf_get_from_window(screen, screen_x + 500, screen_y + 150, 1, 1)
        assert inside.get_pixels()[:3] == expected[1]
        assert all(0 < value < original for value, original in zip(outside.get_pixels()[:3], expected[1]))
        desktop.drag(screen_x + 580, screen_y + 300, screen_x + 614, screen_y + 321)
        desktop.drag(screen_x + 508, screen_y + 251, screen_x + 549, screen_y + 266)
        desktop.focus(overlay)
        desktop.keys("Return")
        wait_for(lambda: (data := clipboard_png()) and decode_png(data)[0] == (174, 121),
                 "resized and moved capture did not preserve the new pixel bounds")
        print("PASS capture shade, resize handle, selection drag and exact pixel bounds", flush=True)

        tray.activate("Screenshot")
        click_capture_action(select_area(), 1)
        output = root / "shots" / "fixture.png"
        wait_for(output.is_file, "screenshot file was not committed")
        assert decode_png(output.read_bytes()) == expected
        assert list(output.parent.iterdir()) == [output]
        print("PASS screenshot hotkey and tray, native pixels, crop, clipboard and atomic file", flush=True)

        tray.activate("Screenshot")
        click_capture_action(select_area(near_bottom=True), 7)
        wait_for(lambda: not titled_window(CAPTURE_TITLE), "cancel did not close overlay")
        assert list(output.parent.iterdir()) == [output]
        print("PASS selection toolbar and dimensions stay visible near the bottom edge; cancel preserves the file", flush=True)

        def edited_clipboard():
            png = clipboard_png()
            if png:
                pixbuf = pixbuf_png(png)
                if b"\xff\x3b\x30" in pixbuf.get_pixels():
                    return pixbuf
            return None

        def mark_selection(undo=False):
            tray.activate("Screenshot")
            toolbar = select_area()
            _, (left, top, width, height) = titled_window(CAPTURE_TITLE)
            click_capture_action(toolbar, 5)

            def draw_rectangle():
                desktop.drag(left + 460, top + 220, left + 530, top + 274)

            def border_pixel():
                pixel = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), left + 475, top + 221, 1, 1)
                return pixel.get_pixels()[:3] if pixel else b""

            draw_rectangle()
            wait_for(lambda: border_pixel() == bytes.fromhex("ff3b30"), "selection did not display its rectangle")
            if undo:
                click_capture_action(toolbar, 6, has_history=True)
                wait_for(lambda: border_pixel() == expected[1], "undo did not remove the selection rectangle")
                desktop.keys("Control_L", "Shift_L", "z")
                wait_for(lambda: border_pixel() == bytes.fromhex("ff3b30"), "Ctrl+Shift+Z did not redo the rectangle")
                desktop.keys("Control_L", "z")
                wait_for(lambda: border_pixel() == expected[1], "Ctrl+Z did not undo the redone rectangle")
                desktop.keys("Control_L", "y")
                wait_for(lambda: border_pixel() == bytes.fromhex("ff3b30"), "Ctrl+Y did not redo the rectangle")
                desktop.keys("Control_L", "z")
                wait_for(lambda: border_pixel() == expected[1], "rectangle stayed visible after undo")
                tx, ty, _ = toolbar
                desktop.click(*capture_row1_xy(tx, ty, "arrow", has_history=True))
                time.sleep(0.08)
                yellow_dot = wait_for(
                    lambda: find_bar_color(capture_toolbar_left(tx, True), ty + 46, 120, 26, bytes.fromhex("ffcf36")),
                    "arrow yellow swatch did not appear in row 2",
                )
                desktop.click(*yellow_dot)
                desktop.drag(left + 522, top + 248, left + 466, top + 248)

                def yellow_arrow():
                    band = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), left + 493, top + 246, 5, 6)
                    return band and bytes.fromhex("ffcf36") in band.get_pixels()

                wait_for(yellow_arrow, "selection did not display the horizontal arrow with the chosen color")
                click_capture_action(toolbar, 6, has_history=True)
                wait_for(lambda: not yellow_arrow(), "undo did not remove the arrow")
                click_capture_action(toolbar, 8, has_history=True)
                wait_for(yellow_arrow, "toolbar redo did not restore the arrow")
                desktop.keys("Control_L", "y")
                time.sleep(0.1)
                assert border_pixel() == expected[1], "new arrow did not replace the old redo history"
                click_capture_action(toolbar, 6, has_history=True)
                wait_for(lambda: not yellow_arrow(), "redone arrow stayed visible after undo")
                click_capture_action(toolbar, 9, has_history=True)
                desktop.keys("Control_L", "y")
                time.sleep(0.1)
                assert not yellow_arrow(), "clearing the selection marks left a redo entry"
                click_capture_action(toolbar, 5, has_history=False)
                time.sleep(0.08)
                red_dot = wait_for(
                    lambda: find_bar_color(capture_toolbar_left(tx, False), ty + 46, 380, 26, bytes.fromhex("ff3b30")),
                    "shapes red swatch did not appear in row 2",
                )
                desktop.click(*red_dot)
                draw_rectangle()
                wait_for(lambda: border_pixel() == bytes.fromhex("ff3b30"), "selection did not accept another rectangle")
                click_capture_action(toolbar, 6, has_history=True)
                wait_for(lambda: border_pixel() == expected[1], "undo did not remove the replacement rectangle")
                click_capture_action(toolbar, 8, has_history=True)
                wait_for(lambda: border_pixel() == bytes.fromhex("ff3b30"), "toolbar redo did not restore the replacement rectangle")
            save_qa_window("capture-rectangle.png", (left, top, width, height))
            return toolbar

        click_capture_action(mark_selection(undo=True), 0, has_history=True)
        marked_copy = wait_for(edited_clipboard, "selection copy lost the rectangle")
        assert (marked_copy.get_width(), marked_copy.get_height()) == expected[0]
        click_capture_action(mark_selection(), 1, has_history=True)
        marked_file = output.with_name("fixture-2.png")
        wait_for(marked_file.is_file, "marked PNG was not committed")
        assert pixbuf_png(marked_file.read_bytes()).get_pixels() == marked_copy.get_pixels()

        click_capture_action(mark_selection(), 2, has_history=True)
        assert not titled_window(EDITOR_TITLE), "standalone editor window should not open"
        pin_id, (x, y, width, height) = wait_for(lambda: titled_window(PIN_TITLE), "pinned inline editor never opened")
        bar_id, (bx, by, bw, bh) = wait_for(
            lambda: titled_window(PIN_EDIT_BAR_TITLE),
            "detached pin edit toolbar never opened",
        )
        # 独立浮动工具栏下，贴图主窗严格维持查看态最小/原位尺寸（min 156×64，不再撑大至 544×184），
        # 独立工具栏为 536×78 且垂直置於贴图下方/上方不重叠区域。
        expected_pin_w = max(expected[0][0], 156)
        expected_pin_h = max(expected[0][1], 64)
        assert abs(width - expected_pin_w) <= 2 and abs(height - expected_pin_h) <= 2, (
            f"detached edit inflated pinned window size: {(width, height)} vs {(expected_pin_w, expected_pin_h)}"
        )
        assert abs(bw - 536) <= 2 and abs(bh - 78) <= 2, f"unexpected detached bar size: {(bw, bh)}"
        assert by >= y + height or by + bh <= y, f"detached bar overlaps pin window: bar={(bx, by, bw, bh)} pin={(x, y, width, height)}"
        img_x = x
        img_y = y
        PIN_TOOL_OFFSET = {
            "undo": 21, "redo": 51, "rectangle": 89, "brush": 121, "arrow": 152,
            "text": 182, "mosaic": 213, "measure": 244,
            "object": 281, "eraser": 311, "crop": 341, "pick": 371,
            "adjust": 408, "copy": 445, "done": 495,
        }

        def pin_tool_xy(name):
            return bx + PIN_TOOL_OFFSET[name], by + 20

        copy_x, copy_y = pin_tool_xy("copy")
        done_x, done_y = pin_tool_xy("done")
        screen = Gdk.get_default_root_window()

        def pin_shows_rectangle():
            border = Gdk.pixbuf_get_from_window(screen, img_x + 34, img_y + 14, 36, 16)
            return border and b"\xff\x3b\x30" in border.get_pixels()

        def pin_shows_moved_rectangle():
            border = Gdk.pixbuf_get_from_window(screen, img_x + 34, img_y + 38, 36, 16)
            return border and b"\xff\x3b\x30" in border.get_pixels()

        wait_for(pin_shows_rectangle, "pinned editor did not draw the inherited rectangle")
        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(copy_x, copy_y)
        assert wait_for(edited_clipboard, "pinned editor did not restore the selection markup").get_pixels() == marked_copy.get_pixels()
        desktop.focus(pin_id)
        desktop.keys("Control_L", "z")
        wait_for(lambda: not pin_shows_rectangle(), "undo did not clear the inline pin preview")
        desktop.click(copy_x, copy_y)

        def plain_clipboard():
            png = clipboard_png()
            return png and pixbuf_png(png).get_pixels() == plain_pixels

        wait_for(plain_clipboard, "pinned editor could not undo the inherited rectangle")
        print("PASS selection undo/redo shortcuts and toolbar, matching clipboard/PNG pixels and editable transfer", flush=True)

        # 独立浮动工具栏 UnifiedAnnotationBar（536×78px 居中对齐于贴图正下方）
        desktop.focus(pin_id)
        ux1 = max(0, min(x, bx))
        uy1 = max(0, min(y, by))
        ux2 = min(screen.get_width(), max(x + width, bx + bw))
        uy2 = min(screen.get_height(), max(y + height, by + bh))
        save_qa_window("pin-inline-editor.png", (ux1, uy1, ux2 - ux1, uy2 - uy1))
        desktop.click(*pin_tool_xy("rectangle"))
        desktop.drag(img_x + 20, img_y + 22, img_x + 90, img_y + 76)
        wait_for(pin_shows_rectangle, "pinned editor did not draw the new red rectangle")
        desktop.keys("Delete")
        wait_for(lambda: not pin_shows_rectangle(), "Delete did not immediately remove the newly drawn rectangle")
        desktop.keys("Control_L", "z")
        wait_for(pin_shows_rectangle, "undo did not restore the newly drawn rectangle")

        # 验证贴图内联编辑的 Object 拖动/Delete/撤销、Eraser 单点擦除、Text 原位点击输入、Pick 取色、Mosaic、Crop 裁剪/撤销
        desktop.focus(pin_id)
        desktop.click(*pin_tool_xy("object"))
        desktop.drag(img_x + 54, img_y + 22, img_x + 54, img_y + 46)
        wait_for(
            lambda: not pin_shows_rectangle() and pin_shows_moved_rectangle(),
            "object move did not shift the rectangle down on pin",
        )
        desktop.keys("Delete")
        wait_for(lambda: not pin_shows_moved_rectangle(), "Delete did not remove the selected rectangle on pin")
        desktop.keys("Control_L", "z")
        wait_for(pin_shows_moved_rectangle, "first undo did not restore the deleted rectangle on pin")
        desktop.keys("Control_L", "z")
        wait_for(pin_shows_rectangle, "second undo did not restore the moved rectangle back to its original position")

        desktop.click(*pin_tool_xy("eraser"))
        desktop.click(img_x + 54, img_y + 22)
        wait_for(lambda: not pin_shows_rectangle(), "eraser click did not remove the rectangle on pin")
        desktop.keys("Control_L", "z")
        wait_for(pin_shows_rectangle, "undo did not restore the erased rectangle on pin")

        def pin_center_text_state():
            region = Gdk.pixbuf_get_from_window(screen, img_x + 32, img_y + 40, 42, 22)
            if not region:
                return False, False
            pixels = region.get_pixels()
            has_red = b"\xff\x3b\x30" in pixels
            stride = region.get_rowstride()
            channels = region.get_n_channels()
            has_halo = any(
                pixels[off] < 28 and pixels[off + 1] < 56 and pixels[off + 2] < 85
                for row in range(region.get_height())
                for col in range(region.get_width())
                for off in (row * stride + col * channels,)
            )
            return has_red, has_halo

        desktop.click(*pin_tool_xy("text"))
        time.sleep(0.08)
        # 原位点击文字：先在画布点击落点弹出 LineEdit，输入文字后按 Enter 提交
        desktop.click(img_x + 36, img_y + 42)
        time.sleep(0.08)
        desktop.keys("Shift_L", "h")
        desktop.keys("Shift_L", "i")
        time.sleep(0.06)
        desktop.keys("Return")
        wait_for(lambda: all(pin_center_text_state()), "text tool did not place trimmed caption on pin")
        desktop.keys("Control_L", "z")
        wait_for(lambda: not any(pin_center_text_state()), "undo did not remove placed text on pin")

        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(*pin_tool_xy("pick"))
        desktop.click(img_x + 8, img_y + 10)
        wait_for(
            lambda: get_clipboard("UTF8_STRING").decode().upper() == "#224466",
            "pick color tool did not copy sampled hex color on pin",
        )

        def pin_annotation_types():
            with sqlite3.connect(data_dir / "clips.db") as connection:
                row = connection.execute(
                    "SELECT r.annotations_json FROM image_revisions r "
                    "JOIN pin_workspace_items p ON p.revision_id = r.id",
                ).fetchone()
                return [item["type"] for item in json.loads(row[0])] if row and row[0] else []

        desktop.click(*pin_tool_xy("mosaic"))
        desktop.drag(img_x + 28, img_y + 12, img_x + 78, img_y + 36)
        wait_for(
            lambda: pin_annotation_types() == ["rect", "mosaic"],
            "mosaic annotation did not commit and persist on pin",
        )
        desktop.keys("Control_L", "z")
        wait_for(
            lambda: pin_annotation_types() == ["rect"],
            "undo did not revert mosaic annotation on pin",
        )

        def backdrop_darkened():
            sample = Gdk.pixbuf_get_from_window(screen, img_x + 8, img_y + 10, 1, 1)
            return sample and tuple(sample.get_pixels()[:3]) < (25, 50, 75)

        desktop.click(*pin_tool_xy("rectangle"))
        time.sleep(0.08)
        # 在独立编辑栏 Row 2 形状组中：Rect / Ellipse / Spotlight（第 3 枚胶囊芯片）
        desktop.click(bx + 134, by + 57)
        desktop.drag(img_x + 66, img_y + 38, img_x + 101, img_y + 73)
        wait_for(backdrop_darkened, "spotlight did not dim pixels outside the spotlight box")
        desktop.keys("Control_L", "z")
        wait_for(lambda: not backdrop_darkened(), "undo did not restore pixels after spotlight on pin")

        desktop.click(*pin_tool_xy("crop"))
        desktop.drag(img_x + 95, img_y + 10, img_x + 135, img_y + 70)
        wait_for(lambda: not pin_shows_rectangle(), "crop did not rerender the cropped pin canvas")
        _, (cx, cy, cw, ch) = wait_for(
            lambda: (found := titled_window(PIN_TITLE)) and found[1][3] < height and found,
            "cropped pin window did not shrink",
        )
        _, (cbx, cby, _, _) = wait_for(
            lambda: (found := titled_window(PIN_EDIT_BAR_TITLE)) and found[1][1] < by and found,
            "detached edit toolbar did not reposition after crop",
        )
        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(cbx + PIN_TOOL_OFFSET["copy"], cby + 20)
        cropped = pixbuf_png(wait_for(clipboard_png, "cropped pin image was not copied"))
        assert (cropped.get_width(), cropped.get_height()) < expected[0], "crop did not reduce output dimensions"
        desktop.focus(pin_id)
        desktop.keys("Control_L", "z")
        wait_for(pin_shows_rectangle, "crop undo did not restore the original pin canvas")
        wait_for(
            lambda: (found := titled_window(PIN_TITLE)) and found[1][3] >= height - 2 and found,
            "crop undo did not restore pin window height",
        )
        wait_for(
            lambda: (found := titled_window(PIN_EDIT_BAR_TITLE)) and abs(found[1][1] - by) <= 2 and found,
            "crop undo did not restore detached toolbar position",
        )
        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(copy_x, copy_y)
        edited_copy = wait_for(edited_clipboard, "pin copy did not match the edited rectangle")
        assert (edited_copy.get_width(), edited_copy.get_height()) == expected[0]
        desktop.focus(pin_id)
        desktop.keys("Control_L", "s")
        edited_file = output.with_name("fixture-3.png")
        wait_for(edited_file.is_file, "edited PNG was not committed from pin")
        assert pixbuf_png(edited_file.read_bytes()).get_pixels() == edited_copy.get_pixels()

        def stored_pin_rect():
            with sqlite3.connect(data_dir / "clips.db") as connection:
                row = connection.execute(
                    "SELECT r.annotations_json FROM image_revisions r "
                    "JOIN pin_workspace_items p ON p.revision_id = r.id",
                ).fetchone()
                return row and json.loads(row[0]) and json.loads(row[0])[0]["type"] == "rect"

        wait_for(stored_pin_rect, "pin inline edit did not persist the rectangle revision")
        assert not titled_window(EDITOR_TITLE), "standalone editor opened unexpectedly"

        # 独立外观调节窗（PinAdjustmentsWindow）弹出/Esc 关闭不改变 PinnedWindow 与 PinEditBarWindow 尺寸位置
        desktop.click(*pin_tool_xy("adjust"))
        adj_id, _ = wait_for(
            lambda: titled_window(PIN_ADJUSTMENTS_TITLE),
            "detached pin adjustments window never opened",
        )
        _, adj_pin_bounds = titled_window(PIN_TITLE)
        assert adj_pin_bounds == (x, y, width, height), (
            f"opening detached adjustments altered pin geometry: {adj_pin_bounds} vs {(x, y, width, height)}"
        )
        desktop.focus(adj_id)
        desktop.keys("Escape")
        wait_for(
            lambda: not titled_window(PIN_ADJUSTMENTS_TITLE),
            "detached pin adjustments window did not close on Escape",
        )
        print("PASS pin inline grouped toolbar, tools, auto-select delete, text/pick/mosaic/crop and identical copy/save", flush=True)

        # 退出内联编辑：独立工具栏关闭，PinnedWindow 尺寸与位置 1px 都不动（彻底无 1 帧拉伸闪变）。
        desktop.click(done_x, done_y)
        wait_for(lambda: not titled_window(PIN_EDIT_BAR_TITLE), "detached edit toolbar did not close on Done")
        pin_id, (pin_x, pin_y, pin_width, pin_height) = wait_for(
            lambda: titled_window(PIN_TITLE),
            "pin disappeared when exiting inline edit",
        )
        assert (
            abs(pin_x - x) <= 1
            and abs(pin_y - y) <= 1
            and abs(pin_width - width) <= 1
            and abs(pin_height - height) <= 1
        ), f"pin resized or shifted when exiting inline edit: {(pin_x, pin_y, pin_width, pin_height)} vs {(x, y, width, height)}"

        def pin_presentation():
            with sqlite3.connect(data_dir / "clips.db") as conn:
                return conn.execute("SELECT scale, opacity, locked, above FROM pin_workspace_items").fetchone()

        assert pin_presentation()[3] == 1, "new pin should start kept on top"
        desktop.focus(pin_id)
        desktop.wheel(pin_x + 70, pin_y + 50, count=20, button=4)
        wait_for(lambda: pin_presentation()[0] >= 1.95, "mouse wheel did not zoom pin beyond 150%")
        pin_id, (pin_x, pin_y, pin_width, pin_height) = wait_for(
            lambda: (found := titled_window(PIN_TITLE)) and found[1][2] >= 280 and found,
            "zoomed pin window did not expand past 150%",
        )

        desktop.keys("0")
        wait_for(lambda: abs(pin_presentation()[0] - 1.0) < 0.02, "0 shortcut did not reset pin zoom to 100%")
        pin_id, (pin_x, pin_y, pin_width, pin_height) = wait_for(
            lambda: (found := titled_window(PIN_TITLE))
            and abs(found[1][2] - width) <= 2
            and abs(found[1][3] - height) <= 2
            and found,
            "0 shortcut did not restore original pin X11 window dimensions",
        )

        # 验证已有贴图从查看态切入编辑态（e）再 Esc 退回查看态期间，主窗零 resize 零位移
        desktop.focus(pin_id)
        desktop.keys("e")
        re_bar_id, _ = wait_for(
            lambda: titled_window(PIN_EDIT_BAR_TITLE),
            "e shortcut on existing pin did not open detached edit toolbar",
        )
        _, (edit_x, edit_y, edit_w, edit_h) = titled_window(PIN_TITLE)
        assert (
            abs(edit_x - pin_x) <= 1
            and abs(edit_y - pin_y) <= 1
            and abs(edit_w - pin_width) <= 1
            and abs(edit_h - pin_height) <= 1
        ), f"view->edit toggle resized/shifted pin: {(edit_x, edit_y, edit_w, edit_h)} vs {(pin_x, pin_y, pin_width, pin_height)}"
        desktop.focus(re_bar_id)
        desktop.keys("Escape")
        wait_for(
            lambda: not titled_window(PIN_EDIT_BAR_TITLE),
            "Escape on detached edit toolbar did not exit inline edit",
        )
        _, (exit_x, exit_y, exit_w, exit_h) = titled_window(PIN_TITLE)
        assert (
            abs(exit_x - pin_x) <= 1
            and abs(exit_y - pin_y) <= 1
            and abs(exit_w - pin_width) <= 1
            and abs(exit_h - pin_height) <= 1
        ), f"edit->view Escape resized/shifted pin: {(exit_x, exit_y, exit_w, exit_h)} vs {(pin_x, pin_y, pin_width, pin_height)}"

        desktop.focus(pin_id)
        desktop.wheel(pin_x + 70, pin_y + 50, count=20, button=4)
        wait_for(lambda: pin_presentation()[0] >= 1.95, "mouse wheel did not re-zoom pin after reset")
        pin_id, (pin_x, pin_y, pin_width, pin_height) = wait_for(
            lambda: (found := titled_window(PIN_TITLE)) and found[1][2] >= 280 and found,
            "re-zoomed pin window did not expand",
        )

        # 右键菜单弹出与 Esc 仅收起菜单而不关闭贴图
        desktop.click(pin_x + 70, pin_y + 60, button=3)
        time.sleep(0.12)
        save_qa_window("pin-context-menu.png", (pin_x, pin_y, pin_width, pin_height))
        desktop.keys("Escape")
        time.sleep(0.1)
        assert titled_window(PIN_TITLE) is not None, "Escape closed the pin instead of dismissing context menu"

        # 悬停触发顶栏，并按快捷键 l / t 验证锁尺寸与取消置顶后保留悬停复制与关闭能力
        desktop.move(desktop.display, 0, pin_x + pin_width // 2, pin_y + pin_height // 2, 0)
        desktop.sync(desktop.display, 0)
        time.sleep(0.12)
        desktop.keys("l")
        locked = wait_for(lambda: pin_presentation()[2] == 1 and pin_presentation(),
                          "pin size lock was not saved")
        desktop.keys("t")
        wait_for(lambda: pin_presentation()[3] == 0, "pin keep-on-top toggle was not saved")
        desktop.wheel(pin_x + 70, pin_y + 60, count=4, button=4)
        time.sleep(0.1)
        assert pin_presentation()[0] == locked[0], "locked pin accepted zoom"

        desktop.ctrl_wheel(pin_x + 70, pin_y + 60, count=8, button=5)
        wait_for(lambda: pin_presentation()[1] <= 0.65, "Ctrl+wheel did not lower pin opacity")
        translucent_alpha = wait_for(
            lambda: (a := desktop.window_alpha(pin_id, 60, 50)) < 210 and a,
            "lowered pin opacity painted an opaque dark backdrop instead of transparency",
        )
        assert 40 <= translucent_alpha < 210, translucent_alpha

        desktop.move(desktop.display, 0, pin_x + pin_width // 2, pin_y + pin_height // 2, 0)
        desktop.sync(desktop.display, 0)
        time.sleep(0.12)
        save_qa_window("pin-toolbar.png", (pin_x, pin_y, pin_width, pin_height))
        set_clipboard("UTF8_STRING", OTHER.encode())
        # w >= 276 完整悬停微条居中，Copy 在 w//2 + 23，Close 在 w//2 + 113
        desktop.click(pin_x + pin_width // 2 + 23, pin_y + 25)
        copied_pin = wait_for(edited_clipboard, "pin hover bar did not copy the stored image")
        assert copied_pin.get_pixels() == edited_copy.get_pixels()
        desktop.click(pin_x + pin_width // 2 + 113, pin_y + 25)
        wait_for(lambda: not titled_window(PIN_TITLE), "pin did not hide")
        print("PASS pin wheel zoom >150%, 0 reset, context menu, Ctrl+wheel true alpha transparency, size lock and copy", flush=True)
        tray.activate("Pinned Workspace")
        workspace_id, (work_x, work_y, work_width, work_height) = wait_for(
            lambda: titled_window(WORKSPACE_TITLE), "workspace did not open",
        )
        assert (work_width, work_height) == (820, 640)
        desktop.focus(workspace_id)
        desktop.click(work_x + 78, work_y + 202)
        for letter in "review":
            desktop.keys(letter)
        # 分组提交时让 SQLite 线程等待真实写锁，期间连续输入超过请求队列容量的搜索词。
        with sqlite3.connect(data_dir / "clips.db") as writer:
            writer.execute("BEGIN IMMEDIATE")
            desktop.keys("Return")
            tray.activate("Open Clipboard")
            panel_id, search_bounds = panel_width(380)
            desktop.focus(panel_id)
            search("nqacodepreview")

        def workspace_group(moved):
            with sqlite3.connect(data_dir / "clips.db") as connection:
                groups = connection.execute("SELECT id FROM pin_groups WHERE name='review'").fetchall()
                if not groups:
                    return False
                return not moved or bool(connection.execute(
                    "SELECT 1 FROM pin_workspace_items WHERE group_id=?", groups[0],
                ).fetchone())

        wait_for(lambda: workspace_group(False), "workspace did not create the group")
        wait_for_single_search_result(search_bounds)
        px, py, _, _ = search_bounds
        desktop.click(px + 52, py + 79)
        desktop.keys("Tab")
        _, (px, py, _, _) = panel_width(780)
        wait_for_code_palette(px + 410, py + 48, 345, 125)
        desktop.request_close(panel_id)
        wait_for(lambda: not titled_window(TITLE), "history did not close after the search burst")
        desktop.focus(workspace_id)
        print("PASS latest history search survives a busy database and preserves the group write", flush=True)
        time.sleep(0.2)
        desktop.click(work_x + 80, work_y + 193)
        def edited_thumbnail():
            pixels = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), work_x + 240, work_y + 105, 235, 140)
            return pixels and bytes.fromhex("ff3b30") in pixels.get_pixels()

        wait_for(edited_thumbnail, "workspace did not render the annotated thumbnail")
        desktop.click(work_x + 315, work_y + 370)
        assert not titled_window(PIN_TITLE), "empty group opened a pin from a different group"
        desktop.click(work_x + 80, work_y + 111)
        desktop.click(work_x + 315, work_y + 326)
        desktop.keys("Down")
        desktop.keys("Return")
        wait_for(lambda: workspace_group(True), "workspace did not persist the pin group")
        desktop.request_close(workspace_id)
        wait_for(lambda: not titled_window(WORKSPACE_TITLE), "workspace did not close before reopening")
        tray.activate("Pinned Workspace")
        workspace_id, (work_x, work_y, _, work_height) = wait_for(lambda: titled_window(WORKSPACE_TITLE), "workspace did not reopen")
        time.sleep(0.2)
        desktop.click(work_x + 80, work_y + 193)
        save_qa_window("workspace-group.png", (work_x, work_y, work_width, work_height))
        desktop.click(work_x + 315, work_y + 370)
        restored_pin, _ = wait_for(lambda: titled_window(PIN_TITLE), "workspace did not restore the stored pin")
        desktop.request_close(restored_pin)
        desktop.request_close(workspace_id)
        wait_for(lambda: not titled_window(PIN_TITLE) and not titled_window(WORKSPACE_TITLE),
                 "workspace windows still cover the scrolling fixture")
        print("PASS pin, persistent revision, workspace group creation, filter, move and restore", flush=True)

        desktop.scroll_fixture(0)
        tray.activate("Screenshot")
        click_capture_action(select_area(), 3)
        _, (long_x, long_y, long_width, long_height) = wait_for(
            lambda: titled_window(LONGSHOT_TITLE), "scrolling capture HUD did not open",
        )
        assert long_x + long_width <= 440 or long_x >= 580 or long_y + long_height <= 200 or long_y >= 300, (
            long_x, long_y, long_width, long_height,
        )
        hud_bg = bytes.fromhex("20232a" if theme == "dark" else "ffffff")
        wait_for(
            lambda: (p := Gdk.pixbuf_get_from_window(
                Gdk.get_default_root_window(), long_x + 6, long_y + 24, 1, 1
            )) and p.get_pixels()[:3] == hud_bg,
            "scrolling capture HUD did not paint",
        )
        time.sleep(0.25)
        desktop.scroll_fixture(32)
        time.sleep(0.55)
        desktop.click(long_x + long_width - 59, long_y + 23)
        viewer_id, (x, y, width, height) = wait_for(lambda: titled_window(VIEWER_TITLE), "stitched image did not open")
        desktop.click(round(x + width / 2 + 80), y + height - 97)
        stitched = output.with_name("fixture-4.png")
        wait_for(stitched.is_file, "long screenshot was not exported")
        assert decode_png(stitched.read_bytes())[0] == (140, 132), decode_png(stitched.read_bytes())
        desktop.request_close(viewer_id)
        wait_for(lambda: not titled_window(VIEWER_TITLE), "long screenshot viewer stayed open")
        tray.activate("Screenshot")
        click_capture_action(select_area(), 3)
        longshot_id, _ = wait_for(lambda: titled_window(LONGSHOT_TITLE), "scrolling cancellation fixture did not open")
        desktop.focus(longshot_id)
        desktop.keys("Escape")
        wait_for(
            lambda: not titled_window(LONGSHOT_TITLE) and not titled_window(LONGSHOT_PREVIEW_TITLE),
            "Escape did not cancel scrolling capture",
        )
        print("PASS scrolling capture uses the selected region, stitches passively and cancels from the keyboard", flush=True)

        tray.activate("Screenshot")
        click_capture_action(select_area(), 4)

        def recording_manifest(state):
            for path in (data_dir / "recordings").glob("*/manifest.json"):
                manifest = json.loads(path.read_text())
                if manifest["state"] == state:
                    return path.parent, manifest
            return None

        wait_for(lambda: recording_manifest("recording"), "region recording never began")
        _, (control_x, control_y, control_w, control_h) = wait_for(
            lambda: titled_window(RECORDING_CONTROL_TITLE), "recording control never opened",
        )
        assert (control_w, control_h) == (280, 56)
        assert control_x + control_w <= 440 or control_x >= 580 or control_y + control_h <= 200 or control_y >= 300
        save_qa_window("recording-control.png", (control_x, control_y, control_w, control_h))
        time.sleep(0.62)
        desktop.click(control_x + control_w - 74, control_y + 28)
        time.sleep(1.5)
        desktop.click(control_x + control_w - 74, control_y + 28)
        time.sleep(0.62)
        desktop.click(control_x + control_w - 28, control_y + 28)
        directory, manifest = wait_for(
            lambda: recording_manifest("complete"), "region recording never finalized",
        )
        video = directory / manifest["finalOutput"]["fileName"]
        assert video.stat().st_size == manifest["finalOutput"]["byteLength"]
        assert (manifest["video"]["width"], manifest["video"]["height"]) == (140, 100)
        duration = manifest["finalOutput"]["durationNs"] / 1e9
        assert 0.75 < duration < 2.7, (duration, manifest)
        if shutil.which("ffprobe"):
            probe = subprocess.check_output(
                ["ffprobe", "-v", "error", "-show_streams", "-of", "json", video], timeout=4,
            )
            stream, = json.loads(probe)["streams"]
            assert (stream["codec_name"], stream["width"], stream["height"]) == ("vp9", 140, 100)
        tray.activate("Recordings")
        recording_window, (rec_x, rec_y, rec_w, rec_h) = wait_for(
            lambda: titled_window(RECORDING_TITLE), "recordings library never opened",
        )
        assert (rec_w, rec_h) == (780, 620)
        check_titlebar((rec_x, rec_y, rec_w, rec_h), "recordings")
        wait_for(lambda: not titled_window(RECORDING_CONTROL_TITLE), "recording control did not close")

        def export_button():
            y = rec_y + 240
            pixels = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), rec_x + rec_w - 97, y, 1, 180)
            if pixels:
                data, stride = pixels.get_pixels(), pixels.get_rowstride()
                accent = bytes.fromhex("8aa4ff" if theme == "dark" else "5b6cff")
                for index in range(pixels.get_height()):
                    if data[index * stride:index * stride + 3] == accent:
                        return y + index + 12
            return None

        button_y = wait_for(export_button, "recording card did not offer export")
        desktop.click(rec_x + rec_w - 69, button_y)
        exported = data_dir / "Exported Recordings" / f"Clippy-{manifest['sessionId']}.webm"
        wait_for(exported.is_file, "recording export did not commit")
        assert exported.read_bytes() == video.read_bytes()
        desktop.request_close(recording_window)
        wait_for(lambda: not titled_window(RECORDING_TITLE), "recordings library never closed")
        print("PASS region recording, excluded controls pause/resume/stop, VP9 finalization and exact card export", flush=True)

        set_clipboard("UTF8_STRING", OTHER.encode())
        wait_for(lambda: rows()[-1:] == [("text", OTHER, None)], "launcher clipboard change did not settle")
        set_clipboard("image/png", rgba_png())
        wait_for(lambda: rows()[-1:] == [("image", None, None)], "launcher PNG fixture did not reach the history")
        tray.activate("Actions")
        launcher_id, _ = wait_for(lambda: titled_window(LAUNCHER_TITLE), "save action launcher never appeared")
        desktop.focus(launcher_id)
        launcher_search("save png")
        desktop.keys("Return")
        saved = output.with_name("fixture-5.png")
        wait_for(saved.is_file, "launcher did not save the clipboard image")
        pixels = pixbuf_png(saved.read_bytes()).get_pixels()[:8]
        assert pixels == bytes((255, 0, 0, 128, 0, 128, 255, 0)), pixels
        time.sleep(0.15)
        launcher_search("pin image")
        desktop.keys("Return")
        launcher_pin, _ = wait_for(lambda: titled_window(PIN_TITLE), "launcher did not pin the clipboard image")
        wait_for(lambda: not titled_window(LAUNCHER_TITLE), "launcher did not close after pinning")
        desktop.request_close(launcher_pin)
        wait_for(lambda: not titled_window(PIN_TITLE), "launcher pin did not close")
        print("PASS launcher PNG export preserves alpha and pin creation opens the stored image", flush=True)

        tray.activate("Open Clipboard")
        preview_id, compact = panel_width(380)
        # 窗口已映射时历史查询仍可能在排队，Tab 要等可预览项进入列表。
        wait_for(lambda: row_thumbnail(compact, top=0, height=152), "viewer fixture did not render in the reopened history")
        desktop.focus(preview_id)
        desktop.keys("Tab")
        _, (panel_x, panel_y, panel_w, panel_h) = panel_width(780)
        wait_for(lambda: preview_pixels((panel_x, panel_y, panel_w, panel_h)), "viewer fixture is not in the sidebar")
        desktop.click(panel_x + panel_w - 200, panel_y + 150)
        viewer_id, viewer_bounds = wait_for(lambda: titled_window(VIEWER_TITLE), "image viewer did not open from preview")
        assert viewer_bounds[2:] == (1000, 720)
        wait_for(lambda: not titled_window(TITLE), "clipboard panel covered the viewer")
        check_titlebar(viewer_bounds, "viewer")
        desktop.request_close(viewer_id)
        wait_for(lambda: not titled_window(VIEWER_TITLE), "image viewer did not close")
        print("PASS image preview opens the 1000×720 native viewer and releases its window", flush=True)

        tray.activate("Open Clipboard")
        panel_id, (panel_x, panel_y, _, _) = panel_width(380)
        desktop.focus(panel_id)
        search("needle")
        desktop.click(panel_x + 48, panel_y + 80)
        desktop.keys("Control_L", "2")
        text_pin, pin_bounds = wait_for(lambda: titled_window(PIN_TITLE), "pin shortcut did not open the selected text")
        with sqlite3.connect(data_dir / "clips.db") as connection:
            assert connection.execute(
                "SELECT text_content FROM pin_workspace_items WHERE content_type='text'",
            ).fetchone() == (TEXT,)
        save_qa_window("pin-shortcut-text.png", pin_bounds)
        desktop.request_close(text_pin)
        wait_for(lambda: not titled_window(PIN_TITLE), "text pin did not close")
        close()
        print("PASS pin shortcut uses the selected clipboard item and persists a text pin", flush=True)

        set_clipboard("UTF8_STRING", b"router-second")
        wait_for(lambda: rows()[-1:] == [("text", "router-second", None)], "router-second item did not reach history")
        set_clipboard("UTF8_STRING", b"router-first")
        wait_for(lambda: rows()[-1:] == [("text", "router-first", None)], "router-first item did not reach history")
        tray.activate("Open Clipboard")
        panel_id, (panel_x, panel_y, _, _) = panel_width(380)
        desktop.focus(panel_id)
        desktop.click(panel_x + 48, panel_y + 42)
        desktop.keys("s")
        desktop.keys("w")
        desktop.keys("s")
        desktop.keys("space")
        wait_for(lambda: get_clipboard("UTF8_STRING") == b"router-second", "s + Space did not copy second row")
        desktop.keys("grave")
        codec_id, codec_bounds = wait_for(
            lambda: titled_window(CODEC_TITLE), "` shortcut did not open codec window",
        )
        check_titlebar(codec_bounds, "codec")
        desktop.focus(codec_id)
        time.sleep(0.35)
        save_qa_window("codec-window.png", codec_bounds)
        assert panel_width(380)[0] == panel_id, "opening standalone codec hid or resized main panel"
        desktop.keys("Escape")
        wait_for(lambda: not titled_window(CODEC_TITLE), "Escape did not dismiss codec window")
        desktop.focus(panel_id)
        with sqlite3.connect(data_dir / "clips.db") as connection:
            before_pins = connection.execute("SELECT count(*) FROM pin_workspace_items").fetchone()[0]
        desktop.keys("Control_L", "p")
        ctrl_p_pin, _ = wait_for(lambda: titled_window(PIN_TITLE), "Ctrl+P did not pin the selected item")
        with sqlite3.connect(data_dir / "clips.db") as connection:
            after_pins = connection.execute("SELECT count(*) FROM pin_workspace_items").fetchone()[0]
        assert after_pins == before_pins + 1
        desktop.request_close(ctrl_p_pin)
        wait_for(lambda: not titled_window(PIN_TITLE), "Ctrl+P pin did not close")
        desktop.focus(panel_id)
        desktop.keys("2")
        wait_for(lambda: get_clipboard("UTF8_STRING") == b"router-first", "digit 2 quick-pick did not copy second row")
        close()
        print("PASS main panel keyboard router (w/s, Space, `, Ctrl+P, 2)", flush=True)

        set_clipboard("UTF8_STRING", b"navsearchbeta")
        wait_for(lambda: rows()[-1:] == [("text", "navsearchbeta", None)], "navsearchbeta did not reach history")
        set_clipboard("UTF8_STRING", b"navsearchalpha")
        wait_for(lambda: rows()[-1:] == [("text", "navsearchalpha", None)], "navsearchalpha did not reach history")

        def favorite_count():
            connection = sqlite3.connect(data_dir / "clips.db")
            try:
                return connection.execute("SELECT count(*) FROM clips WHERE is_favorite = 1").fetchone()[0]
            finally:
                connection.close()

        tray.activate("Open Clipboard")
        panel_id, (panel_x, panel_y, _, _) = panel_width(380)
        desktop.focus(panel_id)
        time.sleep(0.25)
        desktop.click(panel_x + 48, panel_y + 42)
        desktop.keys("Up")
        for letter in "navsearchalpha":
            desktop.keys(letter)
        time.sleep(0.25)
        wait_for_single_search_result((panel_x, panel_y, 380, 500))
        # 三段式 Esc：首次仅清空查询词并保持搜索框聚焦，第二次关闭搜索栏。
        desktop.keys("Escape")
        time.sleep(0.25)
        for letter in "navsearchbeta":
            desktop.keys(letter)
        time.sleep(0.25)
        wait_for_single_search_result((panel_x, panel_y, 380, 500))
        desktop.keys("Escape")
        time.sleep(0.25)
        desktop.keys("Escape")
        time.sleep(0.25)
        desktop.keys("Home")
        desktop.keys("w")
        desktop.keys("Down")
        time.sleep(0.15)
        desktop.keys("Escape")
        time.sleep(0.15)

        # 切换收藏并验证 3 图标非挤压浮层与 Favorites 镜像左侧动作条
        desktop.keys("Home")
        fav_before = favorite_count()
        desktop.keys("d")
        desktop.keys("d")
        desktop.keys("space")
        wait_for(
            lambda: favorite_count() == fav_before + 1,
            "keyboard action Favorite toggle did not persist",
        )
        for _ in range(3):
            desktop.keys("Left")
        time.sleep(0.25)
        desktop.keys("a")
        time.sleep(0.15)
        _, fav_bounds = panel_width(380)
        save_qa_window("history-row-actions-favorites.png", fav_bounds)
        desktop.keys("Right")
        desktop.keys("Tab")
        panel_width(780)
        desktop.keys("Shift_L", "Tab")
        desktop.keys("Tab")
        desktop.keys("Down")
        desktop.keys("Escape")
        panel_width(380)
        desktop.keys("d")
        time.sleep(0.25)
        desktop.keys("Home")
        desktop.keys("Right")
        desktop.keys("Right")
        desktop.keys("space")
        wait_for(
            lambda: favorite_count() == fav_before,
            "keyboard action unfavorite cleanup did not persist",
        )
        close()
        print("PASS top summon-search, 3-stage Esc, Shift+Tab preview focus and mirrored 2D actions", flush=True)

        tray.activate("Open Clipboard")
        panel_id, _ = panel_width(380)
        desktop.focus(panel_id)
        time.sleep(0.15)
        desktop.focus(target_id)
        wait_for(lambda: not titled_window(TITLE), "panel without sidebar did not auto-hide on focus loss")

        tray.activate("Open Clipboard")
        panel_id, _ = panel_width(380)
        desktop.focus(panel_id)
        time.sleep(0.15)
        desktop.keys("Tab")
        panel_width(780)
        desktop.focus(target_id)
        time.sleep(0.4)
        assert titled_window(TITLE) is not None, "panel with preview sidebar hid on focus loss"
        close()
        print("PASS blur auto-hide state machine (hides plain panel, keeps preview sidebar open)", flush=True)

        def rgb(pixels, x, y):
            offset = y * pixels.get_rowstride() + x * pixels.get_n_channels()
            return pixels.get_pixels()[offset:offset + 3]

        def annotate_selection(check_history=False, accept_caption=True):
            desktop.scroll_fixture(0)
            root_window = Gdk.get_default_root_window()
            original = Gdk.pixbuf_get_from_window(root_window, 440, 200, 140, 100)
            tray.activate("Screenshot")
            toolbar = select_area()
            left, top, width = toolbar

            def select_tool(name, has_history=False):
                desktop.click(*capture_row1_xy(left, top, name, has_history=has_history))

            def screen_pixels(x, y, width=1, height=1):
                pixels = Gdk.pixbuf_get_from_window(root_window, 440 + x, 200 + y, width, height)
                return pixels.get_pixels() if pixels else b""

            select_tool("brushes", has_history=False)
            desktop.move(desktop.display, 0, 448, 224, 0)
            desktop.button(desktop.display, 1, 1, 0)
            desktop.sync(desktop.display, 0)
            for x, y in [(462, 208), (474, 220), (480, 230)]:
                desktop.move(desktop.display, 0, x, y, 0)
                desktop.sync(desktop.display, 0)
                time.sleep(0.045)
            desktop.button(desktop.display, 1, 0, 0)
            desktop.sync(desktop.display, 0)
            red = bytes.fromhex("ff3b30")
            pen_turn = lambda: red in screen_pixels(20, 6, 5, 5)
            wait_for(pen_turn, "the pen turn did not stay at the drawn coordinates")
            if check_history:
                desktop.keys("Control_L", "z")
                wait_for(lambda: not pen_turn(), "pen undo left the stroke visible")
                desktop.keys("Control_L", "y")
                wait_for(pen_turn, "pen redo did not restore the bend")

            select_tool("mosaic", has_history=True)
            sample_tiles = {}
            for cell_x, cell_y in [(70, 25), (94, 25), (94, 73)]:
                cell = [rgb(original, px, py)
                        for px in range(cell_x, min(cell_x + 12, 105))
                        for py in range(cell_y, min(cell_y + 12, 75))]
                sample_tiles[cell_x + 2, cell_y + 1] = bytes(
                    (sum(pixel[channel] for pixel in cell) + len(cell) // 2) // len(cell)
                    for channel in range(3))

            def mosaic_visible():
                return all(screen_pixels(*point)[:3] == color for point, color in sample_tiles.items())

            desktop.drag(510, 225, 545, 275)
            wait_for(mosaic_visible, "mosaic preview did not keep source cell colors and partial edges")
            if check_history:
                desktop.keys("Control_L", "z")
                wait_for(lambda: all(screen_pixels(*point)[:3] == rgb(original, *point) for point in sample_tiles),
                         "mosaic undo did not restore the source colors")
                desktop.keys("Control_L", "y")
                wait_for(mosaic_visible, "mosaic redo did not restore the preview")

            select_tool("text", has_history=True)
            if check_history:
                desktop.click(448, 252)
                desktop.keys("q")
                desktop.keys("Escape")
                assert titled_window(CAPTURE_TITLE), "Escape closed the capture instead of the text field"
                wait_for(lambda: screen_pixels(11, 54)[:3] == rgb(original, 11, 54),
                         "a cancelled text field left pixels on the selection")
            desktop.click(448, 252)
            set_clipboard("UTF8_STRING", "Label 中".encode())
            desktop.keys("Control_L", "v")
            time.sleep(0.2)
            if accept_caption:
                desktop.keys("Return")
                label_visible = lambda: red in screen_pixels(8, 52, 61, 20)
                wait_for(label_visible, "confirmed caption did not appear at the chosen position")
                if check_history:
                    desktop.keys("Control_L", "z")
                    wait_for(lambda: not label_visible(), "caption undo left letters on the image")
                    desktop.keys("Control_L", "y")
                    wait_for(label_visible, "caption redo did not restore the letters")
                    save_qa_window("capture-inline-tools.png", (12, 170, 600, 225))
            return toolbar, sample_tiles

        toolbar, sample_tiles = annotate_selection(check_history=True)
        click_capture_action(toolbar, 0, has_history=True)
        inline_copy = wait_for(lambda: pixbuf_png(png) if (png := clipboard_png()) else None,
                               "inline annotations were not copied")
        assert (inline_copy.get_width(), inline_copy.get_height()) == (140, 100)
        assert all(rgb(inline_copy, *point) == color for point, color in sample_tiles.items())
        assert bytes.fromhex("ff3b30") in inline_copy.get_pixels()

        known_files = set(output.parent.glob("fixture*.png"))
        toolbar, _ = annotate_selection(accept_caption=False)
        click_capture_action(toolbar, 1, has_history=True)
        saved = wait_for(lambda: next(iter(set(output.parent.glob("fixture*.png")) - known_files), None),
                         "PNG output did not commit the open text field")
        assert pixbuf_png(saved.read_bytes()).get_pixels() == inline_copy.get_pixels()

        toolbar, _ = annotate_selection()
        click_capture_action(toolbar, 2, has_history=True)
        pin_id, (x, y, width, height) = wait_for(lambda: titled_window(PIN_TITLE),
                                            "inline annotations did not open in the pinned editor")
        _, (bx, by, _, _) = wait_for(lambda: titled_window(PIN_EDIT_BAR_TITLE),
                                     "detached edit toolbar did not open for inline annotations")
        assert not titled_window(EDITOR_TITLE), "standalone editor should not open"
        set_clipboard("UTF8_STRING", OTHER.encode())
        desktop.click(bx + PIN_TOOL_OFFSET["copy"], by + 20)
        wait_for(lambda: (png := clipboard_png()) and pixbuf_png(png).get_pixels() == inline_copy.get_pixels(),
                 "pinned editor did not inherit the three inline tools")
        desktop.request_close(pin_id)
        wait_for(lambda: not titled_window(PIN_TITLE) and not titled_window(PIN_EDIT_BAR_TITLE),
                 "inline annotation pin did not close")
        print("PASS inline pen path, text input and mosaic undo/redo, matching clipboard/PNG/pinned editor", flush=True)

        # 验证截图覆盖层内的 Object 选择移动/Delete/撤销 与 Eraser 工具
        tray.activate("Screenshot")
        overlay, (ox, oy, ow, oh) = wait_for(lambda: titled_window(CAPTURE_TITLE), "capture overlay did not reopen for object/eraser check")
        desktop.focus(overlay)
        desktop.drag(440, 200, 580, 300)
        bar_l, bar_t, bar_w, _, _ = capture_toolbar_rect(580, 300, 200, ow, oh)
        bar_l += ox
        bar_t += oy
        wait_for(
            lambda: (pixel := Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), bar_l + 4, bar_t + 20, 1, 1))
            and is_dark_capture_bar(pixel.get_pixels()),
            "capture toolbar did not appear for object/eraser check",
        )
        desktop.click(*capture_row1_xy(bar_l, bar_t, "shapes", has_history=False))
        desktop.drag(460, 220, 550, 280)
        red_bytes = bytes.fromhex("ff3b30")
        def has_red_at(py):
            region = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), 476, py - 2, 16, 6)
            return bool(region and red_bytes in region.get_pixels())
        wait_for(lambda: has_red_at(220), "capture rectangle did not draw before object/eraser check")
        desktop.click(*capture_row1_xy(bar_l, bar_t, "object", has_history=True))
        desktop.drag(484, 220, 484, 240)
        wait_for(lambda: not has_red_at(220) and has_red_at(240), "capture Object tool did not move rectangle")
        desktop.keys("Delete")
        wait_for(lambda: not has_red_at(240), "capture Delete did not remove selected object")
        desktop.keys("Control_L", "z")
        wait_for(lambda: has_red_at(240), "capture undo did not restore deleted object")
        desktop.click(*capture_row1_xy(bar_l, bar_t, "eraser", has_history=True))
        desktop.click(484, 240)
        wait_for(lambda: not has_red_at(240), "capture Eraser did not remove rectangle")
        desktop.keys("Control_L", "z")
        wait_for(lambda: has_red_at(240), "capture undo did not restore erased rectangle")
        desktop.keys("Escape")
        wait_for(lambda: titled_window(CAPTURE_TITLE), "first Escape closed overlay before exiting active tool")
        desktop.keys("Escape")
        wait_for(lambda: not titled_window(CAPTURE_TITLE), "capture overlay did not close after object/eraser check")
        print("PASS capture overlay Object move/Delete and Eraser with undo", flush=True)

        def configured(key):
            return json.loads((data_dir / "config.json").read_text())[key]

        def click_settings_save(bx, by, bwidth, bheight):
            # 底部 ActionFooterBar 固定吸底；若显示多行错误提示会微增高度，扫描主按钮蓝底中心。
            scan_x = bx + bwidth - 101
            scan_top = by + bheight - 85
            strip = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), scan_x, scan_top, 1, 75)
            if strip is not None:
                pixels = strip.get_pixels()
                stride = strip.get_rowstride()
                ys = [
                    row
                    for row in range(75)
                    if pixels[row * stride + 2] - max(pixels[row * stride], pixels[row * stride + 1]) >= 45
                ]
                if ys:
                    desktop.click(scan_x, scan_top + (ys[0] + ys[-1]) // 2)
                    return
            desktop.click(scan_x, by + bheight - 29)

        tray.activate("Settings")
        settings_id, (x, y, width, height) = wait_for(
            lambda: titled_window(SETTINGS_TITLE), "shortcut settings did not open",
        )
        desktop.focus(settings_id)
        desktop.click(x + width - 157, y + 210)
        time.sleep(0.1)
        save_qa_window("shortcut-recording.png", (x, y, width, height))
        desktop.keys("Control_L", "Alt_L", "Shift_L", "j")
        time.sleep(0.15)
        assert not titled_window(TITLE), "the active hotkey interrupted recording"
        desktop.keys("Escape")
        desktop.click(x + width - 157, y + 210)
        desktop.keys("Control_L", "F8")
        time.sleep(0.08)
        save_qa_window("shortcut-recorded.png", (x, y, width, height))
        desktop.click(x + width - 157, y + 210)
        desktop.keys("Escape")
        click_settings_save(x, y, width, height)
        wait_for(lambda: configured("global_shortcut") == "Ctrl+F8", "clipboard shortcut was not saved after cancel")

        def button_is_accent(bx, by):
            patch = Gdk.pixbuf_get_from_window(
                Gdk.get_default_root_window(), bx - 10, by - 10, 20, 20,
            )
            if patch is None:
                return False
            pixels = patch.get_pixels()
            stride = patch.get_rowstride()
            channels = patch.get_n_channels()
            accent_hits = sum(
                1
                for row in range(0, 20, 2)
                for col in range(0, 20, 2)
                if pixels[row * stride + col * channels + 2]
                - max(pixels[row * stride + col * channels], pixels[row * stride + col * channels + 1]) >= 45
            )
            return accent_hits >= 10

        def start_screenshot_shortcut_record(bx, by, bwidth):
            time.sleep(0.1)
            btn_x = bx + bwidth - 157
            for dy in (359, 376, 394, 412, 342, 430):
                desktop.click(btn_x, by + dy)
                end = time.monotonic() + 0.25
                context = GLib.MainContext.default()
                while time.monotonic() < end:
                    while context.pending():
                        context.iteration(False)
                    if button_is_accent(btn_x, by + dy):
                        return
                    time.sleep(0.025)
            raise AssertionError("could not activate screenshot shortcut Record button")

        desktop.click(x + 87, y + 124)
        start_screenshot_shortcut_record(x, y, width)
        desktop.keys("Control_L", "F8")
        click_settings_save(x, y, width, height)
        time.sleep(0.2)
        assert configured("capture_shortcut") == "Ctrl+Alt+Shift+K", "duplicate shortcut was accepted"
        desktop.click(x + 87, y + 84)
        time.sleep(0.08)
        desktop.click(x + 87, y + 124)
        start_screenshot_shortcut_record(x, y, width)
        desktop.keys("Control_L", "Shift_L", "F9")
        click_settings_save(x, y, width, height)
        wait_for(lambda: configured("capture_shortcut") == "Ctrl+Shift+F9", "recorded screenshot shortcut was not saved")
        desktop.request_close(settings_id)
        wait_for(lambda: not titled_window(SETTINGS_TITLE), "shortcut settings did not close")
        print("PASS settings record native keys, cancel, reject duplicates and persist both shortcuts", flush=True)

        desktop.keys("Control_L", "Alt_L", "Shift_L", "j")
        desktop.keys("Control_L", "Alt_L", "Shift_L", "k")
        time.sleep(0.25)
        assert not titled_window(TITLE) and not titled_window(CAPTURE_TITLE), "retired shortcuts still triggered"
        desktop.keys("Control_L", "F8")
        close()
        desktop.keys("Control_L", "Shift_L", "F9")
        overlay, _ = wait_for(lambda: titled_window(CAPTURE_TITLE), "new screenshot shortcut did not trigger")
        desktop.focus(overlay)
        desktop.keys("Escape")
        wait_for(lambda: not titled_window(CAPTURE_TITLE), "screenshot from the new shortcut stayed open")
        print("PASS new clipboard and screenshot shortcuts work without restart and old keys are released", flush=True)

        def open_shortcut_settings():
            tray.activate("Settings")
            window, bounds = wait_for(lambda: titled_window(SETTINGS_TITLE), "shortcut settings did not reopen")
            desktop.focus(window)
            return window, bounds

        def fill_shortcut(row, shortcut):
            desktop.click(x + 395, y + row)
            desktop.keys("Control_L", "a")
            for char in shortcut:
                if char == "+":
                    desktop.keys("Shift_L", "equal")
                elif char.isupper():
                    desktop.keys("Shift_L", char.lower())
                else:
                    desktop.keys(char)

        def save_shortcut_settings():
            click_settings_save(x, y, width, height)

        def footer():
            return Gdk.pixbuf_get_from_window(
                Gdk.get_default_root_window(), x + 176, y + height - 60, width - 390, 56,
            ).get_pixels()

        config_path = data_dir / "config.json"
        saved = config_path.read_bytes()
        settings_id, (x, y, width, height) = open_shortcut_settings()
        fill_shortcut(210, "Ctrl+F10")
        fill_shortcut(316, "Ctrl+F11")
        before = footer()
        with desktop.occupy_control_key("F11"):
            save_shortcut_settings()
            wait_for(lambda: footer() != before, "conflicting shortcut did not return a save result")
            save_qa_window("native-shortcut-conflict.png", (x, y, width, height))
            assert config_path.read_bytes() == saved, "a conflicting change overwrote the current config"
            with desktop.occupy_control_key("F10"):
                pass
            desktop.keys("Control_L", "F8")
            close()
        print("PASS another X11 client's grab rejects the batch and releases the first new registration", flush=True)

        settings_id, (x, y, width, height) = open_shortcut_settings()
        fill_shortcut(210, "Ctrl+F10")
        before = footer()
        temporary_config = config_path.with_suffix(".tmp")
        temporary_config.mkdir()
        try:
            save_shortcut_settings()
            wait_for(lambda: footer() != before, "failed config write did not return a save result")
            save_qa_window("native-shortcut-write-error.png", (x, y, width, height))
            assert config_path.read_bytes() == saved, "failed write changed the previous config"
            with desktop.occupy_control_key("F10"):
                pass
            desktop.keys("Control_L", "F8")
            close()
        finally:
            temporary_config.rmdir()
        settings_id, (x, y, width, height) = open_shortcut_settings()
        fill_shortcut(210, "Ctrl+F10")
        save_qa_window("native-shortcut-retry-draft.png", (x, y, width, height))
        save_shortcut_settings()
        wait_for(lambda: configured("global_shortcut") == "Ctrl+F10", "retry did not save the shortcut")
        desktop.request_close(settings_id)
        wait_for(lambda: not titled_window(SETTINGS_TITLE), "shortcut settings did not close after retry")
        desktop.keys("Control_L", "F10")
        close()
        print("PASS failed config write restored the old shortcut and a subsequent save applied the new one", flush=True)

        settings_id, (x, y, width, height) = open_shortcut_settings()
        fill_shortcut(210, "Ctrl+2")
        fill_shortcut(316, "Ctrl+F10")
        save_shortcut_settings()
        wait_for(lambda: (configured("global_shortcut"), configured("pin_shortcut")) == ("Ctrl+2", "Ctrl+F10"),
                 "two active shortcuts could not be swapped")
        desktop.request_close(settings_id)
        wait_for(lambda: not titled_window(SETTINGS_TITLE), "swapped shortcuts left settings open")
        desktop.keys("Control_L", "2")
        panel_id, (panel_x, panel_y, _, _) = panel_width(380)
        desktop.focus(panel_id)
        search("needle")
        desktop.click(panel_x + 48, panel_y + 80)
        desktop.keys("Control_L", "F10")
        pin, _ = wait_for(lambda: titled_window(PIN_TITLE), "swapped pin shortcut did not trigger")
        desktop.request_close(pin)
        wait_for(lambda: not titled_window(PIN_TITLE), "pin from the swapped shortcut did not close")
        close()
        with sqlite3.connect(f"file:{data_dir / 'clips.db'}?mode=ro", uri=True) as connection:
            before_tray_pin = connection.execute(
                "SELECT COUNT(*) FROM pin_workspace_items"
            ).fetchone()[0]
        desktop.keys("Control_L", "F10")
        pin, _ = wait_for(
            lambda: titled_window(PIN_TITLE),
            "tray pin shortcut did not pin latest item when panel was closed",
        )

        def tray_pin_row():
            with sqlite3.connect(f"file:{data_dir / 'clips.db'}?mode=ro", uri=True) as connection:
                return connection.execute(
                    "SELECT COUNT(*), MAX(id) FROM pin_workspace_items"
                ).fetchone()

        _, tray_pin_id = wait_for(
            lambda: (row := tray_pin_row()) if tray_pin_row()[0] == before_tray_pin + 1 else None,
            "tray pin shortcut did not persist a new workspace item",
        )
        with sqlite3.connect(f"file:{data_dir / 'clips.db'}?mode=ro", uri=True) as connection:
            pinned_text, = connection.execute(
                "SELECT text_content FROM pin_workspace_items WHERE id = ?",
                (tray_pin_id,),
            ).fetchone()
            assert pinned_text != SENSITIVE, "tray pin shortcut leaked a sensitive clipboard item"
        desktop.request_close(pin)
        wait_for(lambda: not titled_window(PIN_TITLE), "tray pin window did not close")
        print("PASS exchanging active clipboard and pin chords routes both keys to the new actions", flush=True)

        favorite, ordinary = "cleanupkeepfixture", "cleanupremovefixture"
        for value in (favorite, ordinary):
            set_clipboard("UTF8_STRING", value.encode())
            wait_for(lambda: ("text", value, None) in rows(), "history cleanup fixture did not reach storage")
        database = data_dir / "clips.db"
        with sqlite3.connect(database) as connection:
            connection.execute("UPDATE clips SET is_favorite = 1 WHERE text_content = ?", (favorite,))
            for value in (favorite, ordinary):
                connection.execute(
                    "INSERT INTO translation_history "
                    "(clip_id, provider, source_language, target_language, source_hash, source_text, translated_text, created_at) "
                    "SELECT id, 'libretranslate', 'en', 'zh-CN', ?, text_content, '测试译文', ? "
                    "FROM clips WHERE text_content = ?",
                    (value, int(time.time()), value),
                )

        def cleanup_state():
            with sqlite3.connect(f"file:{database}?mode=ro", uri=True) as connection:
                clips = connection.execute("SELECT id, is_favorite FROM clips ORDER BY id").fetchall()
                pins = connection.execute("SELECT id, revision_id FROM pin_workspace_items ORDER BY id").fetchall()
                indexed = connection.execute(
                    "SELECT text_content FROM clips_fts WHERE clips_fts MATCH ? ORDER BY text_content",
                    (f"{favorite} OR {ordinary}",),
                ).fetchall()
                translations = connection.execute(
                    "SELECT source_hash FROM translation_history WHERE source_hash IN (?, ?) ORDER BY source_hash",
                    (favorite, ordinary),
                ).fetchall()
                return clips, pins, indexed, translations

        before = cleanup_state()
        assert before[1] and before[2] == before[3] == [(favorite,), (ordinary,)]
        settings_id, (x, y, width, height) = open_shortcut_settings()
        desktop.click(x + 87, y + 204)
        desktop.scroll_down(x + width - 110, y + height - 120)
        desktop.scroll_down(x + width - 110, y + height - 120)
        desktop.scroll_down(x + width - 110, y + height - 120)
        # 扫描右对齐危险按钮 / ConfirmBar 确认按钮定位 Y 中心（避免 ScrollView 内容高度变化导致偏移）。
        clear_btn_x = x + width - 120

        def find_action_y():
            strip = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), clear_btn_x, y + height - 165, 1, 100)
            if strip is not None:
                sp, ss = strip.get_pixels(), strip.get_rowstride()
                reds = [row for row in range(100) if sp[row * ss] - max(sp[row * ss + 1], sp[row * ss + 2]) > 35]
                if reds:
                    return y + height - 165 + (reds[0] + reds[-1]) // 2
            return y + height - 116

        def confirmation_open():
            # 检测右栏 ConfirmBar 左侧危险提示文字与边框的红色通道，避开未打开时的普通标题文本。
            region = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x + 218, y + height - 165, 180, 100)
            if region is None:
                return False
            pixels = region.get_pixels()
            stride = region.get_rowstride()
            channels = region.get_n_channels()
            return any(
                pixels[row * stride + col * channels]
                - max(pixels[row * stride + col * channels + 1], pixels[row * stride + col * channels + 2]) > 45
                for row in range(100)
                for col in range(0, 180, 2)
            )

        assert not confirmation_open()
        desktop.click(clear_btn_x, find_action_y())
        wait_for(confirmation_open, "history cleanup did not ask for confirmation")
        assert cleanup_state() == before, "opening a confirmation removed history"
        save_qa_window("clear-history-confirm.png", (x, y, width, height))
        desktop.click(x + width - 233, find_action_y())
        wait_for(lambda: not confirmation_open(), "cancel did not dismiss the history confirmation")
        assert cleanup_state() == before, "cancel mutated history"
        desktop.click(clear_btn_x, find_action_y())
        wait_for(confirmation_open, "history confirmation did not reopen")
        desktop.click(x + 87, y + 84)
        desktop.click(x + 87, y + 204)
        desktop.scroll_down(x + width - 110, y + height - 120)
        desktop.scroll_down(x + width - 110, y + height - 120)
        desktop.scroll_down(x + width - 110, y + height - 120)
        wait_for(lambda: not confirmation_open(), "changing settings pages retained the confirmation")
        assert cleanup_state() == before, "changing pages mutated history"
        desktop.click(clear_btn_x, find_action_y())
        wait_for(confirmation_open, "history confirmation did not reopen after changing pages")
        desktop.click(clear_btn_x, find_action_y())
        expected = ([clip for clip in before[0] if clip[1]], before[1], [(favorite,)], [(favorite,)])
        wait_for(lambda: cleanup_state() == expected, "history cleanup did not preserve favorites, pins, FTS and translations")
        assert get_clipboard("UTF8_STRING").decode() == ordinary, "history cleanup replaced the system clipboard"
        desktop.request_close(settings_id)
        wait_for(lambda: not titled_window(SETTINGS_TITLE), "cleanup settings did not close")
        print("PASS settings cleanup requires confirmation and keeps favorites, pins and the current clipboard", flush=True)

        with sqlite3.connect(data_dir / "clips.db") as connection:
            kept_rows = connection.execute("SELECT COUNT(*) FROM clips").fetchone()[0]
            base_order = connection.execute("SELECT COALESCE(MAX(use_order), 0) FROM clips").fetchone()[0]
            base_time = int(time.time()) - 200
            for idx in range(1, 111):
                body = f"page-qa-{idx:03d}"
                digest = f"page-qa-hash-{idx:03d}"
                connection.execute(
                    "INSERT INTO clips(content_type, text_content, content_hash, is_favorite, created_at, byte_size, use_order) "
                    "VALUES ('text', ?, ?, 0, ?, ?, ?)",
                    (body, digest, base_time + idx, len(body), base_order + idx),
                )
            connection.execute(
                "INSERT INTO schema_meta(key, value) VALUES ('clip_use_order', ?) "
                "ON CONFLICT(key) DO UPDATE SET value = MAX(CAST(value AS INTEGER), CAST(excluded.value AS INTEGER))",
                (str(base_order + 110),),
            )

        tray.activate("Open Clipboard")
        panel_id, (px, py, pwidth, pheight) = panel_width(380)
        desktop.focus(panel_id)
        time.sleep(0.25)
        # 无“查看更多”底栏，依赖滚动/键盘触底自动分页超过 50 与 100 条。
        desktop.keys("End")
        time.sleep(0.25)
        desktop.keys("End")
        time.sleep(0.25)
        desktop.keys("End")
        time.sleep(0.15)
        for _ in range(kept_rows):
            desktop.keys("Up")
        time.sleep(0.15)
        desktop.keys("Control_L", "c")
        wait_for(
            lambda: get_clipboard("UTF8_STRING").decode() == "page-qa-001",
            "pagination beyond 50 and 100 items did not expose page-qa-001",
        )
        close()
        print("PASS main list offset pagination loads beyond 50 and 100 items", flush=True)

        second = subprocess.run([binary, "--open"], env=env, timeout=4)
        assert second.returncode == 0
        panel()
        tray.activate("Quit")
        assert process.wait(timeout=5) == 0
        print("PASS second launch forwarded to the running instance and tray quit exited", flush=True)
    except Exception:
        save_failure_frame()
        raise
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=5)
        target.destroy()
        desktop.close_display(desktop.display)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="clippy-slint-x11-") as temporary:
        run(str(Path(sys.argv[1]).resolve(strict=True)), Path(temporary))

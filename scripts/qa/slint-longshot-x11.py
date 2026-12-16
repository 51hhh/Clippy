from pathlib import Path
import json
import os
import runpy
import subprocess
import sys
import tempfile
import time


qa = runpy.run_path(str(Path(__file__).with_name("slint-x11.py")))
Gdk, GdkPixbuf, GLib, Gtk = (qa[name] for name in ("Gdk", "GdkPixbuf", "GLib", "Gtk"))
wait_for, window = qa["wait_for"], qa["titled_window"]
LONGSHOT, LONGSHOT_PREVIEW, CAPTURE, VIEWER, PIN = (
    qa[name]
    for name in (
        "LONGSHOT_TITLE",
        "LONGSHOT_PREVIEW_TITLE",
        "CAPTURE_TITLE",
        "VIEWER_TITLE",
        "PIN_TITLE",
    )
)
VIEW_WIDTH, VIEW_HEIGHT = 320, 240
PAGE_END, STEP, HEADER_HEIGHT, FOOTER_HEIGHT = 72, 24, 24, 24
HEADER = (24, 52, 86)
FOOTER = (86, 52, 24)
WHEEL_BUTTON = {"down": 5, "up": 4, "left": 6, "right": 7}
TRAY_FINISH = "Finish scrolling capture"
TRAY_CANCEL = "Cancel scrolling capture"
HUD_ELEVATED = (b"\xff\xff\xff", b"\xf1\xf1\xf6", b"\x1d\x20\x26", b"\x26\x2a\x32", b"\x20\x23\x2a")


def texture(x, y):
    x, y = x // 4 * 4, y // 4 * 4
    value = ((y * 10007 + x * x * 31337) ^ (x * y * 46273)) & 0xFFFFFF
    return tuple((value >> bit) & 255 for bit in (16, 8, 0))


def display_pixel(x, y):
    pixel = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), x, y, 1, 1)
    return pixel.get_pixels()[:3] if pixel else None


def pump_glib(duration=0.05):
    end = time.monotonic() + duration
    while time.monotonic() < end:
        while GLib.MainContext.default().pending():
            GLib.MainContext.default().iteration(False)
        time.sleep(0.01)


class Page:
    def __init__(self):
        self.window = Gtk.Window(title="Clippy QA scrollable page")
        self.window.set_decorated(False)
        self.window.set_default_size(VIEW_WIDTH, VIEW_HEIGHT)
        self.window.move(400, 180)
        self.screen = Gtk.Image()
        self.window.add(self.screen)
        self.window.add_events(Gdk.EventMask.SCROLL_MASK | Gdk.EventMask.SMOOTH_SCROLL_MASK)
        self.window.connect("scroll-event", self.scroll)
        self.position = (0, 0)
        self.events = []
        self.header, self.footer, self.flat = False, False, False
        self.paint_position(self.position)
        self.window.show_all()
        _, self.x, self.y = self.window.get_window().get_origin()

    def paint_position(self, position):
        self.position = position
        if self.flat:
            gray = 64 + position[1] // 2
            pixels = bytes([gray]) * VIEW_WIDTH * VIEW_HEIGHT * 3
        else:
            offset_x, offset_y = position
            rows = []
            start_y = HEADER_HEIGHT if self.header else 0
            end_y = VIEW_HEIGHT - FOOTER_HEIGHT if self.footer else VIEW_HEIGHT
            if self.header:
                rows.append(bytes(HEADER) * VIEW_WIDTH * HEADER_HEIGHT)
            for y in range(start_y, end_y, 4):
                line = b"".join(
                    bytes(texture(offset_x + x, offset_y + y)) * 4
                    for x in range(0, VIEW_WIDTH, 4)
                )
                rows.append(line * 4)
            if self.footer:
                rows.append(bytes(FOOTER) * VIEW_WIDTH * FOOTER_HEIGHT)
            pixels = b"".join(rows)
        image = GdkPixbuf.Pixbuf.new_from_bytes(
            GLib.Bytes.new(pixels),
            GdkPixbuf.Colorspace.RGB,
            False,
            8,
            VIEW_WIDTH,
            VIEW_HEIGHT,
            VIEW_WIDTH * 3,
        )
        self.screen.set_from_pixbuf(image)
        return GLib.SOURCE_REMOVE

    def prepare(self, position=(0, 0), header=False, footer=False, flat=False):
        self.window.present()
        self.events.clear()
        self.header, self.footer, self.flat = header, footer, flat
        self.paint_position(position)
        expected = texture(24 + position[0], 60 + position[1]) if not flat else (64, 64, 64)
        wait_for(
            lambda: display_pixel(self.x + 24, self.y + 60) == bytes(expected),
            "source page did not paint",
        )

    def jump(self, position):
        self.paint_position(position)
        expected = texture(24 + position[0], 60 + position[1]) if not self.flat else (64, 64, 64)
        wait_for(
            lambda: display_pixel(self.x + 24, self.y + 60) == bytes(expected),
            "jumped page position did not paint",
        )

    def scroll(self, _, event):
        if event.direction == Gdk.ScrollDirection.SMOOTH:
            ok, dx, dy = event.get_scroll_deltas()
            if not ok or (dx == 0 and dy == 0):
                return False
            if abs(dy) >= abs(dx):
                direction, axis = ("down", (0, STEP)) if dy > 0 else ("up", (0, -STEP))
            else:
                direction, axis = ("right", (STEP, 0)) if dx > 0 else ("left", (-STEP, 0))
        else:
            direction, axis = {
                Gdk.ScrollDirection.DOWN: ("down", (0, STEP)),
                Gdk.ScrollDirection.UP: ("up", (0, -STEP)),
                Gdk.ScrollDirection.LEFT: ("left", (-STEP, 0)),
                Gdk.ScrollDirection.RIGHT: ("right", (STEP, 0)),
            }[event.direction]
        self.events.append(direction)
        next_position = tuple(
            max(0, min(PAGE_END, value + delta)) for value, delta in zip(self.position, axis)
        )
        self.paint_position(next_position)
        return True


def tray_contains(tray, title):
    _, items = tray.menu_items()
    return any(props.get("label") == title and props.get("enabled", True) for _, props in items)


def assert_outside(bounds, page):
    x, y, width, height = bounds
    outside = (
        x + width <= page.x
        or x >= page.x + VIEW_WIDTH
        or y + height <= page.y
        or y >= page.y + VIEW_HEIGHT
    )
    assert outside, (bounds, (page.x, page.y, VIEW_WIDTH, VIEW_HEIGHT))


def ready_hud(page):
    def ready():
        found = window(LONGSHOT)
        if found:
            _, (x, y, width, _) = found
            if display_pixel(x + 6, y + 24) in HUD_ELEVATED:
                return found
        return None

    win_id, bounds = wait_for(ready, "longshot HUD did not become ready")
    assert_outside(bounds, page)
    preview = window(LONGSHOT_PREVIEW)
    if preview:
        assert_outside(preview[1], page)
    return win_id, bounds


def open_longshot(tray, desktop, page):
    tray.activate("Screenshot")
    capture, (screen_x, screen_y, screen_width, screen_height) = wait_for(
        lambda: window(CAPTURE), "screenshot overlay did not open"
    )
    desktop.focus(capture)
    left, top = page.x, page.y
    right, bottom = left + VIEW_WIDTH, top + VIEW_HEIGHT
    desktop.drag(left, top, right, bottom)
    toolbar_x, toolbar_y, toolbar_width, _, _ = qa["capture_toolbar_rect"](
        right - screen_x, bottom - screen_y, top - screen_y, screen_width, screen_height,
    )
    toolbar_x += screen_x
    toolbar_y += screen_y
    wait_for(
        lambda: qa["is_dark_capture_bar"](display_pixel(toolbar_x + 4, toolbar_y + 20)),
        "capture toolbar did not appear",
    )
    desktop.click(*qa["capture_row1_xy"](toolbar_x, toolbar_y, "longshot"))
    return ready_hud(page)


def hud_button(desktop, bounds, offset_from_right, y_offset=23):
    x, y, width, _ = bounds
    point = (x + width - offset_from_right, y + y_offset)
    desktop.click(*point)
    return point


def manual_wheel_steps(desktop, page, direction, steps):
    wheel_x, wheel_y = page.x + VIEW_WIDTH // 2, page.y + VIEW_HEIGHT // 2
    button = WHEEL_BUTTON[direction]
    for _ in range(steps):
        desktop.wheel(wheel_x, wheel_y, count=1, button=button)
        pump_glib(0.28)
    pump_glib(0.35)


def save_result(desktop, page, shots, undo=False):
    _, bounds = ready_hud(page)
    if undo:
        hud_button(desktop, bounds, 195)
        pump_glib(0.22)
    hud_button(desktop, bounds, 59)
    viewer_id, (x, y, width, height) = wait_for(
        lambda: window(VIEWER), "stitched image did not open"
    )
    before = set(shots.glob("*.png"))
    desktop.click(round(x + width / 2 + 80), y + height - 97)
    output = wait_for(
        lambda: next(iter(set(shots.glob("*.png")) - before), None),
        "could not save stitched PNG",
    )
    desktop.request_close(viewer_id)
    wait_for(lambda: not window(VIEWER), "viewer stayed open")
    return qa["pixbuf_png"](output.read_bytes())


def assert_pixels(image, width, height, header=False, footer=False, flat=False):
    assert (image.get_width(), image.get_height()) == (width, height), (
        image.get_width(),
        image.get_height(),
        width,
        height,
    )
    channels, stride, pixels = image.get_n_channels(), image.get_rowstride(), image.get_pixels()
    for y in range(height):
        for x in range(width):
            if flat:
                expected = (64, 64, 64)
            elif header and y < HEADER_HEIGHT:
                expected = HEADER
            elif footer and y >= height - FOOTER_HEIGHT:
                expected = FOOTER
            else:
                expected = texture(x, y)
            base = y * stride + x * channels
            assert pixels[base : base + 3] == bytes(expected), (
                x,
                y,
                pixels[base : base + 3],
                expected,
            )


def verify_direct_outputs(desktop, page, shots, header=False, footer=False):
    _, bounds = ready_hud(page)
    before = set(shots.glob("*.png"))
    hud_button(desktop, bounds, 127)  # Save PNG
    saved = wait_for(
        lambda: next(iter(set(shots.glob("*.png")) - before), None),
        "direct longshot save did not create PNG",
    )
    assert_pixels(
        qa["pixbuf_png"](saved.read_bytes()),
        VIEW_WIDTH,
        VIEW_HEIGHT + PAGE_END,
        header=header,
        footer=footer,
    )
    hud_button(desktop, bounds, 161)  # Copy
    copied = wait_for(qa["clipboard_png"], "direct longshot copy did not publish PNG")
    assert_pixels(
        qa["pixbuf_png"](copied),
        VIEW_WIDTH,
        VIEW_HEIGHT + PAGE_END,
        header=header,
        footer=footer,
    )
    hud_button(desktop, bounds, 93)  # Pin
    pin_id, _ = wait_for(lambda: window(PIN), "direct longshot pin did not open")
    desktop.request_close(pin_id)
    wait_for(lambda: not window(PIN), "pin did not close")
    assert window(LONGSHOT) and not window(VIEWER) and not window(qa["EDITOR_TITLE"])
    print(
        "PASS direct longshot copy, atomic PNG and pinned image without opening the editor",
        flush=True,
    )


def run(binary, root):
    tray, desktop, page = qa["Tray"](), qa["Desktop"](), Page()
    data, shots = root / "data" / "com.clippy.qa.slint", root / "shots"
    data.mkdir(parents=True, mode=0o700)
    (data / "config.json").write_text(
        json.dumps(
            {
                "auto_paste": False,
                "max_history": 200,
                "storage_mode": "memory",
                "theme": "dark",
                "screenshot_save_dir": str(shots),
                "screenshot_filename_template": "scroll.png",
            }
        )
    )
    env = dict(os.environ, XDG_DATA_HOME=str(root / "data"), XDG_CONFIG_HOME=str(root / "config"))
    app = subprocess.Popen([binary], env=env)
    try:
        wait_for(lambda: tray.address, "no tray registration")
        assert not tray_contains(tray, TRAY_FINISH)
        assert not tray_contains(tray, TRAY_CANCEL)

        # 1. 全四方向纯用户手动滚轮穿透长截图（向下含顶底栏防重影 + 向上 + 向左 + 向右含 Undo）
        for direction, start, fixed_hdr, fixed_ftr, undo in (
            ("down", (0, 0), True, True, False),
            ("up", (0, PAGE_END), False, False, False),
            ("left", (PAGE_END, 0), False, False, False),
            ("right", (0, 0), False, False, True),
        ):
            page.prepare(start, header=fixed_hdr, footer=fixed_ftr)
            open_longshot(tray, desktop, page)
            assert tray_contains(tray, TRAY_FINISH)
            assert tray_contains(tray, TRAY_CANCEL)
            steps = PAGE_END // STEP
            manual_wheel_steps(desktop, page, direction, steps)
            assert page.events == [direction] * steps, page.events
            if direction == "down":
                verify_direct_outputs(
                    desktop, page, shots, header=fixed_hdr, footer=fixed_ftr
                )
            long = save_result(desktop, page, shots, undo=undo)
            extension = PAGE_END - STEP * int(undo)
            width = VIEW_WIDTH + (extension if direction in ("left", "right") else 0)
            height = VIEW_HEIGHT + (extension if direction in ("down", "up") else 0)
            assert_pixels(long, width, height, header=fixed_hdr, footer=fixed_ftr)
            print(
                f"PASS manual {direction}: desktop wheel stitched exact {width}×{height} PNG",
                flush=True,
            )

        # 1b. 同一会话内任意 下 -> 右 -> 上(跨原点) -> 左(跨原点) -> 下 全向 2D 手动滚轮拼接
        page.prepare((STEP, STEP))
        open_longshot(tray, desktop, page)
        expected_sequence = ["down", "right", "up", "up", "left", "left", "down", "down"]
        for direction in expected_sequence:
            manual_wheel_steps(desktop, page, direction, 1)
        assert page.events == expected_sequence, page.events
        stitched_2d = save_result(desktop, page, shots)
        assert_pixels(stitched_2d, VIEW_WIDTH + 2 * STEP, VIEW_HEIGHT + 2 * STEP)
        print(
            f"PASS arbitrary multi-direction 2D scroll within one session: {VIEW_WIDTH + 2 * STEP}×{VIEW_HEIGHT + 2 * STEP} PNG",
            flush=True,
        )

        # 2. 快速跳屏失配 (TrackingLost) 后用户回滚自愈
        page.prepare((0, 0))
        open_longshot(tray, desktop, page)
        manual_wheel_steps(desktop, page, "down", 1)
        page.jump((0, 400))
        pump_glib(0.28)
        assert window(LONGSHOT) is not None and tray_contains(tray, TRAY_FINISH)
        page.jump((0, 24))
        pump_glib(0.22)
        manual_wheel_steps(desktop, page, "down", (PAGE_END - STEP) // STEP)
        recovered = save_result(desktop, page, shots)
        assert_pixels(recovered, VIEW_WIDTH, VIEW_HEIGHT + PAGE_END)
        print(
            "PASS fast jump TrackingLost preserved session and recovered on manual scroll back",
            flush=True,
        )

        # 3. 低纹理页面保持首帧，且托盘取消 / Escape 取消清理全部窗口
        page.prepare((0, 0), flat=True)
        open_longshot(tray, desktop, page)
        manual_wheel_steps(desktop, page, "down", 1)
        assert_pixels(save_result(desktop, page, shots), VIEW_WIDTH, VIEW_HEIGHT, flat=True)
        print("PASS low-texture manual scroll preserved the unmodified first frame", flush=True)

        page.prepare((0, 0))
        open_longshot(tray, desktop, page)
        tray.activate(TRAY_CANCEL)
        wait_for(
            lambda: not window(LONGSHOT) and not window(LONGSHOT_PREVIEW),
            "tray cancel did not close longshot HUD/preview",
        )
        assert not tray_contains(tray, TRAY_FINISH)

        open_longshot(tray, desktop, page)
        identifier, _ = ready_hud(page)
        desktop.focus(identifier)
        desktop.keys("Escape")
        wait_for(
            lambda: not window(LONGSHOT) and not window(LONGSHOT_PREVIEW),
            "Escape did not close longshot HUD/preview",
        )
        print("PASS tray cancel and Escape dismissed both HUD and preview cleanly", flush=True)
    except Exception:
        qa["save_failure_frame"]()
        raise
    finally:
        if app.poll() is None:
            app.terminate()
            app.wait(timeout=5)
        page.window.destroy()
        desktop.close_display(desktop.display)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="clippy-slint-x11-longshot-") as temporary:
        run(str(Path(sys.argv[1]).resolve(strict=True)), Path(temporary))

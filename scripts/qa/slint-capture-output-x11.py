"""通过截图工具栏验收贴图和本地识字。"""

import json
import os
from pathlib import Path
import runpy
import sqlite3
import subprocess
import sys
import tempfile
import time

qa = runpy.run_path(str(Path(__file__).with_name("slint-x11.py")))
Gtk, Gdk = qa["Gtk"], qa["Gdk"]
wait_for, titled_window = qa["wait_for"], qa["titled_window"]
TEXT = "CLIPPY 271"


def run(binary, root):
    tray, desktop = qa["Tray"](), qa["Desktop"]()
    scene = Gtk.Window(title="Clippy capture text fixture")
    scene.set_decorated(False)
    scene.set_default_size(420, 170)
    scene.move(230, 90)
    label = Gtk.Label()
    label.set_markup(f'<span font="DejaVu Sans Bold 38" foreground="#181818">{TEXT}</span>')
    scene.add(label)
    css = Gtk.CssProvider()
    css.load_from_data(b"window { background: #ffffff; }")
    scene.get_style_context().add_provider(css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
    scene.show_all()
    _, (sx, sy, sw, sh) = wait_for(
        lambda: titled_window(scene.get_title()), "capture fixture did not open",
    )
    left, top, right, bottom = sx + 10, sy + 10, sx + sw - 10, sy + sh - 10

    data = root / "data" / "com.clippy.qa.slint"
    data.mkdir(parents=True, mode=0o700)
    (data / "config.json").write_text(json.dumps({
        "language": "en", "theme": "light", "max_history": 50, "ocr_enabled": True, "storage_mode": "disk",
        "pin_shortcut": "Ctrl+F10",
    }))
    env = dict(os.environ, XDG_DATA_HOME=str(root / "data"), XDG_CONFIG_HOME=str(root / "config"))
    process = subprocess.Popen([binary], env=env)

    def open_capture(marked):
        tray.activate("Screenshot")
        overlay, (ox, oy, width, height) = wait_for(
            lambda: titled_window(qa["CAPTURE_TITLE"]), "capture overlay did not open",
        )
        desktop.focus(overlay)
        time.sleep(0.15)
        desktop.drag(left, top, right, bottom)
        bar_left, bar_top, bar_width, _, _ = qa["capture_toolbar_rect"](
            right - ox, bottom - oy, top - oy, width, height,
        )
        bar_left += ox
        bar_top += oy
        wait_for(
            lambda: qa["is_dark_capture_bar"](
                Gdk.pixbuf_get_from_window(
                    Gdk.get_default_root_window(), bar_left + 4, bar_top + 20, 1, 1,
                ).get_pixels()
            ),
            "selected region did not show its toolbar",
        )
        if marked:
            desktop.click(*qa["capture_row1_xy"](bar_left, bar_top, "shapes"))
            desktop.drag(left + 12, top + 12, left + 58, top + 46)
        return bar_left, bar_top, bar_width

    def close(window, title):
        desktop.request_close(window)
        wait_for(lambda: not titled_window(title), f"{title} stayed open")

    def copy_pin(pin, bounds):
        desktop.focus(pin)
        qa["set_clipboard"]("UTF8_STRING", b"before copying pin")
        x, y, width, height = bounds
        desktop.move(desktop.display, 0, x + width // 2, y + height // 2, 0)
        desktop.sync(desktop.display, 0)
        time.sleep(0.12)
        copy_dx = width // 2 + (23 if width >= 276 else (8 if width >= 188 else 7))
        desktop.click(x + copy_dx, y + 25)
        data = wait_for(qa["clipboard_png"], "pin copy did not produce an image")
        return qa["pixbuf_png"](data).get_pixels()

    try:
        wait_for(lambda: tray.address, "no tray registration")
        bar_left, bar_top, bar_width = open_capture(marked=True)
        desktop.click(*qa["capture_row1_xy"](bar_left, bar_top, "copy", has_history=True))
        png = wait_for(qa["clipboard_png"], "selection copy did not finish")
        expected = qa["pixbuf_png"](png)
        assert (expected.get_width(), expected.get_height()) == (right - left, bottom - top)
        assert bytes.fromhex("ff3b30") in expected.get_pixels(), "marked fixture lost its rectangle"
        wait_for(lambda: not titled_window(qa["CAPTURE_TITLE"]), "selection copy did not close the overlay")

        expected_bounds = (left, top, right - left, bottom - top)

        def pin_in_place():
            match = titled_window(qa["PIN_TITLE"])
            if not match:
                return None
            _, (bx, by, bw, bh) = match
            if (
                abs(bx - expected_bounds[0]) <= 4
                and abs(by - expected_bounds[1]) <= 4
                and abs(bw - expected_bounds[2]) <= 4
                and abs(bh - expected_bounds[3]) <= 4
            ):
                return match
            return None

        bar_left, bar_top, bar_width = open_capture(marked=True)
        desktop.click(*qa["capture_row1_xy"](bar_left, bar_top, "pin", has_history=True))
        pin, bounds = wait_for(
            pin_in_place, f"direct pin did not match capture bounds {expected_bounds}",
        )
        assert copy_pin(pin, bounds) == expected.get_pixels(), "direct pin pixels differ from selection copy"
        close(pin, qa["PIN_TITLE"])

        tray.activate("Pinned Workspace")
        workspace, (x, y, _, _) = wait_for(
            lambda: titled_window(qa["WORKSPACE_TITLE"]), "saved screenshot workspace did not open",
        )
        desktop.focus(workspace)
        desktop.click(x + 315, y + 370)
        pin, bounds = wait_for(
            pin_in_place, f"workspace pin did not restore capture bounds {expected_bounds}",
        )
        assert copy_pin(pin, bounds) == expected.get_pixels(), "restored pin pixels differ from selection copy"
        close(pin, qa["PIN_TITLE"])
        close(workspace, qa["WORKSPACE_TITLE"])
        print("PASS screenshot toolbar pins in-place exact-size pixels and restores them from the workspace", flush=True)

        def image_clip_count():
            db = data / "clips.db"
            if not db.is_file():
                return 0
            with sqlite3.connect(db) as conn:
                row = conn.execute("SELECT COUNT(*) FROM clips WHERE content_type = 'image'").fetchone()
            return int(row[0]) if row else 0

        clips_before = image_clip_count()
        qa["set_clipboard"]("UTF8_STRING", b"before copy-then-pin")
        bar_left, bar_top, bar_width = open_capture(marked=False)
        desktop.click(*qa["capture_row1_xy"](bar_left, bar_top, "copy", has_history=False))
        copy_png = wait_for(qa["clipboard_png"], "copy-then-pin copy did not finish")
        copied_pixels = qa["pixbuf_png"](copy_png).get_pixels()
        wait_for(lambda: not titled_window(qa["CAPTURE_TITLE"]), "copy-then-pin overlay did not close")
        wait_for(lambda: image_clip_count() > clips_before, "copied capture did not persist to history")
        desktop.keys("Control_L", "F10")
        pin, bounds = wait_for(
            pin_in_place, f"Ctrl+F10 PinLatest after copy did not match capture bounds {expected_bounds}",
        )
        assert copy_pin(pin, bounds) == copied_pixels, "copy-then-pin pixels differ from selection copy"
        close(pin, qa["PIN_TITLE"])
        print("PASS capture-to-copy then PinLatest opens in-place with original selection bounds", flush=True)

        qa["set_clipboard"]("UTF8_STRING", b"before recognizing selection")
        bar_left, bar_top, bar_width = open_capture(marked=False)
        desktop.click(*qa["capture_row1_xy"](bar_left, bar_top, "recognize"))
        probe_xy = qa["capture_recognize_popup_probe_xy"](bar_left, bar_top, bar_width, 40, 0)
        popup_xy = qa["capture_recognize_popup_xy"](bar_left, bar_top, bar_width, 40, 0)
        wait_for(
            lambda: (pix := Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), probe_xy[0], probe_xy[1], 1, 1))
            and qa["is_dark_capture_bar"](pix.get_pixels()),
            "recognize popup did not appear",
        )
        desktop.click(*popup_xy)
        vision, bounds = wait_for(lambda: titled_window(qa["IMAGE_TEXT_TITLE"]), "direct OCR did not open")
        desktop.focus(vision)
        x, y, width, height = bounds

        def recognized():
            desktop.click(x + width - 340, y + height - 27)
            try:
                return TEXT.encode() in qa["get_clipboard"]("UTF8_STRING")
            except subprocess.CalledProcessError:
                return False

        wait_for(recognized, "direct OCR did not recognize the captured text", timeout=15)
        qa["save_qa_window"]("capture-output-ocr.png", bounds)
        close(vision, qa["IMAGE_TEXT_TITLE"])
        print("PASS screenshot toolbar opens local recognition and copies the selected fixture text", flush=True)

        tray.activate("Quit")
        assert process.wait(timeout=8) == 0
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=8)
        scene.destroy()
        desktop.close_display(desktop.display)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="clippy-capture-output-") as directory:
        run(sys.argv[1], Path(directory))

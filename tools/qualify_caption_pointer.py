"""Check that controls in the window's top row take real mouse input.

The top row is the native caption: free space must answer HTCAPTION so the
window drags, while every control drawn in it must answer HTCLIENT so a click
reaches it. Hit testing alone runs on any desktop. The final check clicks
Settings' Back to Workspace and drags a panel with the physical mouse, so it runs on
the visible desktop: it places a disposable, silent player, restores the
pointer and the previously focused window afterwards, and touches nothing
else.

    python tools/qualify_caption_pointer.py <dekzer.exe> <output>
"""
import ctypes as C
import json
import os
import subprocess
import sys
import time
import traceback
from ctypes import wintypes as W
from pathlib import Path

from capture_interface import modified_key
from capture_reference_workspaces import capture, named_controls
from qualify_spectrum import find_window
from qualify_settings import windows_effects

u = C.windll.user32
u.SetThreadDpiAwarenessContext(C.c_void_p(-4))
u.WindowFromPoint.argtypes = [W.POINT]
u.WindowFromPoint.restype = W.HWND
u.GetForegroundWindow.restype = W.HWND

HTCLIENT, HTCAPTION = 1, 2
NATIVE = {"Minimize": 8, "Maximize": 9, "Restore": 9, "Close": 20}
BACK = "Back to Workspace"


def wait(check, message, timeout=6.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.05)
    raise RuntimeError(message)


def lparam(x, y):
    return ((y & 0xFFFF) << 16) | (x & 0xFFFF)


def hit(hwnd, x, y):
    """The window's answer to WM_NCHITTEST with the pointer resting at x, y."""
    if u.WindowFromPoint(W.POINT(x, y)) != hwnd:
        raise RuntimeError("The test player does not own the hit-test point")
    if not u.SetCursorPos(x, y):
        raise C.WinError()
    # GPUI resolves the native area from its current pointer, which is updated
    # by both client and nonclient mouse messages as the cursor crosses chrome.
    time.sleep(0.08)
    return u.SendMessageW(hwnd, 0x84, 0, lparam(x, y))


def top_row(hwnd, header):
    r = W.RECT()
    u.GetWindowRect(hwnd, C.byref(r))
    return [c for c in named_controls(hwnd, r.top, r.top + header)
            if c["kind"] in {"Button", "TabItem", "ComboBox", "MenuItem", "SplitButton"}]


def audit(hwnd, header):
    """Each control in the top row, and what Windows thinks lies under it."""
    rows = []
    for c in top_row(hwnd, header):
        x, y = c["x"] + c["width"] // 2, c["y"] + c["height"] // 2
        rows.append(dict(name=c["name"], kind=c["kind"], at=[x, y], hit=hit(hwnd, x, y)))
    return rows


def failures(rows):
    return [r for r in rows if r["hit"] != NATIVE.get(r["name"], HTCLIENT)]


def material_pixels(hwnd):
    """Sample the compositor over two fixture windows, entirely inside the player."""
    from qualify_settings import click, control, middle, type_text
    from qualify_spectrum import click_control

    def choose(material):
        modified_key(hwnd, 0x11, 0xBC)
        wait(lambda: control(hwnd, BACK, "Button"), "Settings did not open")
        search = next(c for c in named_controls(hwnd) if c["kind"] == "Edit")
        click_control(hwnd, middle(search))
        type_text(hwnd, "Backdrop")
        field = wait(lambda: next((c for c in named_controls(hwnd)
                                   if c["name"].startswith("Backdrop: ")), None), "Missing Backdrop")
        click_control(hwnd, middle(field))
        click(hwnd, material, "MenuItem")
        wait(lambda: control(hwnd, "Backdrop: " + material), "Material did not change")
        click(hwnd, BACK, "Button")

    r = W.RECT()
    u.GetWindowRect(hwnd, C.byref(r))
    w, h = r.right-r.left, r.bottom-r.top
    u.CreateWindowExW.restype = W.HWND
    u.GetDC.restype = W.HDC
    plates = []
    try:
        # STATIC paints SS_BLACKRECT and SS_WHITERECT with stock brushes.
        for brush in (4, 6):
            plate = u.CreateWindowExW(0x08000080, "STATIC", "", 0x80000000 | brush,
                                      r.left, r.top, w, h, None, None, None, None)
            if not plate:
                raise C.WinError()
            plates.append(plate)
        samples = {}
        for material in ("Transparent", "Solid"):
            choose(material)
            colors = []
            for plate in plates:
                u.SetWindowPos(W.HWND(plate), W.HWND(hwnd), r.left, r.top, w, h, 0x50)
                u.UpdateWindow(W.HWND(plate))
                C.windll.dwmapi.DwmFlush()
                time.sleep(0.35)
                x, y = r.left + w//2, r.top + h*2//3
                if u.WindowFromPoint(W.POINT(x,y)) != hwnd:
                    raise RuntimeError("The test player does not own the sample point")
                dc = u.GetDC(None)
                try:
                    color = C.windll.gdi32.GetPixel(W.HDC(dc), x, y)
                    if color < 0:
                        raise C.WinError()
                    colors.append([(color >> shift) & 255 for shift in (0,8,16)])
                finally:
                    u.ReleaseDC(None, W.HDC(dc))
            samples[material] = colors
        return samples
    finally:
        for plate in plates:
            u.DestroyWindow(W.HWND(plate))


def drag_browser(hwnd, header):
    """Move the single browser by its free header space into the Queue's tab group."""
    row = top_row(hwnd, header)
    source = next(c for c in row if c["kind"] == "TabItem" and c["name"] == "Music")
    target = next(c for c in row if c["kind"] == "TabItem" and c["name"] == "Queue")
    start = (source["x"] + source["width"] // 2, source["y"] + source["height"] // 2)
    end = (target["x"] + target["width"] // 2, target["y"] + target["height"] // 2)
    # The adjacent trailing half of the same flexible space moves the window.
    caption = (start[0] + source["width"], start[1])
    if (hit(hwnd, *start), hit(hwnd, *caption)) != (HTCLIENT, HTCAPTION):
        raise RuntimeError(f"Panel and caption ownership disagreed at {start}, {caption}")
    before = W.RECT()
    u.GetWindowRect(hwnd, C.byref(before))
    u.SetForegroundWindow(hwnd)
    u.SetCursorPos(*start)
    time.sleep(0.1)
    if u.WindowFromPoint(W.POINT(*start)) != hwnd:
        raise RuntimeError("The test player does not own the drag origin")
    u.mouse_event(2, 0, 0, 0, 0)
    try:
        for i in range(1, 21):
            x, y = (a + (b-a)*i//20 for a, b in zip(start, end))
            if u.WindowFromPoint(W.POINT(x, y)) != hwnd:
                raise RuntimeError("The drag left the fixture player")
            u.SetCursorPos(x, y)
            time.sleep(0.04)
    finally:
        u.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.5)
    after = W.RECT()
    u.GetWindowRect(hwnd, C.byref(after))
    if bytes(before) != bytes(after):
        raise RuntimeError("Moving the panel also moved the window")
    return dict(origin=start, destination=end, caption=caption, window_stationary=True)


def main():
    exe, out = Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve()
    out.mkdir(parents=True)
    from capture_reference_workspaces import settings, split
    from qualify_music_browser import panel, tabs
    music = out / "Music"
    music.mkdir()
    fixture = settings(split(0, [700, 580],
                             tabs(panel("browser", 1, current={"location": {"Folder": str(music)}})),
                             tabs(panel("queue", 2), panel("waveform", 3))))
    (out / "workspace-v1.json").write_text(json.dumps(fixture), encoding="utf-8")
    result = dict(exe=str(exe))

    def save():
        (out / "results.json").write_text(json.dumps(result, indent=2))

    previous, cursor = u.GetForegroundWindow(), W.POINT()
    u.GetCursorPos(C.byref(cursor))
    hwnd = None
    with (out / "native.log").open("wb") as log:
        app = subprocess.Popen([exe, "--qualify-silent"], stdout=log, stderr=log,
                               env=dict(os.environ, DEKZER_PROFILE_DIR=str(out)))
        try:
            hwnd = wait(lambda: find_window(app.pid), "No player window", 12)
            dpi = u.GetDpiForWindow(hwnd)
            header = round(40 * dpi / 96)
            result["dpi"] = dpi
            u.SetWindowPos(hwnd, W.HWND(-1), 200, 160, round(1280 * dpi / 96), round(800 * dpi / 96), 0x40)
            time.sleep(1.5)

            u.SetForegroundWindow(hwnd)
            result["workspace"] = audit(hwnd, header)
            workspace_tabs = {r["name"] for r in result["workspace"] if r["kind"] == "TabItem"}
            if not workspace_tabs:
                raise RuntimeError("The initial workspace has no caption tabs")
            capture(hwnd, out / "workspace.png")

            modified_key(hwnd, 0x11, 0xBC)
            wait(lambda: any(c["name"] == BACK for c in top_row(hwnd, header)), "Settings did not open")
            time.sleep(0.4)
            result["settings"] = audit(hwnd, header)
            capture(hwnd, out / "settings.png")
            back = next(r for r in result["settings"] if r["name"] == BACK)
            rect = W.RECT()
            u.GetWindowRect(hwnd, C.byref(rect))
            result["settings_free_caption"] = hit(hwnd, (rect.left + rect.right) // 2, back["at"][1])

            # The physical click.
            u.SetForegroundWindow(hwnd)
            x, y = back["at"]
            u.SetCursorPos(x, y)
            time.sleep(0.15)
            assert u.WindowFromPoint(W.POINT(x, y)) == hwnd, "The player is not under the pointer"
            u.mouse_event(2, 0, 0, 0, 0)
            time.sleep(0.04)
            u.mouse_event(4, 0, 0, 0, 0)
            result["back_click_returned"] = wait(
                lambda: workspace_tabs <= {r["name"] for r in top_row(hwnd, header) if r["kind"] == "TabItem"},
                "The pointer click did not restore the workspace tabs")
            capture(hwnd, out / "after-back.png")

            result["material_pixels"] = material_pixels(hwnd)
            transparent, solid = (result["material_pixels"][m] for m in ("Transparent", "Solid"))
            visible = max(b-a for a,b in zip(*transparent)) >= 30
            result["desktop_visible"] = visible
            result["expected_transparency"] = windows_effects() and os.environ.get(
                "GPUI_DISABLE_DIRECT_COMPOSITION") not in ("1", "true")
            result["solid_stable"] = max(abs(a-b) for a,b in zip(*solid)) <= 2
            result["panel_drag"] = drag_browser(hwnd, header)
            capture(hwnd, out / "after-panel-drag.png")
            result["failures"] = failures(result["workspace"]) + failures(result["settings"])
            result["passed"] = (result["back_click_returned"] and result["settings_free_caption"] == HTCAPTION
                                and not result["failures"] and visible == result["expected_transparency"] and result["solid_stable"])
        except BaseException:
            result["error"] = traceback.format_exc()
            raise
        finally:
            if hwnd:
                u.SetWindowPos(hwnd, W.HWND(-2), 0, 0, 0, 0, 0x13)
                u.PostMessageW(hwnd, 0x10, 0, 0)
            try:
                app.wait(6)
            except subprocess.TimeoutExpired:
                app.terminate()
                app.wait(4)
            u.SetCursorPos(cursor.x, cursor.y)
            if previous and u.IsWindow(previous):
                u.SetForegroundWindow(previous)
            if "panel_drag" in result:
                center = json.loads((out / "workspace-v1.json").read_text(encoding="utf-8"))["layout"]["center"]
                def groups(node):
                    if node["panel_name"] == "TabPanel":
                        yield [c["panel_name"] for c in node["children"]]
                    for child in node["children"]:
                        yield from groups(child)
                result["panel_drag"]["saved_groups"] = list(groups(center))
                result["passed"] = result.get("passed", False) and any(
                    set(group) == {"dekzer.browser", "dekzer.queue", "dekzer.waveform"}
                    for group in result["panel_drag"]["saved_groups"])
            save()
    print(json.dumps({k: result.get(k) for k in ("passed", "back_click_returned", "failures")}, indent=2))
    return 0 if result.get("passed") else 1


if __name__ == "__main__":
    sys.exit(main())

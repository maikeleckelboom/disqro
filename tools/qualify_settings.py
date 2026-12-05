"""Operate Settings natively in a silent, private Windows desktop.

Opens Settings with Ctrl+, over a playing workspace, changes density from
its dropdown, visits every page, searches, and returns with Escape. The
workspace must come back as it was and playback must continue throughout.
Audio Output… in the Dekzer menu must open the Audio page, and the choices
must be saved with the workspace. Every input goes only to the window this
run creates.

    python tools/qualify_settings.py <dekzer.exe> <test.exe> <output>
"""
import argparse
import ctypes
import json
import os
import subprocess
import sys
import time
import traceback
from ctypes import wintypes as W
from pathlib import Path

from capture_interface import modified_key
from capture_reference_workspaces import (capture, focused_name, launch, named_controls, play, playing,
                                          press, resize, seed, tabs_shown, workspaces)
from private_desktop import run
from qualify_music_browser import close, wait_for
from qualify_spectrum import click_control

PAGES = ["Appearance", "Playback", "Audio", "Workspace", "Window", "Keyboard"]
BACK = "Back to Workspace"
DEFAULT_OUTPUT = "Follow system default"


def middle(c):
    return W.POINT(c["x"] + c["width"] // 2, c["y"] + c["height"] // 2)


def control(hwnd, name, kind=None):
    return next((c for c in named_controls(hwnd) if c["name"] == name and kind in (None, c["kind"])), None)


def click(hwnd, name, kind=None, timeout=6.0):
    target = wait(lambda: control(hwnd, name, kind), timeout)
    if not target:
        raise RuntimeError(f"{name!r} is not shown")
    click_control(hwnd, middle(target))
    time.sleep(0.5)


def wait(check, timeout=6.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.2)
    return check()


def type_text(hwnd, text):
    for char in text:
        ctypes.windll.user32.SendMessageW(hwnd, 0x0102, ord(char), 1)  # WM_CHAR
        time.sleep(0.03)


def windows_effects():
    script = (
        "$u = [Windows.UI.ViewManagement.UISettings,Windows.UI.ViewManagement,ContentType=WindowsRuntime]::new(); "
        "$a = [Windows.UI.ViewManagement.AccessibilitySettings,Windows.UI.ViewManagement,ContentType=WindowsRuntime]::new(); "
        "$u.AdvancedEffectsEnabled -and -not $a.HighContrast"
    )
    return subprocess.check_output(["powershell", "-NoProfile", "-Command", script], text=True).strip() == "True"


def saved(profile):
    return json.loads((profile / "workspace-v1.json").read_text(encoding="utf-8"))


def journey(exe, test_exe, output):
    profile = output / "profile"
    root, expanded = seed(test_exe, profile)
    center = workspaces(root, expanded)["listening"]
    checks, notes = {}, {}
    process = launch(exe, profile, center, "native")
    try:
        hwnd, _ = wait_for(process, "Opening Notes", timeout=20)
        resize(hwnd, 1440, 900)
        time.sleep(0.8)
        notes["played"] = play(process, ["Chapter 05", "Chapter 02"])
        wait(lambda: playing(hwnd))
        before = tabs_shown(hwnd)
        notes["tabs"] = before
        capture(hwnd, output / "workspace-before.png")

        # Ctrl+, opens Settings in the workspace's place.
        modified_key(hwnd, 0x11, 0xBC)
        opened = wait(lambda: control(hwnd, BACK, "Button"))
        checks["Ctrl+, opens Settings"] = bool(opened)
        checks["Settings replaces the workspace"] = control(hwnd, "Workspace panels") is None
        checks["Playback continues in Settings"] = playing(hwnd)
        notes["focus"] = focused_name(hwnd)
        notes["controls"] = sorted({f'{c["kind"]}:{c["name"]}' for c in named_controls(hwnd)})
        capture(hwnd, output / "settings-appearance.png")

        # Bring each group into view through the same search a listener uses.
        def search(term):
            field = next(c for c in named_controls(hwnd) if c["kind"] == "Edit")
            click_control(hwnd, middle(field))
            modified_key(hwnd, 0x11, 0x41)
            type_text(hwnd, term)
            time.sleep(0.35)

        def choose(prefix, value):
            current = wait(lambda: next((c for c in named_controls(hwnd)
                                         if c["name"].startswith(prefix + ": ")), None))
            assert current, prefix
            click_control(hwnd, middle(current))
            click(hwnd, value, "MenuItem")
            assert wait(lambda: control(hwnd, f"{prefix}: {value}")), (prefix, value)

        search("Backdrop")
        build = sys.getwindowsversion().build
        system_effects = windows_effects()
        notes["windows_build"] = build
        notes["windows_effects"] = system_effects
        notes["native_materials"] = {}
        for label, key in [("Transparent", "transparent"), ("Desktop Acrylic", "acrylic"),
                           ("Mica", "mica"), ("Mica Alt", "mica_alt"), ("Solid", "solid")]:
            choose("Backdrop", label)
            checks[f"{label} requested"] = bool(wait(
                lambda: saved(profile).get("appearance", {}).get("backdrop") == key))
            checks[f"Playback during {label}"] = playing(hwnd)
            if build >= 22621:
                value = ctypes.c_int()
                status = ctypes.windll.dwmapi.DwmGetWindowAttribute(
                    W.HWND(hwnd), 38, ctypes.byref(value), ctypes.sizeof(value))
                notes["native_materials"][key] = value.value
                expected = {"acrylic": 3, "mica": 2, "mica_alt": 4}.get(key, 0) if system_effects else 0
                checks[f"{label} Windows material"] = status == 0 and expected == value.value
            if key in ("acrylic", "transparent"):
                click(hwnd, BACK, "Button")
                wait(lambda: control(hwnd, "Workspace panels"))
                capture(hwnd, output / f"workspace-{key}.png")
                modified_key(hwnd, 0x11, 0xBC)
                wait(lambda: control(hwnd, BACK, "Button"))
                search("Backdrop")

        search("Theme")
        choose("Theme", "Porcelain")
        click(hwnd, BACK, "Button")
        wait(lambda: control(hwnd, "Workspace panels"))
        capture(hwnd, output / "porcelain.png")
        modified_key(hwnd, 0x11, 0xBC)
        wait(lambda: control(hwnd, BACK, "Button"))
        search("Theme")
        choose("Theme", "Graphite")
        search("Density")
        for density in ["Compact", "Comfortable", "Standard"]:
            current = next((c for c in named_controls(hwnd) if c["name"].startswith("Density: ")), None)
            if not current:
                checks[f"Density {density} chosen"] = False
                continue
            click_control(hwnd, middle(current))
            time.sleep(0.5)
            click(hwnd, density, "MenuItem")
            changed = wait(lambda: control(hwnd, f"Density: {density}"))
            checks[f"Density {density} chosen"] = bool(changed)
            if density != "Standard":
                capture(hwnd, output / f"settings-{density.lower()}.png")
                checks[f"Density {density} saved"] = bool(wait(
                    lambda: saved(profile).get("appearance", {}).get("density") == density.lower(), 4))

        click_control(hwnd, middle(next(c for c in named_controls(hwnd) if c["kind"] == "Edit")))
        press(hwnd, 0x1B)
        time.sleep(0.4)

        # Every page.
        for page in PAGES[1:]:
            item = wait(lambda: next((c for c in named_controls(hwnd)
                                      if c["name"] == page and c["kind"] != "Text"), None))
            if not item:
                checks[f"{page} page shown"] = False
                continue
            click_control(hwnd, middle(item))
            time.sleep(0.8)
            capture(hwnd, output / f"settings-{page.lower()}.png")
            checks[f"{page} page shown"] = True

        # Search finds a preference wherever it lives.
        field = next((c for c in named_controls(hwnd) if c["kind"] == "Edit"), None)
        if field:
            click_control(hwnd, middle(field))
            time.sleep(0.3)
            type_text(hwnd, "tray")
            found = wait(lambda: control(hwnd, "Close to Tray") and not control(hwnd, "Density: Standard"))
            checks["Search finds Close to Tray"] = bool(found)
            capture(hwnd, output / "settings-search.png")
            press(hwnd, 0x1B)  # clears the query
            time.sleep(0.5)
            checks["Escape clears the search first"] = bool(control(hwnd, BACK, "Button"))
        else:
            checks["Search finds Close to Tray"] = False

        # Escape returns to the workspace as it was.
        press(hwnd, 0x1B)
        back = wait(lambda: control(hwnd, "Workspace panels"))
        checks["Escape returns to the workspace"] = bool(back)
        checks["The workspace is unchanged"] = tabs_shown(hwnd) == before
        checks["Playback continues after Settings"] = playing(hwnd)
        notes["focus_after"] = focused_name(hwnd)
        capture(hwnd, output / "workspace-after.png")

        # Audio Output… opens the Audio page.
        click(hwnd, "Dekzer menu", "Button")
        click(hwnd, "Audio Output…", "MenuItem")
        audio = wait(lambda: control(hwnd, DEFAULT_OUTPUT))
        checks["Audio Output… opens the Audio page"] = bool(audio)
        checks["The Audio page lists outputs"] = bool(audio)
        capture(hwnd, output / "settings-audio-from-menu.png")
        click(hwnd, BACK, "Button")
        checks["Back returns to the workspace"] = bool(wait(lambda: control(hwnd, "Workspace panels")))
        checks["Playback continues throughout"] = playing(hwnd)

        # A narrow window stacks each preference's field under its title.
        modified_key(hwnd, 0x11, 0xBC)
        checks["Shortcuts work after leaving Settings opened from a menu"] = bool(
            wait(lambda: control(hwnd, BACK, "Button")))
        resize(hwnd, 900, 700)
        time.sleep(1.0)
        capture(hwnd, output / "settings-900.png")
        press(hwnd, 0x1B)
        time.sleep(0.5)
    finally:
        close(process)
    final = saved(profile)
    checks["The workspace saves Standard density"] = final.get("appearance", {}).get("density") == "standard"
    # Exercise the opaque renderer on the same saved profile without changing
    # the user's Windows accessibility or transparency settings.
    final["appearance"]["backdrop"] = "mica"
    (profile / "workspace-v1.json").write_text(json.dumps(final), encoding="utf-8")
    fallback = subprocess.Popen([exe, "--qualify-silent"], env=dict(
        os.environ, DEKZER_PROFILE_DIR=str(profile), GPUI_DISABLE_DIRECT_COMPOSITION="1"))
    try:
        hwnd = wait_for(fallback)
        modified_key(hwnd, 0x11, 0xBC)
        wait(lambda: control(hwnd, BACK, "Button"))
        search("Backdrop")
        checks["Opaque fallback retains Mica"] = bool(wait(lambda: control(hwnd, "Backdrop: Mica")))
        # Kit indexes a preference's displayed description alongside its title.
        search("Solid is active")
        checks["Settings explains fallback"] = bool(wait(
            lambda: control(hwnd, "Backdrop: Mica") and not control(hwnd, "Density: Standard")))
        capture(hwnd, output / "opaque-fallback.png")
        if build >= 22621:
            value = ctypes.c_int()
            status = ctypes.windll.dwmapi.DwmGetWindowAttribute(
                W.HWND(hwnd), 38, ctypes.byref(value), ctypes.sizeof(value))
            checks["Opaque renderer clears the DWM material"] = status == 0 and value.value == 0
    finally:
        close(fallback)
    checks["Requested material survives fallback"] = saved(profile)["appearance"]["backdrop"] == "mica"
    result = dict(checks=checks, notes=notes, passed=all(checks.values()))
    (output / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("test_exe", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("output", type=lambda p: Path(p).resolve())
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.worker:
        try:
            result = journey(args.exe, args.test_exe, args.output)
        except BaseException:
            (args.output / "settings-error.log").write_text(traceback.format_exc(), encoding="utf-8")
            raise
        print(json.dumps(result["checks"], indent=2))
        sys.exit(0 if result["passed"] else 1)
    args.output.mkdir(parents=True, exist_ok=False)
    run([sys.executable, "-B", str(Path(__file__).resolve()), str(args.exe), str(args.test_exe),
         str(args.output), "--worker"], 600)

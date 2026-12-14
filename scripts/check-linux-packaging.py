#!/usr/bin/env python3
"""Validate Samava's Linux packaging without any system tools.

Checks the invariants that make the desktop entry, hicolor icons,
AppStream metainfo, Flatpak manifest and the Rust code agree with
each other (a drift in any one of them is the classic "generic icon
in the dock / file manager can't open MP3s" bug):

  * APP_ID in src/main.rs == .desktop file name == Icon= ==
    metainfo <id>/<launchable>/<icon> == hicolor icon file names ==
    Flatpak manifest app-id/command desktop+icon installs
  * Exec=Samava %F and the binary name in Cargo.toml is Samava
    (file-manager open relies on the CLI path handling)
  * MimeType covers every AUDIO_EXTENSIONS format family (plus M3U
    and inode/directory folder-open) and claims no video/* or
    unsupported (Opus/WMA) types, with no duplicates
  * every hicolor size directory holds a PNG of exactly that size,
    and install.sh / the Flatpak manifest install exactly that set
  * metainfo is well-formed XML with name/summary/description/
    developer/license/launchable/screenshots/release; screenshot
    files exist in the repo at the declared dimensions and the
    release version matches Cargo.toml
  * install.sh and build-appimage.sh are executable, name the same
    APP_ID, and the release workflow ships share/ + install.sh in
    the Linux tarball while CI runs this checker
  * generate-icons.py --check covers the hicolor icons (run it
    separately; it needs Pillow, this checker does not)

Stdlib only, no network. Exit 1 with one line per problem.

Usage: python3 scripts/check-linux-packaging.py
"""

import re
import struct
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHARE = ROOT / "packaging" / "linux" / "share"
HICOLOR_SIZES = [16, 24, 32, 48, 64, 128, 256, 512]

# AUDIO_EXTENSIONS family -> at least one of these MimeTypes must be
# claimed. Keep in sync with src/main.rs (the checker also verifies
# every extension in the source is covered by a family below).
EXTENSION_MIMES = {
    "mp1": ["audio/mpeg"],
    "mp2": ["audio/mpeg"],
    "mp3": ["audio/mpeg"],
    "mpa": ["audio/mpeg"],
    "wav": ["audio/x-wav", "audio/vnd.wave"],
    "wave": ["audio/x-wav", "audio/vnd.wave"],
    "flac": ["audio/flac"],
    "ogg": ["audio/ogg", "application/ogg"],
    "oga": ["audio/ogg"],
    "m4a": ["audio/mp4"],
    "mp4": ["audio/mp4"],
    "m4b": ["audio/mp4"],
    "m4r": ["audio/mp4"],
    "3ga": ["audio/3gpp"],
    "aac": ["audio/aac"],
    "aif": ["audio/x-aiff"],
    "aiff": ["audio/x-aiff"],
    "aifc": ["audio/x-aiff"],
    "caf": ["audio/x-caf"],
    "mkv": ["audio/x-matroska"],
    "mka": ["audio/x-matroska"],
    "webm": ["audio/webm"],
    "weba": ["audio/webm"],
}
# Claiming these would promise playback the desktop decoder lacks
# (Opus/WMA) or a video player Samava is not.
FORBIDDEN_MIMES = {"audio/opus", "audio/x-ms-wma", "audio/x-ms-asf"}


def png_size(path: Path):
    data = path.read_bytes()[:24]
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n":
        return None
    return struct.unpack(">II", data[16:24])


def parse_desktop(path: Path) -> dict:
    entries = {}
    section = None
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1]
            continue
        if section == "Desktop Entry" and "=" in line:
            key, value = line.split("=", 1)
            entries[key.strip()] = value.strip()
    return entries


def main() -> int:
    problems = []

    main_rs = (ROOT / "src" / "main.rs").read_text(encoding="utf-8")
    match = re.search(r'const APP_ID: &str = "([^"]+)"', main_rs)
    if not match:
        print("FAIL: APP_ID not found in src/main.rs")
        return 1
    app_id = match.group(1)
    if ".with_app_id(APP_ID)" not in main_rs:
        problems.append("src/main.rs does not set the Wayland app_id")

    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    if 'name = "Samava"' not in cargo:
        problems.append('Cargo.toml [[bin]] name is not "Samava"')

    desktop_path = SHARE / "applications" / f"{app_id}.desktop"
    if not desktop_path.exists():
        problems.append(f"missing {desktop_path.relative_to(ROOT)}")
        desktop = {}
    else:
        desktop = parse_desktop(desktop_path)
    for key in ("Type", "Name", "Comment", "Exec", "Icon", "Categories", "MimeType"):
        if key not in desktop:
            problems.append(f".desktop missing {key}=")
    if desktop.get("Type") != "Application":
        problems.append(".desktop Type is not Application")
    if desktop.get("Icon") != app_id:
        problems.append(f".desktop Icon={desktop.get('Icon')} != {app_id}")
    if desktop.get("Exec") != "Samava %F":
        problems.append(f".desktop Exec={desktop.get('Exec')} != 'Samava %F'")
    if desktop.get("Terminal") != "false":
        problems.append(".desktop Terminal is not false")
    categories = [c for c in desktop.get("Categories", "").split(";") if c]
    for needed in ("AudioVideo", "Audio", "Player"):
        if needed not in categories:
            problems.append(f".desktop Categories missing {needed}")
    # List-valued keys must be semicolon-terminated (desktop-entry
    # spec); a missing trailing ";" is the classic silent-drop bug.
    for key in ("Categories", "Keywords", "Keywords[fa]", "MimeType"):
        if key in desktop and not desktop[key].endswith(";"):
            problems.append(f".desktop {key}= is not semicolon-terminated")
    if desktop.get("TryExec") != "Samava":
        problems.append(".desktop TryExec is not Samava")
    if desktop.get("StartupWMClass") != "Samava":
        problems.append(
            ".desktop StartupWMClass is not Samava (X11 dock matching)"
        )
    if desktop.get("DBusActivatable") not in (None, "false"):
        problems.append(
            ".desktop claims DBusActivatable but no D-Bus service is shipped"
        )
    for key in ("Name[fa]", "GenericName", "GenericName[fa]", "Comment[fa]"):
        if not desktop.get(key):
            problems.append(f".desktop missing {key}= (EN/FA entry)")

    mimes = [m for m in desktop.get("MimeType", "").split(";") if m]
    for mime in mimes:
        if mime.startswith("video/"):
            problems.append(f".desktop claims video type {mime}")
        if mime in FORBIDDEN_MIMES:
            problems.append(f".desktop claims unsupported type {mime}")
    ext_match = re.search(
        r"const AUDIO_EXTENSIONS: &\[&str\] = &\[(.*?)\];", main_rs, re.S
    )
    extensions = re.findall(r'"([^"]+)"', ext_match.group(1)) if ext_match else []
    if not extensions:
        problems.append("AUDIO_EXTENSIONS not found in src/main.rs")
    for ext in extensions:
        accepted = EXTENSION_MIMES.get(ext)
        if accepted is None:
            problems.append(
                f"AUDIO_EXTENSIONS has .{ext} with no MimeType mapping "
                "in scripts/check-linux-packaging.py"
            )
        elif not any(mime in mimes for mime in accepted):
            problems.append(f".desktop MimeType does not cover .{ext} ({accepted})")
    if "audio/x-mpegurl" not in mimes:
        problems.append(".desktop MimeType missing audio/x-mpegurl (M3U open)")
    if "inode/directory" not in mimes:
        problems.append(
            ".desktop MimeType missing inode/directory (folder open "
            "from the file manager)"
        )
    if len(mimes) != len(set(mimes)):
        problems.append(".desktop MimeType has duplicate entries")

    for size in HICOLOR_SIZES:
        icon = SHARE / "icons" / "hicolor" / f"{size}x{size}" / "apps" / f"{app_id}.png"
        if not icon.exists():
            problems.append(f"missing hicolor icon {icon.relative_to(ROOT)}")
        elif png_size(icon) != (size, size):
            problems.append(
                f"hicolor icon {icon.relative_to(ROOT)} is {png_size(icon)}, "
                f"expected {(size, size)}"
            )

    metainfo_path = SHARE / "metainfo" / f"{app_id}.metainfo.xml"
    if not metainfo_path.exists():
        problems.append(f"missing {metainfo_path.relative_to(ROOT)}")
    else:
        try:
            root = ET.parse(metainfo_path).getroot()
        except ET.ParseError as error:
            problems.append(f"metainfo XML does not parse: {error}")
            root = None
        if root is not None:
            def text(tag):
                node = root.find(tag)
                return node.text.strip() if node is not None and node.text else ""

            if text("id") != app_id:
                problems.append(f"metainfo <id> {text('id')} != {app_id}")
            launchable = root.find("launchable")
            if launchable is None or (launchable.text or "").strip() != f"{app_id}.desktop":
                problems.append("metainfo <launchable> does not name the .desktop file")
            icon = root.find("icon")
            if icon is None or (icon.text or "").strip() != app_id:
                problems.append("metainfo <icon> does not name the app id")
            for tag in ("name", "summary", "project_license", "metadata_license"):
                if not text(tag):
                    problems.append(f"metainfo missing <{tag}>")
            if root.find("description/p") is None:
                problems.append("metainfo missing description paragraph")
            if root.find("developer/name") is None:
                problems.append("metainfo missing developer name")
            if root.find("screenshots/screenshot/image") is None:
                problems.append("metainfo missing screenshots")
            if root.find("releases/release") is None:
                problems.append("metainfo missing releases")
            if root.find("content_rating") is None:
                problems.append("metainfo missing content_rating")
            if root.get("type") != "desktop-application":
                problems.append("metainfo component type is not desktop-application")
            developer = root.find("developer")
            if developer is None or developer.get("id") != "io.github.samyarbahrami":
                problems.append("metainfo developer id is not io.github.samyarbahrami")
            meta_categories = [
                (node.text or "").strip()
                for node in root.findall("categories/category")
            ]
            if meta_categories != categories:
                problems.append(
                    f"metainfo categories {meta_categories} != .desktop "
                    f"Categories {categories}"
                )
            # Screenshot URLs point into this repo; the files and the
            # declared dimensions must match what is checked in, or
            # software centres show broken/wrong-sized previews.
            for image in root.findall("screenshots/screenshot/image"):
                url = (image.text or "").strip()
                marker = "/main/"
                if marker not in url:
                    problems.append(f"metainfo screenshot URL not repo-relative: {url}")
                    continue
                local = ROOT / url.split(marker, 1)[1]
                if not local.exists():
                    problems.append(
                        f"metainfo screenshot missing in repo: "
                        f"{local.relative_to(ROOT)}"
                    )
                elif image.get("width") and image.get("height"):
                    declared = (int(image.get("width")), int(image.get("height")))
                    if png_size(local) != declared:
                        problems.append(
                            f"metainfo screenshot {local.name} declared "
                            f"{declared}, actual {png_size(local)}"
                        )
            version_match = re.search(r'^version = "([^"]+)"', cargo, re.M)
            release = root.find("releases/release")
            if (
                version_match
                and release is not None
                and release.get("version") != version_match.group(1)
            ):
                problems.append(
                    f"metainfo release {release.get('version')} != "
                    f"Cargo.toml version {version_match.group(1)}"
                )

    flatpak = ROOT / "packaging" / "flatpak" / f"{app_id}.yml"
    if not flatpak.exists():
        problems.append(f"missing Flatpak manifest {flatpak.relative_to(ROOT)}")
    else:
        # Ignore comment lines: the manifest documents the network
        # permission it deliberately does not grant.
        manifest = "\n".join(
            line
            for line in flatpak.read_text(encoding="utf-8").splitlines()
            if not line.lstrip().startswith("#")
        )
        for needle, why in (
            (f"app-id: {app_id}", "app-id"),
            ("command: Samava", "command"),
            (f"{app_id}.desktop", "desktop install"),
            (f"{app_id}.metainfo.xml", "metainfo install"),
            ("--socket=pulseaudio", "audio socket"),
            ("--own-name=org.mpris.MediaPlayer2.samava", "MPRIS bus name"),
        ):
            if needle not in manifest:
                problems.append(f"Flatpak manifest missing {why} ({needle})")
        if "--share=network" in manifest:
            problems.append(
                "Flatpak manifest grants network; Samava is offline by design"
            )
        # The one broad permission is documented read-only home
        # access; anything wider (host, home read-write) must be a
        # deliberate, reviewed change, not a drive-by edit.
        for forbidden in ("--filesystem=host", "--filesystem=home\n",
                          "--filesystem=home ", "--device=all"):
            if forbidden in manifest:
                problems.append(
                    f"Flatpak manifest grants {forbidden.strip()}; "
                    "only --filesystem=home:ro is approved in the audit"
                )
        size_loop = re.search(r"for size in ([\d ]+); do", manifest)
        flatpak_sizes = (
            [int(s) for s in size_loop.group(1).split()] if size_loop else []
        )
        if flatpak_sizes != HICOLOR_SIZES:
            problems.append(
                f"Flatpak icon sizes {flatpak_sizes} != hicolor {HICOLOR_SIZES}"
            )

    # Installer / AppImage builder: executable, same APP_ID, and
    # install.sh's hardcoded icon list (used by --uninstall) matches.
    import os

    for rel, needles in (
        (
            "packaging/linux/install.sh",
            (f'APP_ID="{app_id}"', ".desktop", ".metainfo.xml", "hicolor"),
        ),
        (
            "packaging/appimage/build-appimage.sh",
            (f'APP_ID="{app_id}"', ".DirIcon", "AppRun", "linuxdeploy",
             "appimagetool"),
        ),
    ):
        script = ROOT / rel
        if not script.exists():
            problems.append(f"missing {rel}")
            continue
        if not os.access(script, os.X_OK):
            problems.append(f"{rel} is not executable")
        body = script.read_text(encoding="utf-8")
        for needle in needles:
            if needle not in body:
                problems.append(f"{rel} does not reference {needle}")
        if rel.endswith("install.sh"):
            sizes_match = re.search(r'ICON_SIZES="([\d ]+)"', body)
            script_sizes = (
                [int(s) for s in sizes_match.group(1).split()]
                if sizes_match
                else []
            )
            if script_sizes != HICOLOR_SIZES:
                problems.append(
                    f"install.sh ICON_SIZES {script_sizes} != {HICOLOR_SIZES}"
                )

    # The Linux tarball must actually ship the share/ tree +
    # installer, and CI must run this checker — otherwise all of
    # the above can rot unnoticed.
    release_yml = ROOT / ".github" / "workflows" / "release.yml"
    if release_yml.exists():
        body = release_yml.read_text(encoding="utf-8")
        for needle in ("packaging/linux/share", "packaging/linux/install.sh"):
            if needle not in body:
                problems.append(f"release.yml Linux package misses {needle}")
    ci_yml = ROOT / ".github" / "workflows" / "ci.yml"
    if ci_yml.exists() and "check-linux-packaging.py" not in ci_yml.read_text(
        encoding="utf-8"
    ):
        problems.append("ci.yml does not run scripts/check-linux-packaging.py")

    if problems:
        print("Linux packaging check FAILED:")
        for problem in problems:
            print(f"  - {problem}")
        return 1
    print(
        f"ok: desktop entry, {len(HICOLOR_SIZES)} hicolor icons, metainfo, "
        f"Flatpak manifest and APP_ID ({app_id}) all agree"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

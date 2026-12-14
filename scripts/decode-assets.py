#!/usr/bin/env python3
"""Restore Samava's binary assets from their base64 text copies.

Why this exists
---------------
Samava's binary assets (icons, the Vazirmatn font, screenshots, the
Gradle wrapper jar, audio test fixtures, ...) are stored in the
repository as UTF-8 text files named ``<original path>.b64`` next to
where the original belongs, e.g. ``assets/samava.png.b64`` decodes to
``assets/samava.png``.  This keeps the whole source tree publishable
and cloneable as plain text; one decode step materialises the real
binaries before building.

Usage (Python 3, standard library only, no network):

    python3 scripts/decode-assets.py           # decode all *.b64
    python3 scripts/decode-assets.py --check   # verify, write nothing
    python3 scripts/decode-assets.py --encode  # refresh *.b64 from
                                               # the originals on disk
    python3 scripts/decode-assets.py --encode path/to/new-asset.png

On Windows use ``python`` instead of ``python3`` if needed.

Decoding is idempotent: a file that already matches its ``.b64``
(SHA-256) is left untouched.  Every ``.b64`` carries a small header
with the original path, byte count and SHA-256; decoding verifies
both before writing, and writes atomically (temp file + rename), so a
corrupt or truncated ``.b64`` fails loudly instead of producing a
half-written asset.

One exception to "leave the .b64 in place": directories that build
tools consume wholesale and validate strictly -- Android
``src/main/res`` and ``src/main/assets`` (AAPT rejects any resource
file not ending in .xml/.png, so ``ic_launcher.png.b64`` fails
mergeDebugResources) and macOS ``*.iconset`` folders.  After a
verified decode, the ``.b64`` source inside those directories is
removed so the build sees only real assets.  That means running this
script in a local checkout deletes those tracked ``.b64`` files;
restore them with ``git checkout -- <path>`` or regenerate one with
``--encode <original path>``.  Everywhere else the ``.b64`` stays.
"""

import argparse
import base64
import binascii
import hashlib
import os
import sys
from pathlib import Path

# Directories that never contain source assets: build output and VCS.
SKIP_DIRS = {
    ".git",
    ".gradle",
    ".tmp-build",
    "__pycache__",
    "build",
    "dist",
    "node_modules",
    "target",
}

HEADER_PREFIX = "#"

# Scripts the workflows execute directly (./gradlew, install.sh, ...).
# The initial publish went through a text-only snapshot API that does
# not preserve file modes, so these arrived in the repo as 100644 and
# CI failed with exit code 126 (Permission denied). Every workflow
# runs this decoder before building, so restore the executable bit
# here; on a normal git clone with modes intact this is a no-op.
EXECUTABLES = [
    "android/gradlew",
    "android/run-unit-tests.sh",
    "legacy/check-win7-imports.py",
    "packaging/appimage/build-appimage.sh",
    "packaging/linux/install.sh",
    "scripts/check-linux-packaging.py",
    "scripts/decode-assets.py",
]


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def find_b64_files(root: Path):
    """All *.b64 files under root, sorted, skipping build output."""
    found = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
        for name in sorted(filenames):
            if name.endswith(".b64"):
                found.append(Path(dirpath) / name)
    return sorted(found)


def parse_b64(path: Path):
    """Return (header dict, decoded bytes) for one .b64 file.

    Raises ValueError with a human-readable message on any problem.
    """
    try:
        text = path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise ValueError(f"{path}: cannot read as UTF-8 text ({exc})")
    header = {}
    payload_lines = []
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.startswith(HEADER_PREFIX):
            body = stripped[len(HEADER_PREFIX):].strip()
            if ":" in body:
                key, _, value = body.partition(":")
                header[key.strip().lower()] = value.strip()
            continue
        payload_lines.append(stripped)
    if not payload_lines:
        raise ValueError(f"{path}: no base64 payload found")
    try:
        data = base64.b64decode("".join(payload_lines), validate=True)
    except (binascii.Error, ValueError) as exc:
        raise ValueError(f"{path}: invalid base64 ({exc})")
    # Verify against the header so corruption is caught here, not by
    # a confusing compiler/Gradle failure later.
    expected_sha = header.get("sha-256")
    if expected_sha and sha256_hex(data) != expected_sha.lower():
        raise ValueError(
            f"{path}: SHA-256 mismatch (header {expected_sha}, "
            f"decoded {sha256_hex(data)}); the .b64 file is corrupt "
            f"or was edited without re-encoding"
        )
    expected_bytes = header.get("bytes")
    if expected_bytes is not None:
        try:
            if int(expected_bytes) != len(data):
                raise ValueError(
                    f"{path}: byte count mismatch (header "
                    f"{expected_bytes}, decoded {len(data)})"
                )
        except ValueError as exc:
            if "mismatch" in str(exc):
                raise
            raise ValueError(f"{path}: unparsable Bytes header {expected_bytes!r}")
    return header, data


def consumed_wholesale(rel: Path) -> bool:
    """True if build tools ingest this directory whole and strictly.

    Android res/assets (AAPT rejects ``*.png.b64`` resource names) and
    macOS iconsets must contain only real assets after decoding, so
    their ``.b64`` sources are removed once verified (see docstring).
    """
    parts = rel.parts
    for i in range(len(parts) - 2):
        if parts[i:i + 2] == ("src", "main") and parts[i + 2] in (
            "res",
            "assets",
        ):
            return True
    return any(part.endswith(".iconset") for part in parts[:-1])


def target_for(root: Path, b64_path: Path) -> Path:
    """Original path for a .b64 file, refusing escapes outside root."""
    target = b64_path.with_name(b64_path.name[: -len(".b64")])
    if not target.name:
        raise ValueError(f"{b64_path}: '.b64' with no original file name")
    try:
        target.resolve().relative_to(root.resolve())
    except ValueError:
        raise ValueError(f"{b64_path}: target {target} escapes the repo root")
    return target


def decode_all(root: Path, check_only: bool) -> int:
    b64_files = find_b64_files(root)
    if not b64_files:
        print("decode-assets: no *.b64 files found; nothing to do.",
              file=sys.stderr)
        return 1
    written = unchanged = 0
    total_bytes = 0
    errors = []
    # .b64 sources in wholesale-consumed dirs, removed only after the
    # whole run verifies clean (see consumed_wholesale).
    removable = []
    for b64_path in b64_files:
        rel = b64_path.relative_to(root)
        try:
            header, data = parse_b64(b64_path)
            target = target_for(root, b64_path)
            declared = header.get("original")
            if declared and declared != target.relative_to(root).as_posix():
                raise ValueError(
                    f"{rel}: header Original {declared!r} does not match "
                    f"its location {target.relative_to(root).as_posix()!r}"
                )
        except ValueError as exc:
            errors.append(str(exc))
            continue
        total_bytes += len(data)
        if not check_only and consumed_wholesale(rel):
            removable.append(b64_path)
        if target.is_file() and sha256_hex(target.read_bytes()) == sha256_hex(data):
            unchanged += 1
            continue
        if check_only:
            state = "missing" if not target.is_file() else "differs from"
            errors.append(
                f"{target.relative_to(root)}: {state} {rel} "
                f"(run: python3 scripts/decode-assets.py)"
            )
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        tmp = target.with_name(target.name + ".b64-tmp")
        tmp.write_bytes(data)
        os.replace(tmp, target)
        written += 1
        print(f"decoded {rel} -> {target.relative_to(root)} ({len(data)} bytes)")
    for error in errors:
        print(f"decode-assets: error: {error}", file=sys.stderr)
    if errors:
        print(f"decode-assets: FAILED with {len(errors)} error(s).",
              file=sys.stderr)
        return 1
    removed = 0
    for b64_path in removable:
        try:
            b64_path.unlink()
            removed += 1
            print(f"removed {b64_path.relative_to(root)} "
                  f"(build tools consume this directory wholesale)")
        except OSError as exc:
            print(f"decode-assets: error: cannot remove "
                  f"{b64_path.relative_to(root)}: {exc}",
                  file=sys.stderr)
            return 1
    if not check_only and os.name == "posix":
        for rel in EXECUTABLES:
            script = root / rel
            if script.is_file():
                script.chmod(script.stat().st_mode | 0o111)
    verb = "verified" if check_only else "decoded"
    removed_note = f", {removed} .b64 source(s) removed" if removed else ""
    print(
        f"decode-assets: {verb} {len(b64_files)} asset(s), "
        f"{total_bytes} bytes total "
        f"({written} written, {unchanged} already up to date"
        f"{removed_note})."
    )
    return 0


def encode_one(root: Path, original: Path) -> Path:
    data = original.read_bytes()
    rel = original.relative_to(root).as_posix()
    encoded = base64.b64encode(data).decode("ascii")
    lines = [
        "# Samava binary asset, base64-encoded so the source tree is",
        "# plain UTF-8 text. Do not edit by hand; regenerate with:",
        "#   python3 scripts/decode-assets.py --encode",
        "# Restore the original with:",
        "#   python3 scripts/decode-assets.py",
        f"# Original: {rel}",
        f"# Bytes: {len(data)}",
        f"# SHA-256: {sha256_hex(data)}",
    ]
    lines += [encoded[i:i + 76] for i in range(0, len(encoded), 76)]
    b64_path = original.with_name(original.name + ".b64")
    b64_path.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    return b64_path


def encode_all(root: Path, paths) -> int:
    if paths:
        originals = []
        for raw in paths:
            candidate = Path(raw)
            if not candidate.is_absolute():
                candidate = root / candidate
            if not candidate.is_file():
                print(f"decode-assets: error: {raw}: no such file",
                      file=sys.stderr)
                return 1
            if candidate.name.endswith(".b64"):
                print(f"decode-assets: error: {raw}: already a .b64 file",
                      file=sys.stderr)
                return 1
            originals.append(candidate.resolve())
    else:
        # Refresh every existing .b64 from the original beside it.
        originals = []
        for b64_path in find_b64_files(root):
            try:
                originals.append(target_for(root, b64_path))
            except ValueError as exc:
                print(f"decode-assets: error: {exc}", file=sys.stderr)
                return 1
        missing = [p for p in originals if not p.is_file()]
        if missing:
            for path in missing:
                print(
                    f"decode-assets: error: {path.relative_to(root)} is "
                    f"missing; decode first, then re-encode",
                    file=sys.stderr,
                )
            return 1
    if not originals:
        print("decode-assets: nothing to encode.", file=sys.stderr)
        return 1
    total = 0
    for original in originals:
        b64_path = encode_one(root, original)
        total += b64_path.stat().st_size
        print(f"encoded {original.relative_to(root)} -> "
              f"{b64_path.relative_to(root)} ({b64_path.stat().st_size} bytes)")
    print(f"decode-assets: encoded {len(originals)} asset(s), "
          f"{total} bytes of .b64 text.")
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(
        description="Decode Samava's *.b64 binary assets (see module docstring)."
    )
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--check", action="store_true",
                       help="verify .b64 files and decoded originals; write nothing")
    group.add_argument("--encode", action="store_true",
                       help="regenerate .b64 files from the originals on disk")
    parser.add_argument("paths", nargs="*",
                        help="with --encode: original files to encode "
                             "(default: refresh all existing .b64 files)")
    parser.add_argument("--root", type=Path, default=None,
                        help="repo root (default: parent of scripts/)")
    args = parser.parse_args(argv)
    if args.paths and not args.encode:
        parser.error("paths are only meaningful together with --encode")
    root = (args.root or Path(__file__).resolve().parent.parent).resolve()
    if args.encode:
        return encode_all(root, args.paths)
    return decode_all(root, check_only=args.check)


if __name__ == "__main__":
    sys.exit(main())

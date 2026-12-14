#!/usr/bin/env python3
"""Fail if a legacy Samava.exe cannot start on Windows 7 SP1.

The legacy build's whole point is the old baseline (Rust 1.77.2,
eframe 0.27, rodio 0.20), but nothing stopped a dependency or
toolchain bump from silently importing a Windows 8/10-only API --
the exe would still build and run on the CI machine and only fail
on a real Windows 7 PC with "entry point not found". This checker
parses the PE import table directly (stdlib only, no objdump) and
enforces what the shipped 1.0.0 legacy binaries satisfy today:

  * every imported DLL is a Windows 7 system DLL from the allowlist
    below (so no api-ms-win-*/ext-ms-* API sets, no combase.dll /
    bcryptprimitives.dll / shcore.dll, and no MinGW runtime DLLs
    such as libgcc_s_*.dll / libwinpthread-1.dll -- crt-static must
    keep those linked in);
  * no imported function is a known Windows 8+ API (the denylist is
    the set a Rust/winit/parking_lot bump would plausibly pull in;
    dynamically loaded APIs with a Windows 7 fallback, e.g.
    combase/SMTC and WaitOnAddress, do not appear in the import
    table and are fine);
  * no delay-load imports (they would bypass the checks above);
  * no ordinal imports (unverifiable by name);
  * subsystem version <= 6.1 (Windows 7) and, with --arch, the PE
    machine type matches the package it will ship in.

Usage:
  python3 legacy/check-win7-imports.py --arch x64 path/to/Samava.exe
  python3 legacy/check-win7-imports.py --arch x86 path/to/Samava.exe
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

# System DLLs present on Windows 7 SP1 that the legacy build imports.
# Anything else -- in particular a new DLL appearing after a
# dependency bump -- must be reviewed for Windows 7 availability
# before it is added here.
ALLOWED_DLLS = {
    "advapi32.dll",
    "bcrypt.dll",
    "dwmapi.dll",
    "gdi32.dll",
    "imm32.dll",
    "kernel32.dll",
    "msvcrt.dll",
    "ntdll.dll",
    "ole32.dll",
    "oleaut32.dll",
    "opengl32.dll",
    "shell32.dll",
    "shlwapi.dll",
    "user32.dll",
    "uxtheme.dll",
    "ws2_32.dll",
}

# Windows 8 / 8.1 / 10+ entry points that must never be static
# imports of the legacy build. (Windows 7 APIs the build legitimately
# uses -- CreateWaitableTimerExW, SetThreadErrorMode,
# SetWindowDisplayAffinity, RegisterTouchWindow, BCryptGenRandom --
# are deliberately not listed.)
FORBIDDEN_FUNCTIONS = {
    # Synchronization / time (Windows 8+)
    "WaitOnAddress",
    "WakeByAddressSingle",
    "WakeByAddressAll",
    "GetSystemTimePreciseAsFileTime",
    # File / memory (Windows 8+)
    "CreateFile2",
    "PrefetchVirtualMemory",
    "DiscardVirtualMemory",
    "OfferVirtualMemory",
    "ReclaimVirtualMemory",
    "VirtualAlloc2",
    "VirtualAlloc2FromApp",
    "MapViewOfFile3",
    "MapViewOfFile3FromApp",
    "UnmapViewOfFile2",
    "CreateFileMappingNuma2",
    # Process / thread (Windows 8+ / 10+)
    "SetThreadDescription",
    "GetThreadDescription",
    "SetProcessInformation",
    "GetProcessInformation",
    "GetSystemCpuSetInformation",
    "GetCurrentPackageId",
    "GetCurrentPackageFullName",
    "IsApiSetImplemented",
    "ProcessPrng",
    # DPI (Windows 8.1+ / 10+; the Windows 7 fallback is
    # SetProcessDPIAware, resolved dynamically by winit)
    "GetDpiForWindow",
    "GetDpiForMonitor",
    "SetProcessDpiAwareness",
    "SetProcessDpiAwarenessContext",
    "EnableNonClientDpiScaling",
    "AdjustWindowRectExForDpi",
    "GetSystemMetricsForDpi",
    "SystemParametersInfoForDpi",
    # WinRT (Windows 8+; combase.dll is loaded dynamically with a
    # fallback in src/media_session.rs, never imported)
    "RoInitialize",
    "RoUninitialize",
    "RoActivateInstance",
    "RoGetActivationFactory",
    "WindowsCreateString",
    "WindowsDeleteString",
    "WindowsGetStringRawBuffer",
}
FORBIDDEN_PREFIXES = ("PathCch", "AppPolicy", "api-ms-", "ext-ms-")

MACHINES = {"x64": 0x8664, "x86": 0x014C}


def parse_pe(data: bytes):
    """Return (machine, subsystem_version, {dll: [functions]}, problems)."""
    problems = []
    if len(data) < 0x40 or data[:2] != b"MZ":
        return None, None, {}, ["not a PE file (no MZ header)"]
    (pe_offset,) = struct.unpack_from("<I", data, 0x3C)
    if data[pe_offset : pe_offset + 4] != b"PE\0\0":
        return None, None, {}, ["not a PE file (no PE signature)"]
    coff = pe_offset + 4
    machine, section_count = struct.unpack_from("<HH", data, coff)
    (optional_size,) = struct.unpack_from("<H", data, coff + 16)
    optional = coff + 20
    (magic,) = struct.unpack_from("<H", data, optional)
    if magic == 0x20B:  # PE32+
        thunk_size, ordinal_flag, dirs_offset = 8, 1 << 63, optional + 112
        (dir_count,) = struct.unpack_from("<I", data, optional + 108)
    elif magic == 0x10B:  # PE32
        thunk_size, ordinal_flag, dirs_offset = 4, 1 << 31, optional + 96
        (dir_count,) = struct.unpack_from("<I", data, optional + 92)
    else:
        return machine, None, {}, [f"unknown optional-header magic {magic:#x}"]
    # Major/MinorSubsystemVersion sit at offset 48 in both layouts.
    subsystem = struct.unpack_from("<HH", data, optional + 48)

    sections = []
    section_table = optional + optional_size
    for index in range(section_count):
        entry = section_table + index * 40
        virtual_size, virtual_addr, raw_size, raw_ptr = struct.unpack_from(
            "<IIII", data, entry + 8
        )
        sections.append((virtual_addr, max(virtual_size, raw_size), raw_ptr))

    def rva_to_offset(rva: int):
        for virtual_addr, size, raw_ptr in sections:
            if virtual_addr <= rva < virtual_addr + size:
                return raw_ptr + (rva - virtual_addr)
        return rva if rva < len(data) else None  # headers are mapped 1:1

    def read_cstring(rva: int):
        offset = rva_to_offset(rva)
        if offset is None:
            return None
        end = data.find(b"\0", offset)
        if end < 0:
            return None
        return data[offset:end].decode("ascii", "replace")

    def directory(index: int):
        if index >= dir_count:
            return 0
        (rva,) = struct.unpack_from("<I", data, dirs_offset + index * 8)
        return rva

    if directory(13):  # delay-load import directory
        problems.append(
            "has delay-load imports, which bypass the Windows 7 import check"
        )
    import_rva = directory(1)
    if not import_rva:
        problems.append("no import table found")
        return machine, subsystem, {}, problems

    imports = {}
    descriptor = rva_to_offset(import_rva)
    if descriptor is None:
        return machine, subsystem, {}, ["import table RVA out of range"]
    while True:
        original_first, _stamp, _chain, name_rva, first = struct.unpack_from(
            "<IIIII", data, descriptor
        )
        descriptor += 20
        if not (original_first or name_rva or first):
            break
        dll = (read_cstring(name_rva) or "?").lower()
        thunk_rva = original_first or first
        thunk = rva_to_offset(thunk_rva)
        functions = []
        if thunk is None:
            problems.append(f"{dll}: thunk table RVA out of range")
            continue
        while True:
            if thunk_size == 8:
                (value,) = struct.unpack_from("<Q", data, thunk)
            else:
                (value,) = struct.unpack_from("<I", data, thunk)
            thunk += thunk_size
            if value == 0:
                break
            if value & ordinal_flag:
                problems.append(
                    f"{dll}: ordinal import #{value & 0xFFFF} "
                    "cannot be checked for Windows 7 availability"
                )
                continue
            # Hint/name entry: u16 hint, then the ASCII name.
            name = read_cstring(value + 2)
            functions.append(name or "?")
        imports.setdefault(dll, []).extend(functions)
    return machine, subsystem, imports, problems


def check(path: Path, arch: str | None) -> list[str]:
    machine, subsystem, imports, problems = parse_pe(path.read_bytes())
    label = str(path)
    problems = [f"{label}: {problem}" for problem in problems]
    if arch and machine is not None and machine != MACHINES[arch]:
        problems.append(
            f"{label}: PE machine {machine:#06x} does not match --arch {arch}"
        )
    if subsystem is not None and subsystem > (6, 1):
        problems.append(
            f"{label}: subsystem version {subsystem[0]}.{subsystem[1]} "
            "is newer than Windows 7 (6.1)"
        )
    for dll, functions in sorted(imports.items()):
        if dll not in ALLOWED_DLLS:
            problems.append(
                f"{label}: imports {dll}, which is not a reviewed "
                "Windows 7 system DLL (see ALLOWED_DLLS)"
            )
        for function in functions:
            if function in FORBIDDEN_FUNCTIONS or function.startswith(
                FORBIDDEN_PREFIXES
            ):
                problems.append(
                    f"{label}: imports {dll}!{function}, which does "
                    "not exist on Windows 7"
                )
    if not problems:
        total = sum(len(functions) for functions in imports.values())
        print(
            f"ok: {label}: {total} imports from {len(imports)} "
            f"Windows 7 system DLLs, subsystem "
            f"{subsystem[0]}.{subsystem[1]}"
        )
    return problems


def main(argv: list[str]) -> int:
    arch = None
    paths = []
    index = 0
    while index < len(argv):
        arg = argv[index]
        if arg == "--arch" and index + 1 < len(argv):
            arch = argv[index + 1]
            index += 2
        elif arg.startswith("--arch="):
            arch = arg.split("=", 1)[1]
            index += 1
        elif arg in ("-h", "--help"):
            print(__doc__)
            return 0
        else:
            paths.append(Path(arg))
            index += 1
    if arch is not None and arch not in MACHINES:
        print(f"check-win7-imports: --arch must be x64 or x86, got {arch!r}")
        return 2
    if not paths:
        print("usage: check-win7-imports.py [--arch x64|x86] Samava.exe [...]")
        return 2
    problems = []
    for path in paths:
        if not path.is_file():
            problems.append(f"{path}: no such file")
            continue
        problems.extend(check(path, arch))
    if problems:
        print("Windows 7 import check FAILED:")
        for problem in problems:
            print(f"  - {problem}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

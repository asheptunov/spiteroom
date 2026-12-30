#!/usr/bin/env python3
"""Write macOS Finder layout metadata (.DS_Store) for a mounted DMG volume.

Pure Python (standard library only) and Finder-free: generates the Buddy
Allocator B-tree `.DS_Store` and HFS+ Alias v2 background record directly from
the mounted volume's real file CNIDs/inodes, avoiding flaky Finder AppleScript
on headless macOS CI runners.

Layout geometry matches `assets/brand/generate.py` (`DMG_PT_SIZE = 660x420`).
"""

from __future__ import annotations

import argparse
import os
import plistlib
import struct
import subprocess
import sys
import time
from pathlib import Path

import brand

_BRAND = brand.env_values(brand.load())
DEFAULT_VOLNAME = _BRAND["BRAND_DMG_VOLUME_NAME"]
DEFAULT_APP_NAME = _BRAND["BRAND_BUNDLE_NAME"]

# Window and icon geometry in points (must stay in sync with assets/brand/generate.py).
WINDOW_X = 200
WINDOW_Y = 120
CONTENT_WIDTH = 660
CONTENT_HEIGHT = 420
TITLEBAR_HEIGHT = 28
ICON_SIZE = 108.0
TEXT_SIZE = 13.0
APP_ICON_POS = (192, 232)
APPLICATIONS_ICON_POS = (468, 232)

# Seconds between HFS+ epoch (1904-01-01) and Unix epoch (1970-01-01).
MAC_EPOCH_OFFSET = 2082844800

# FinderInfo xattr value with kHasCustomIcon (0x0400) set at offset 8..10.
CUSTOM_ICON_FINDER_INFO_HEX = (
    "0000000000000000"
    "0400000000000000"
    "0000000000000000"
    "0000000000000000"
)

# Alias v2 tagged extra field IDs.
TAG_CARBON_FOLDER_NAME = 0
TAG_CNID_PATH = 1
TAG_CARBON_PATH = 2
TAG_UTF16_TARGET_NAME = 14
TAG_UTF16_VOLUME_NAME = 15
TAG_POSIX_PATH = 18
TAG_VOLUME_MOUNT_POINT = 19
TAG_END = 0xFFFF


def _unix_to_mac_time(unix_ts: float) -> int:
    return max(0, int(unix_ts) + MAC_EPOCH_OFFSET) & 0xFFFFFFFF


def _pascal_padded(text: str, total_len: int) -> bytes:
    """Encode a MacRoman Pascal string padded with NUL bytes to `total_len`."""
    raw = text.encode("mac_roman", errors="replace")[: total_len - 1]
    return bytes([len(raw)]) + raw.ljust(total_len - 1, b"\x00")


def _alias_tag(tag_id: int, payload: bytes) -> bytes:
    pad = b"\x00" if (len(payload) & 1) else b""
    return struct.pack(">HH", tag_id, len(payload)) + payload + pad


def build_alias_v2(
    *,
    volname: str,
    mount_point: str,
    rel_path: str,
    vol_created_unix: float,
    target_created_unix: float,
    parent_cnid: int,
    target_cnid: int,
    cnid_path: list[int],
    fs_type: bytes = b"H+",
) -> bytes:
    """Build a macOS Alias Version 2 binary record pointing to `rel_path` on a DMG."""
    parts = [p for p in rel_path.strip("/").split("/") if p]
    if not parts:
        raise ValueError("rel_path must name a file inside the mounted volume")
    target_name = parts[-1]
    parent_name = parts[-2] if len(parts) >= 2 else volname
    carbon_path = ":".join([volname, *parts])
    posix_path = "/" + "/".join(parts)

    extras = bytearray()
    extras += _alias_tag(TAG_CARBON_FOLDER_NAME, parent_name.encode("mac_roman", errors="replace"))
    if cnid_path:
        extras += _alias_tag(TAG_CNID_PATH, struct.pack(f">{len(cnid_path)}I", *cnid_path))
    extras += _alias_tag(TAG_CARBON_PATH, carbon_path.encode("mac_roman", errors="replace"))

    target_u16 = target_name.encode("utf-16-be")
    extras += _alias_tag(TAG_UTF16_TARGET_NAME, struct.pack(">H", len(target_name)) + target_u16)

    vol_u16 = volname.encode("utf-16-be")
    extras += _alias_tag(TAG_UTF16_VOLUME_NAME, struct.pack(">H", len(volname)) + vol_u16)

    extras += _alias_tag(TAG_POSIX_PATH, posix_path.encode("utf-8"))
    extras += _alias_tag(TAG_VOLUME_MOUNT_POINT, mount_point.encode("utf-8"))
    extras += struct.pack(">HH", TAG_END, 0)

    # Alias v2 fixed header is 150 bytes:
    #   4s creator (0), H size, H version (2), H kind (0=file),
    #   28s volname, I vol_created, 2s fs_type, H drive_type (5=other/ejectable),
    #   I parent_cnid, 64s target_name, I target_cnid, I target_created,
    #   4s file_type (0), 4s file_creator (0), h nlvl_from (-1), h nlvl_to (-1),
    #   I vol_attrs (0x00000d02), H vol_fsid (0), 10s reserved (0).
    total_size = 150 + len(extras)
    header = struct.pack(
        ">4sHHH28sI2sHI64sII4s4shhIH10s",
        b"\x00\x00\x00\x00",
        total_size,
        2,
        0,
        _pascal_padded(volname, 28),
        _unix_to_mac_time(vol_created_unix),
        fs_type[:2].ljust(2, b"\x00"),
        5,
        parent_cnid & 0xFFFFFFFF,
        _pascal_padded(target_name, 64),
        target_cnid & 0xFFFFFFFF,
        _unix_to_mac_time(target_created_unix),
        b"\x00\x00\x00\x00",
        b"\x00\x00\x00\x00",
        -1,
        -1,
        0x00000D02,
        0,
        b"\x00" * 10,
    )
    assert len(header) == 150
    return header + bytes(extras)


def _encode_ds_record(filename: str, struct_id: bytes, data_type: bytes, payload: bytes) -> bytes:
    name_u16 = filename.encode("utf-16-be")
    header = struct.pack(">I", len(name_u16) // 2) + name_u16 + struct_id + data_type
    if data_type == b"blob":
        return header + struct.pack(">I", len(payload)) + payload
    if data_type == b"long":
        if len(payload) != 4:
            raise ValueError("long record payload must be 4 bytes")
        return header + payload
    raise ValueError(f"unsupported DS_Store data_type: {data_type!r}")


def _alloc_addr(offset: int, size_log2: int) -> int:
    if offset & 0x1F:
        raise ValueError(f"block offset must be 32-byte aligned: {offset:#x}")
    return (offset & ~0x1F) | (size_log2 & 0x1F)


def build_ds_store(records: list[tuple[str, bytes, bytes, bytes]]) -> bytes:
    """Serialize sorted `.DS_Store` records into a single-leaf Buddy Allocator file."""
    # Finder looks up records in UTF-16 case-insensitive filename order, then struct_id.
    ordered = sorted(records, key=lambda r: (r[0].lower(), r[1]))

    leaf_body = bytearray(struct.pack(">II", 0, len(ordered)))
    for filename, struct_id, data_type, payload in ordered:
        leaf_body += _encode_ds_record(filename, struct_id, data_type, payload)

    page_size = 4096
    if len(leaf_body) > page_size:
        raise ValueError(f"B-tree leaf exceeded single page ({len(leaf_body)} > {page_size} bytes)")
    leaf_page = bytes(leaf_body).ljust(page_size, b"\x00")

    # DSDB superblock (32 bytes, stored in a 32-byte buddy block = 2^5).
    dsdb_block = struct.pack(
        ">IIIII",
        2,  # root_node block ID
        0,  # tree_levels (0 = single leaf node)
        len(ordered),  # record_count
        1,  # node_count
        page_size,
    ).ljust(32, b"\x00")

    # Buddy block layout (offsets relative to byte 4 of the file):
    #   0x0000..0x0020 (32 B): reserved header region (not a buddy block)
    #   0x0020..0x0040 (32 B): block 1 = DSDB superblock (log2=5)
    #   0x0800..0x1000 (2048 B): block 0 = allocator root block (log2=11)
    #   0x1000..0x2000 (4096 B): block 2 = B-tree leaf page (log2=12)
    # Remaining gaps in 0x0000..0x2000 are registered as properly aligned power-of-2
    # free blocks: 0x0040 (64), 0x0080 (128), 0x0100 (256), 0x0200 (512), 0x0400 (1024).
    root_offset = 0x0800
    root_log2 = 11  # 2048 bytes
    root_size = 1 << root_log2
    dsdb_offset = 0x0020
    dsdb_log2 = 5  # 32 bytes
    leaf_offset = 0x1000
    leaf_log2 = 12  # 4096 bytes
    file_body_size = 0x2000

    root = bytearray()
    root += struct.pack(">II", 3, 0)  # 3 allocated blocks (0, 1, 2)
    addresses = [0] * 256
    addresses[0] = _alloc_addr(root_offset, root_log2)
    addresses[1] = _alloc_addr(dsdb_offset, dsdb_log2)
    addresses[2] = _alloc_addr(leaf_offset, leaf_log2)
    root += struct.pack(">256I", *addresses)

    # Table of contents: 1 entry ("DSDB" -> block 1).
    root += struct.pack(">I", 1)
    root += bytes([4]) + b"DSDB" + struct.pack(">I", 1)

    # 32 free lists (2^0 .. 2^31).
    free_by_log2 = {
        6: [0x0040],
        7: [0x0080],
        8: [0x0100],
        9: [0x0200],
        10: [0x0400],
    }
    for exp in range(32):
        entries = free_by_log2.get(exp, [])
        root += struct.pack(">I", len(entries))
        for off in entries:
            root += struct.pack(">I", off)

    if len(root) > root_size:
        raise ValueError(f"allocator root exceeded {root_size} bytes")
    root_block = bytes(root).ljust(root_size, b"\x00")

    body = bytearray(file_body_size)
    # Buddy file header sits at offset 0x0000..0x0020 (bytes 4..36 of the file).
    body[0x0000:0x0020] = struct.pack(">4sIII16s", b"Bud1", root_offset, root_size, root_offset, b"\x00" * 16)
    body[dsdb_offset : dsdb_offset + 32] = dsdb_block
    body[root_offset : root_offset + root_size] = root_block
    body[leaf_offset : leaf_offset + page_size] = leaf_page

    return struct.pack(">I", 1) + bytes(body)


def _stat_birth_time(st: os.stat_result) -> float:
    return float(getattr(st, "st_birthtime", st.st_mtime))


def build_dmg_records(
    *,
    volname: str,
    mount_point: Path,
    background_rel: str,
    app_name: str = DEFAULT_APP_NAME,
    applications_name: str = "Applications",
) -> list[tuple[str, bytes, bytes, bytes]]:
    """Build the full set of `.DS_Store` records for the mounted DMG."""
    bg_path = mount_point / background_rel
    if not bg_path.is_file():
        raise FileNotFoundError(f"background image not found on mounted volume: {bg_path}")

    vol_st = os.stat(mount_point)
    bg_st = os.stat(bg_path)
    parent_st = os.stat(bg_path.parent)

    # Walk parent directories from bg_path.parent up to mount_point (excluding mount_point)
    # to build the CNID path expected by macOS Alias v2.
    cnid_path: list[int] = []
    cur = bg_path.parent
    mount_resolved = mount_point.resolve()
    while cur.resolve() != mount_resolved:
        cnid_path.append(os.stat(cur).st_ino & 0xFFFFFFFF)
        if cur.parent == cur:
            break
        cur = cur.parent

    alias = build_alias_v2(
        volname=volname,
        mount_point=f"/Volumes/{volname}",
        rel_path=background_rel,
        vol_created_unix=_stat_birth_time(vol_st),
        target_created_unix=_stat_birth_time(bg_st),
        parent_cnid=parent_st.st_ino,
        target_cnid=bg_st.st_ino,
        cnid_path=cnid_path,
    )

    bwsp = plistlib.dumps(
        {
            "ContainerShowSidebar": False,
            "ShowPathbar": False,
            "ShowSidebar": False,
            "ShowStatusBar": False,
            "ShowTabView": False,
            "ShowToolbar": False,
            "WindowBounds": (
                f"{{{{{WINDOW_X}, {WINDOW_Y}}}, "
                f"{{{CONTENT_WIDTH}, {CONTENT_HEIGHT + TITLEBAR_HEIGHT}}}}}"
            ),
        },
        fmt=plistlib.FMT_BINARY,
    )
    icvp = plistlib.dumps(
        {
            "arrangeBy": "none",
            "backgroundColorBlue": 1.0,
            "backgroundColorGreen": 1.0,
            "backgroundColorRed": 1.0,
            "backgroundImageAlias": alias,
            "backgroundType": 2,
            "gridOffsetX": 0.0,
            "gridOffsetY": 0.0,
            "gridSpacing": 100.0,
            "iconSize": ICON_SIZE,
            "labelOnBottom": True,
            "showIconPreview": True,
            "showItemInfo": False,
            "textSize": TEXT_SIZE,
            "viewOptionsVersion": 1,
        },
        fmt=plistlib.FMT_BINARY,
    )
    app_iloc = struct.pack(">II4s4s", APP_ICON_POS[0], APP_ICON_POS[1], b"\xff\xff\xff\xff", b"\xff\xff\x00\x00")
    apps_iloc = struct.pack(
        ">II4s4s", APPLICATIONS_ICON_POS[0], APPLICATIONS_ICON_POS[1], b"\xff\xff\xff\xff", b"\xff\xff\x00\x00"
    )

    return [
        (".", b"bwsp", b"blob", bwsp),
        (".", b"icvp", b"blob", icvp),
        (".", b"vSrn", b"long", struct.pack(">I", 1)),
        (app_name, b"Iloc", b"blob", app_iloc),
        (applications_name, b"Iloc", b"blob", apps_iloc),
    ]


def apply_custom_volume_icon(mount_point: Path) -> None:
    """Mark the mounted volume root as having a custom `.VolumeIcon.icns`."""
    if not (mount_point / ".VolumeIcon.icns").is_file():
        return
    subprocess.run(
        ["xattr", "-wx", "com.apple.FinderInfo", CUSTOM_ICON_FINDER_INFO_HEX, str(mount_point)],
        check=True,
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mount", required=True, type=Path, help="Mounted read-write DMG root directory")
    parser.add_argument("--volname", default=DEFAULT_VOLNAME, help="DMG volume name")
    parser.add_argument("--app-name", default=DEFAULT_APP_NAME, help="App bundle name inside the DMG")
    parser.add_argument(
        "--background",
        default=".background/background.tiff",
        help="Path to background image relative to --mount",
    )
    parser.add_argument(
        "--skip-xattr",
        action="store_true",
        help="Skip setting com.apple.FinderInfo custom-icon xattr (for non-macOS tests)",
    )
    args = parser.parse_args(argv)

    records = build_dmg_records(
        volname=args.volname,
        mount_point=args.mount,
        background_rel=args.background,
        app_name=args.app_name,
    )
    ds_store_bytes = build_ds_store(records)
    (args.mount / ".DS_Store").write_bytes(ds_store_bytes)

    if not args.skip_xattr:
        apply_custom_volume_icon(args.mount)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

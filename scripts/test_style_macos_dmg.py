#!/usr/bin/env python3
"""Hermetic unit tests for scripts/style_macos_dmg.py (.DS_Store + Alias v2)."""

from __future__ import annotations

import plistlib
import struct
import tempfile
import unittest
from pathlib import Path

import style_macos_dmg as mod


def parse_ds_store(blob: bytes) -> dict[tuple[str, bytes], tuple[bytes, bytes]]:
    """Minimal independent parser verifying the Buddy Allocator + single-leaf B-tree."""
    assert struct.unpack_from(">I", blob, 0)[0] == 1, "missing leading alignment word"
    body = blob[4:]
    magic, root_off, root_size, root_off_dup = struct.unpack_from(">4sIII", body, 0)
    assert magic == b"Bud1", f"unexpected magic: {magic!r}"
    assert root_off == root_off_dup, "root offset mismatch in header"

    root = body[root_off : root_off + root_size]
    block_count, zero = struct.unpack_from(">II", root, 0)
    assert zero == 0
    assert block_count >= 3
    addrs = struct.unpack_from(">256I", root, 8)
    toc_pos = 8 + 256 * 4
    toc_count = struct.unpack_from(">I", root, toc_pos)[0]
    assert toc_count == 1
    name_len = root[toc_pos + 4]
    toc_name = root[toc_pos + 5 : toc_pos + 5 + name_len]
    assert toc_name == b"DSDB"
    dsdb_id = struct.unpack_from(">I", root, toc_pos + 5 + name_len)[0]

    def read_block(bid: int) -> bytes:
        addr = addrs[bid]
        off = addr & ~0x1F
        sz = 1 << (addr & 0x1F)
        return body[off : off + sz]

    dsdb = read_block(dsdb_id)
    root_node_id, levels, rec_count, node_count, page_size = struct.unpack_from(">IIIII", dsdb, 0)
    assert levels == 0
    assert node_count == 1
    assert page_size == 4096

    leaf = read_block(root_node_id)
    mode, leaf_count = struct.unpack_from(">II", leaf, 0)
    assert mode == 0
    assert leaf_count == rec_count

    pos = 8
    out: dict[tuple[str, bytes], tuple[bytes, bytes]] = {}
    prev_key: tuple[str, bytes] | None = None
    for _ in range(leaf_count):
        flen = struct.unpack_from(">I", leaf, pos)[0]
        pos += 4
        fname = leaf[pos : pos + flen * 2].decode("utf-16-be")
        pos += flen * 2
        struct_id = leaf[pos : pos + 4]
        data_type = leaf[pos + 4 : pos + 8]
        pos += 8
        key = (fname.lower(), struct_id)
        if prev_key is not None:
            assert prev_key <= key, f"records out of order: {prev_key} > {key}"
        prev_key = key
        if data_type == b"blob":
            blen = struct.unpack_from(">I", leaf, pos)[0]
            pos += 4
            payload = leaf[pos : pos + blen]
            pos += blen
        elif data_type == b"long":
            payload = leaf[pos : pos + 4]
            pos += 4
        else:
            raise AssertionError(f"unexpected data_type: {data_type!r}")
        out[(fname, struct_id)] = (data_type, payload)
    return out


class StyleMacosDmgTests(unittest.TestCase):
    def test_ds_store_roundtrip_and_layout(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            mount = Path(tmp)
            bg_dir = mount / ".background"
            bg_dir.mkdir()
            bg_file = bg_dir / "background.tiff"
            bg_file.write_bytes(b"fake tiff")

            rc = mod.main(
                [
                    "--mount",
                    str(mount),
                    "--volname",
                    "Spiteroom",
                    "--background",
                    ".background/background.tiff",
                    "--skip-xattr",
                ]
            )
            self.assertEqual(rc, 0)
            ds_path = mount / ".DS_Store"
            self.assertTrue(ds_path.is_file())

            parsed = parse_ds_store(ds_path.read_bytes())
            self.assertEqual(len(parsed), 5)

            # Window bounds & hidden chrome
            dtype, bwsp_raw = parsed[(".", b"bwsp")]
            self.assertEqual(dtype, b"blob")
            bwsp = plistlib.loads(bwsp_raw)
            self.assertFalse(bwsp["ShowToolbar"])
            self.assertFalse(bwsp["ShowSidebar"])
            self.assertFalse(bwsp["ShowStatusBar"])
            self.assertIn(f"{{{mod.CONTENT_WIDTH}, {mod.CONTENT_HEIGHT + mod.TITLEBAR_HEIGHT}}}", bwsp["WindowBounds"])

            # Icon view options + Alias v2 background record
            dtype, icvp_raw = parsed[(".", b"icvp")]
            self.assertEqual(dtype, b"blob")
            icvp = plistlib.loads(icvp_raw)
            self.assertEqual(icvp["backgroundType"], 2)
            self.assertEqual(icvp["iconSize"], mod.ICON_SIZE)
            self.assertTrue(icvp["labelOnBottom"])
            alias = icvp["backgroundImageAlias"]
            size_field, version, kind = struct.unpack_from(">HHH", alias, 4)
            self.assertEqual(size_field, len(alias))
            self.assertEqual(version, 2)
            self.assertEqual(kind, 0)
            self.assertIn(b"Spiteroom", alias)
            self.assertIn(b"/.background/background.tiff", alias)

            # View version
            dtype, vsrn = parsed[(".", b"vSrn")]
            self.assertEqual(dtype, b"long")
            self.assertEqual(struct.unpack(">I", vsrn)[0], 1)

            # Icon positions
            _, app_iloc = parsed[("Spiteroom.app", b"Iloc")]
            self.assertEqual(struct.unpack_from(">II", app_iloc, 0), mod.APP_ICON_POS)
            _, apps_iloc = parsed[("Applications", b"Iloc")]
            self.assertEqual(struct.unpack_from(">II", apps_iloc, 0), mod.APPLICATIONS_ICON_POS)

    def test_missing_background_fails_loudly(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(FileNotFoundError):
                mod.build_dmg_records(
                    volname="Spiteroom",
                    mount_point=Path(tmp),
                    background_rel=".background/background.tiff",
                )


if __name__ == "__main__":
    unittest.main()

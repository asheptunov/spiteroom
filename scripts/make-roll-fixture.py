#!/usr/bin/env python3
"""Build a multi-frame CR3 "roll" from a single-frame CR3.

Canon RAW-burst rolls store every frame of the burst as one sample in the
raw CRX trak (and one sample in the CTMD metadata trak). This script turns a
single-frame CR3 into an N-frame roll by rewriting those traks' sample
tables (stts/stsz/co64) so they describe N chunks of one sample each — all
chunks pointing at the file's one real CRX/CTMD payload. No image data is
duplicated; every frame decodes the same bytes.

Growing co64 (8 bytes per extra entry, per trak) grows moov, which shifts
mdat and the uuid boxes that follow it — so every absolute file offset held
in any trak's co64 and in Canon's CTBO box is rebased by the total shift.

Usage: make_roll.py <in.cr3> <out.cr3> <frames>
"""
import struct
import sys

CONTAINERS = {b"moov", b"trak", b"mdia", b"minf", b"stbl"}
CR3DESC_UUID = bytes.fromhex("85c0b687820f11e08111f4ce462b6a48")


def walk(buf, start, end, depth=0, path=()):
    """Yield (path, box_type, box_start, header_len, box_end) for all boxes."""
    pos = start
    while pos + 8 <= end:
        size, typ = struct.unpack_from(">I4s", buf, pos)
        hdr = 8
        if size == 1:
            size = struct.unpack_from(">Q", buf, pos + 8)[0]
            hdr = 16
        elif size == 0:
            size = end - pos
        if typ == b"uuid":
            hdr += 16
        box_end = pos + size
        yield (path, typ, pos, hdr, box_end)
        if typ in CONTAINERS:
            yield from walk(buf, pos + hdr, box_end, depth + 1, path + (typ,))
        elif typ == b"uuid" and buf[pos + 8 : pos + 24] == CR3DESC_UUID:
            yield from walk(buf, pos + hdr, box_end, depth + 1, path + (b"cr3d",))
        pos = box_end


def stbl_children(buf, boxes, trak_idx):
    """Sample-table child boxes {typ: (start, hdr, end)} of the given trak."""
    n = -1
    out = {}
    for path, typ, start, hdr, end in boxes:
        if path == (b"moov",) and typ == b"trak":
            n += 1
        if n == trak_idx and path == (b"moov", b"trak", b"mdia", b"minf", b"stbl"):
            out[typ] = (start, hdr, end)
    return out


def main(src_path, dst_path, frames):
    buf = bytearray(open(src_path, "rb").read())
    boxes = list(walk(buf, 0, len(buf)))

    moov = next(b for b in boxes if b[1] == b"moov" and b[0] == ())
    traks = [i for _, t, i, _, _ in boxes if t == b"trak"]
    print(f"moov @{moov[2]}..{moov[4]}, {len(traks)} traks")

    # Traks to expand to N samples: the big CRX raw trak and the CTMD trak.
    # Identify by stsd child: CRAW entry with the largest sample, and CTMD.
    def stsd_kind(tid):
        st = stbl_children(buf, boxes, tid)
        s, h, e = st[b"stsd"]
        return buf[s + h : e]

    def first_sample_size(tid):
        st = stbl_children(buf, boxes, tid)
        s, h, _ = st[b"stsz"]
        size_field, count = struct.unpack_from(">II", buf, s + h + 4)
        assert count == 1, f"trak {tid} already has {count} samples"
        return size_field if size_field else struct.unpack_from(">I", buf, s + h + 12)[0]

    # 'CRAW' is Canon's sample-entry name on every image trak (even the JPEG
    # preview); the CRX-coded ones carry a CMP1 sub-box. The raw trak is the
    # CMP1 trak with the biggest sample.
    crx_traks = [t for t in range(len(traks)) if b"CMP1" in stsd_kind(t)]
    ctmd_traks = [t for t in range(len(traks)) if b"CTMD" in stsd_kind(t)]
    raw_trak = max(crx_traks, key=first_sample_size)
    assert len(ctmd_traks) == 1, ctmd_traks
    targets = [raw_trak, ctmd_traks[0]]
    print(f"CRX traks {crx_traks} (raw = {raw_trak}), CTMD trak {ctmd_traks[0]}")

    # Total growth is known up front: each target trak gains (frames-1)
    # co64 entries, plus (frames-1) stsz entries when its table is explicit.
    delta = 0
    for tid in targets:
        st = stbl_children(buf, boxes, tid)
        s, h, _ = st[b"stsz"]
        (size_field,) = struct.unpack_from(">I", buf, s + h + 4)
        delta += 8 * (frames - 1) + (4 * (frames - 1) if size_field == 0 else 0)
    moov_end_old = moov[4]
    print(f"growing moov by {delta} bytes; rebasing offsets >= {moov_end_old}")

    # --- pass 1: rebase absolute offsets while tables are still pristine --
    # Every co64 entry (all traks) and CTBO record points into mdat / the
    # uuid boxes after moov, which shift by delta.
    for tid in range(len(traks)):
        st = stbl_children(buf, boxes, tid)
        s, h, _ = st[b"co64"]
        (n_ent,) = struct.unpack_from(">I", buf, s + h + 4)
        for i in range(n_ent):
            p = s + h + 8 + 8 * i
            (off,) = struct.unpack_from(">Q", buf, p)
            if off >= moov_end_old:
                struct.pack_into(">Q", buf, p, off + delta)
    for path, typ, s, h, e in boxes:
        if typ == b"CTBO" and path and path[-1] == b"cr3d":
            (n_rec,) = struct.unpack_from(">I", buf, s + h)
            for i in range(n_rec):
                p = s + h + 4 + i * 20 + 4  # skip u32 index
                (off,) = struct.unpack_from(">Q", buf, p)
                if off >= moov_end_old:
                    struct.pack_into(">Q", buf, p, off + delta)

    # --- pass 2: collect patches ------------------------------------------
    # In-place edits (no size change) and insertions (grow stsz/co64 tables).
    inserts = []  # (file_offset, bytes_to_insert, boxes_to_grow[start offsets])

    def ancestors_of(s):
        return [
            b[2]
            for b in boxes
            if b[1] in (b"moov", b"trak", b"mdia", b"minf", b"stbl")
            and b[2] <= s < b[4]
        ] + [s]

    for tid in targets:
        st = stbl_children(buf, boxes, tid)

        # stts: single (sample_count, delta) run -> count = frames
        s, h, _ = st[b"stts"]
        (n_ent,) = struct.unpack_from(">I", buf, s + h + 4)
        assert n_ent == 1, f"trak {tid} stts entries {n_ent}"
        struct.pack_into(">I", buf, s + h + 8, frames)

        # stsz: bump sample_count; table form also gets frames-1 more entries
        s, h, e = st[b"stsz"]
        size_field, count = struct.unpack_from(">II", buf, s + h + 4)
        assert count == 1, f"trak {tid} stsz count {count}"
        struct.pack_into(">I", buf, s + h + 8, frames)
        if size_field == 0:
            (entry0,) = struct.unpack_from(">I", buf, s + h + 12)
            inserts.append((e, struct.pack(">I", entry0) * (frames - 1), ancestors_of(s)))

        # stsc: one entry (first_chunk=1, samples_per_chunk=1) covers N chunks
        s, h, _ = st[b"stsc"]
        n_ent, fc, spc = struct.unpack_from(">III", buf, s + h + 4)
        assert (n_ent, fc, spc) == (1, 1, 1), f"trak {tid} stsc {(n_ent, fc, spc)}"

        # co64: 1 -> N entries, all repeating the (already rebased) offset
        s, h, e = st[b"co64"]
        n_ent, off0 = struct.unpack_from(">IQ", buf, s + h + 4)
        assert n_ent == 1, f"trak {tid} co64 entries {n_ent}"
        struct.pack_into(">I", buf, s + h + 4, frames)
        inserts.append((e, struct.pack(">Q", off0) * (frames - 1), ancestors_of(s)))

    assert delta == sum(len(x) for _, x, _ in inserts)

    # Grow the size fields of every box that contains an insertion point.
    grow_by = {}
    for _, extra, ancestors in inserts:
        for a in ancestors:
            grow_by[a] = grow_by.get(a, 0) + len(extra)
    for a, g in grow_by.items():
        (size,) = struct.unpack_from(">I", buf, a)
        assert size not in (0, 1), "large boxes unsupported here"
        struct.pack_into(">I", buf, a, size + g)

    # Splice in the co64 extensions, back to front.
    for pos, extra, _ in sorted(inserts, reverse=True):
        buf[pos:pos] = extra

    open(dst_path, "wb").write(buf)
    print(f"wrote {dst_path} ({len(buf)} bytes, {frames} frames)")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], int(sys.argv[3]))

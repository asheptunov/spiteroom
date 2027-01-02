//! Seekable strip starts for bounded native camera windows. The index checks
//! the complete structure. Requested strips are then decoded and validated.
use super::{compressed_length, decode_strip, invalid, AiPlate, PIXELS};
use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::atomic::{AtomicBool, Ordering},
};

pub struct StripIndex {
    width: usize,
    height: usize,
    offsets: Vec<u64>,
}

impl StripIndex {
    /// The stream must be positioned at the first strip and end immediately
    /// after the last strip. At 128 MP the index holds fewer than 500 offsets.
    pub fn open(
        reader: &mut (impl Read + Seek),
        (width, height): (usize, usize),
    ) -> io::Result<Self> {
        let count = width
            .checked_mul(height)
            .filter(|n| (1..=128_000_000).contains(n))
            .ok_or_else(invalid)?;
        let start = reader.stream_position()?;
        let end = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(start))?;
        let mut offsets = Vec::with_capacity(count.div_ceil(PIXELS));
        for offset in (0..count).step_by(PIXELS) {
            offsets.push(reader.stream_position()?);
            let compressed = compressed_length(reader, (count - offset).min(PIXELS))?;
            if reader.seek(SeekFrom::Current(compressed as i64))? > end {
                return Err(invalid());
            }
        }
        if reader.stream_position()? != end {
            return Err(invalid());
        }
        Ok(Self {
            width,
            height,
            offsets,
        })
    }

    /// Read the specified full-resolution camera rectangle. The same stream
    /// used to build the index must be held open across the operation.
    pub fn read_region(
        &self,
        reader: &mut (impl Read + Seek),
        (x, y, width, height): (usize, usize, usize, usize),
        max_pixels: usize,
        cancel: Option<&AtomicBool>,
    ) -> io::Result<AiPlate> {
        let size = width
            .checked_mul(height)
            .filter(|n| (1..=max_pixels).contains(n))
            .ok_or_else(invalid)?;
        let right = x
            .checked_add(width)
            .filter(|r| *r <= self.width)
            .ok_or_else(invalid)?;
        let bottom = y
            .checked_add(height)
            .filter(|b| *b <= self.height)
            .ok_or_else(invalid)?;
        let mut rgb = vec![[0; 3]; size];
        let first = (y * self.width + x) / PIXELS;
        let last = ((bottom - 1) * self.width + right - 1) / PIXELS;
        for strip in first..=last {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Denoise read cancelled",
                ));
            }
            let offset = strip * PIXELS;
            let len = (self.width * self.height - offset).min(PIXELS);
            reader.seek(SeekFrom::Start(self.offsets[strip]))?;
            decode_strip(reader, len, |p, value| {
                let i = offset + p;
                let (col, row) = (i % self.width, i / self.width);
                if (x..right).contains(&col) && (y..bottom).contains(&row) {
                    rgb[(row - y) * width + col - x] = value;
                }
            })?;
        }
        AiPlate::new(width, height, rgb).ok_or_else(invalid)
    }
}

#[test]
fn indexed_read_crosses_strip_boundaries_and_checks_lengths_and_regions() {
    use std::io::Cursor;
    let (width, height) = (1025, 520);
    let plate = AiPlate::new(
        width,
        height,
        (0..width * height)
            .map(|i| [i as u16, (i / width) as u16, 65535])
            .collect(),
    )
    .unwrap();
    let mut bytes = vec![9; 32];
    super::write(&mut bytes, &plate).unwrap();
    let mut reader = Cursor::new(&bytes);
    reader.set_position(32);
    let index = StripIndex::open(&mut reader, (width, height)).unwrap();
    let region = (100, 253, 18, 20);
    let window = index
        .read_region(&mut reader, region, 18 * 20, None)
        .unwrap();
    for y in 0..20 {
        let start = (253 + y) * width + 100;
        assert_eq!(
            &window.rgb[y * 18..(y + 1) * 18],
            &plate.rgb[start..start + 18]
        );
    }
    assert!(index
        .read_region(&mut reader, region, 17 * 20, None)
        .is_err());
    assert!(index
        .read_region(&mut reader, (width, 0, 1, 1), 1, None)
        .is_err());
    assert!(index
        .read_region(&mut reader, region, 18 * 20, Some(&AtomicBool::new(true)))
        .is_err());
    let mut truncated = Cursor::new(&bytes[..bytes.len() - 1]);
    truncated.set_position(32);
    assert!(StripIndex::open(&mut truncated, (width, height)).is_err());
    // Region decoding rejects corruption in the requested strip.
    let mut corrupt = bytes.clone();
    corrupt[index.offsets[0] as usize + 9] ^= 128;
    let mut reader = Cursor::new(corrupt);
    assert!(index
        .read_region(&mut reader, (0, 0, 1, 1), 1, None)
        .is_err());
}

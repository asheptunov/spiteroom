//! Lossless camera RGB. Independent row strips bound allocation even for corrupt data.
use crate::AiPlate;
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
const PIXELS: usize = 262144;
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid denoise cache entry")
}

pub fn write(out: &mut impl Write, plate: &AiPlate) -> io::Result<()> {
    for strip in plate.rgb.chunks(PIXELS) {
        let n = strip.len() * 3;
        let mut bytes = vec![0u8; n * 2];
        let mut last = [0u16; 3];
        for (p, pixel) in strip.iter().enumerate() {
            for c in 0..3 {
                let d = pixel[c].wrapping_sub(last[c]);
                last[c] = pixel[c];
                let code = (d << 1) ^ ((d as i16 >> 15) as u16);
                let i = p * 3 + c;
                [bytes[i], bytes[n + i]] = code.to_le_bytes();
            }
        }
        let mut compressor = ZlibEncoder::new(Vec::new(), Compression::fast());
        compressor.write_all(&bytes)?;
        let data = compressor.finish()?;
        out.write_all(&(data.len() as u32).to_le_bytes())?;
        out.write_all(&data)?;
    }
    Ok(())
}

fn compressed_length(reader: &mut impl Read, len: usize) -> io::Result<usize> {
    let mut word = [0; 4];
    reader.read_exact(&mut word)?;
    let compressed = u32::from_le_bytes(word) as usize;
    if compressed == 0 || compressed > len * 6 + 65536 {
        return Err(invalid());
    }
    Ok(compressed)
}

fn decode_strip(
    reader: &mut impl Read,
    len: usize,
    mut pixel: impl FnMut(usize, [u16; 3]),
) -> io::Result<()> {
    let n = len * 3;
    let compressed = compressed_length(reader, len)?;
    let mut data = vec![0; compressed];
    reader.read_exact(&mut data)?;
    let mut bytes = vec![0; n * 2];
    let mut decoder = ZlibDecoder::new(data.as_slice());
    decoder.read_exact(&mut bytes)?;
    if decoder.read(&mut [0])? != 0 || decoder.total_in() != compressed as u64 {
        return Err(invalid());
    }
    let mut last = [0u16; 3];
    for p in 0..len {
        for (c, v) in last.iter_mut().enumerate() {
            let i = p * 3 + c;
            let code = u16::from_le_bytes([bytes[i], bytes[n + i]]);
            let d = (code >> 1) ^ 0u16.wrapping_sub(code & 1);
            *v = v.wrapping_add(d);
        }
        pixel(p, last);
    }
    Ok(())
}

#[path = "denoise_codec_index.rs"]
mod index;
pub use index::StripIndex;

/// Decode independently compressed strips with fixed scratch, including format validation.
fn visit(
    reader: &mut impl Read,
    (w, h): (usize, usize),
    cancel: Option<&AtomicBool>,
    mut pixel: impl FnMut(usize, [u16; 3]),
) -> io::Result<()> {
    let count = w
        .checked_mul(h)
        .filter(|n| (1..=128_000_000).contains(n))
        .ok_or_else(invalid)?;
    let mut offset = 0;
    while offset < count {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Denoise read cancelled",
            ));
        }
        let len = (count - offset).min(PIXELS);
        decode_strip(reader, len, |p, value| pixel(offset + p, value))?;
        offset += len;
    }
    if reader.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    Ok(())
}

/// Validate every strip without retaining decoded pixels.
pub fn validate(
    reader: &mut impl Read,
    size: (usize, usize),
    cancel: Option<&AtomicBool>,
) -> io::Result<()> {
    visit(reader, size, cancel, |_, _| {})
}

pub fn read(reader: &mut impl Read, size: (usize, usize)) -> io::Result<AiPlate> {
    read_reduced(reader, size, 1, 128_000_000, None)
}

/// Average complete sensor blocks, exactly like the desktop AI proxy. Retain
/// only the bounded result, one output row's sums, and codec strip scratch.
pub fn read_reduced(
    reader: &mut impl Read,
    (w, h): (usize, usize),
    scale: usize,
    max_pixels: usize,
    cancel: Option<&AtomicBool>,
) -> io::Result<AiPlate> {
    if scale == 0
        || w.checked_mul(h)
            .is_none_or(|n| !(1..=128_000_000).contains(&n))
    {
        return Err(invalid());
    }
    let (width, height) = (w / scale, h / scale);
    let pixels = width
        .checked_mul(height)
        .filter(|n| (1..=max_pixels).contains(n))
        .ok_or_else(invalid)?;
    let mut rgb = Vec::with_capacity(pixels);
    if scale == 1 {
        visit(reader, (w, h), cancel, |_, p| rgb.push(p))?;
    } else {
        let mut sums = vec![[0u64; 3]; width];
        let count = (scale as u64).pow(2);
        visit(reader, (w, h), cancel, |i, p| {
            let (x, y) = (i % w, i / w);
            if y >= height * scale {
                return;
            }
            if x < width * scale {
                for (sum, value) in sums[x / scale].iter_mut().zip(p) {
                    *sum += u64::from(value);
                }
            }
            if x + 1 == w && (y + 1).is_multiple_of(scale) {
                for sum in &mut sums {
                    rgb.push(sum.map(|value| ((value + count / 2) / count) as u16));
                    *sum = [0; 3];
                }
            }
        })?;
    }
    AiPlate::new(width, height, rgb).ok_or_else(invalid)
}

#[test]
fn denoise_codec_round_trips_wrapping_differences_and_rejects_broken_strips() {
    let n = PIXELS + 7;
    let original = AiPlate::new(
        n,
        1,
        (0..n)
            .map(|i| {
                [
                    i as u16,
                    if i % 2 == 0 { 65535 } else { 0 },
                    (i * 173) as u16,
                ]
            })
            .collect(),
    )
    .unwrap();
    let mut buf = vec![];
    write(&mut buf, &original).unwrap();
    assert_eq!(read(&mut buf.as_slice(), (n, 1)).unwrap().rgb, original.rgb);
    assert!(read(&mut &buf[..buf.len() - 5], (n, 1)).is_err());
    buf[9] ^= 128;
    assert!(read(&mut buf.as_slice(), (n, 1)).is_err());
    assert!(read(&mut &[255; 4][..], (2, 2)).is_err());
    assert!(read(&mut &[][..], (usize::MAX, 2)).is_err());
}

#[test]
fn reduced_reader_rounds_complete_blocks_across_strips_and_bounds_output() {
    let (w, h) = (1025, 259);
    let plate = AiPlate::new(
        w,
        h,
        (0..w * h)
            .map(|i| [(i % 65536) as u16, (i % 1025) as u16, 65535])
            .collect(),
    )
    .unwrap();
    let mut data = Vec::new();
    write(&mut data, &plate).unwrap();
    let (width, height) = (w / 3, h / 3);
    let result = read_reduced(&mut data.as_slice(), (w, h), 3, width * height, None).unwrap();
    assert_eq!((result.width, result.height), (width, height));
    for y in 0..height {
        for x in 0..width {
            let mut sums = [0u32; 3];
            for j in 0..3 {
                for k in 0..3 {
                    let pixel = plate.rgb[(y * 3 + j) * w + x * 3 + k];
                    for (sum, channel) in sums.iter_mut().zip(pixel) {
                        *sum += u32::from(channel);
                    }
                }
            }
            assert_eq!(
                result.rgb[y * width + x],
                sums.map(|v| ((v + 4) / 9) as u16)
            );
        }
    }
    assert!(read_reduced(&mut data.as_slice(), (w, h), 3, width * height - 1, None).is_err());
    assert!(read_reduced(
        &mut &data[..data.len() - 1],
        (w, h),
        3,
        width * height,
        None
    )
    .is_err());
    assert!(read_reduced(
        &mut data.as_slice(),
        (w, h),
        3,
        width * height,
        Some(&AtomicBool::new(true))
    )
    .is_err());
}

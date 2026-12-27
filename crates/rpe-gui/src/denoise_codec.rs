//! Lossless camera RGB. Independent row strips bound allocation even for corrupt data.
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use rpe_core::AiPlate;
use std::io::{self, Read, Write};
const PIXELS: usize = 262144;
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid denoise cache entry")
}

pub(super) fn write(out: &mut impl Write, plate: &AiPlate) -> io::Result<()> {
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

pub(super) fn read(reader: &mut impl Read, (w, h): (usize, usize)) -> io::Result<AiPlate> {
    let count = w
        .checked_mul(h)
        .filter(|n| (1..=128_000_000).contains(n))
        .ok_or_else(invalid)?;
    let mut rgb = Vec::with_capacity(count);
    while rgb.len() < count {
        let len = (count - rgb.len()).min(PIXELS);
        let n = len * 3;
        let mut word = [0u8; 4];
        reader.read_exact(&mut word)?;
        let compressed = u32::from_le_bytes(word) as usize;
        if compressed > n * 2 + 65536 {
            return Err(invalid());
        }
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
            rgb.push(last);
        }
    }
    if reader.read(&mut [0])? != 0 {
        return Err(invalid());
    }
    AiPlate::new(w, h, rgb).ok_or_else(invalid)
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

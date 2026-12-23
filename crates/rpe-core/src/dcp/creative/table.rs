//! A version-one DNG look table is a fixed-strength HSV map.
use super::{invalid, HsvTable, Result};
use crate::dcp::{cell_count, Encoding, MAX_CELLS};
use flate2::{Decompress, FlushDecompress, Status};
use rawler::rawsource::RawSource;

// Type, version, three dimensions, 12 bytes per cell and an encoding word.
const OVERHEAD: usize = 24;
const MAX_INFLATED: usize = OVERHEAD + MAX_CELLS * 12;

fn unpack(text: &str) -> Result<Vec<u8>> {
    const DIGITS: &[u8; 85] =
        b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?`'|()[]{}@%$#";
    let mut index = [u8::MAX; 256];
    for (i, &byte) in DIGITS.iter().enumerate() {
        index[byte as usize] = i as u8;
    }
    let mut packed = Vec::with_capacity(text.len().div_ceil(5) * 4);
    for digits in text.as_bytes().chunks(5) {
        let mut word = 0u32;
        for &byte in digits.iter().rev() {
            let digit = index[byte as usize];
            if digit == u8::MAX {
                return Err(invalid("invalid radix-85 digit"));
            }
            word = word
                .checked_mul(85)
                .and_then(|v| v.checked_add(digit as u32))
                .ok_or_else(|| invalid("radix-85 overflow"))?;
        }
        // Four little-endian bytes per five digits. Short tails must
        // encode exactly the remaining bytes, without discarded high bits.
        let n = digits.len() - 1;
        if n == 0 || (n < 4 && word >> (8 * n) != 0) {
            return Err(invalid("invalid radix-85 tail"));
        }
        packed.extend_from_slice(&word.to_le_bytes()[..n]);
    }
    Ok(packed)
}

fn inflate(bytes: &[u8]) -> Result<Vec<u8>> {
    let Some((size, stream)) = bytes.split_first_chunk::<4>() else {
        return Err(invalid("truncated look table"));
    };
    let size = u32::from_le_bytes(*size) as usize;
    if !(OVERHEAD..=MAX_INFLATED).contains(&size) {
        return Err(invalid("invalid look table size"));
    }
    // Leave room to consume the trailer and detect output beyond the declaration.
    let mut data = vec![0; size + 1];
    let mut z = Decompress::new(true);
    let status = z
        .decompress(stream, &mut data, FlushDecompress::Finish)
        .map_err(|_| invalid("invalid compressed table"))?;
    if status != Status::StreamEnd
        || z.total_in() != stream.len() as u64
        || z.total_out() != size as u64
    {
        return Err(invalid("incomplete or trailing table data"));
    }
    data.truncate(size);
    Ok(data)
}

pub(super) fn parse(text: &str, id: &str) -> Result<HsvTable> {
    let data = inflate(&unpack(text)?)?;
    // This is the format's interoperability fingerprint, not a storage ID.
    let source = RawSource::new_from_shared_vec(data.into());
    if !format!("{:x}", source.digest()).eq_ignore_ascii_case(id) {
        return Err(invalid("look table fingerprint mismatch"));
    }
    let data = source.buf();
    let word = |offset: usize| u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    if word(0) != 0 || word(4) != 1 {
        return Err(invalid("unsupported table type or version"));
    }
    let dimensions = [word(8), word(12), word(16)];
    let count = cell_count(dimensions)?;
    if data.len() != OVERHEAD + count * 12 {
        return Err(invalid("look table cell count mismatch"));
    }
    let encoding = match word(data.len() - 4) {
        0 => Encoding::Linear,
        1 => Encoding::Srgb,
        _ => return Err(invalid("unsupported table encoding")),
    };
    let cells = (0..count)
        .map(|i| std::array::from_fn(|j| f32::from_bits(word(20 + i * 12 + j * 4))))
        .collect();
    let table = HsvTable {
        dimensions,
        cells,
        encoding,
    };
    table.validate()?;
    if table.cells.iter().any(|[h, _, _]| h.abs() > 180.) {
        return Err(invalid("out-of-range hue shift"));
    }
    Ok(table)
}

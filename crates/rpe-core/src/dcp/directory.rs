//! Standalone profiles have one TIFF-like directory with magic 0x4352.
//! Borrow field data and validate lengths before allocating any arrays. Never
//! follow subdirectories or try to decode the profile as an image.
use std::collections::BTreeMap;

use super::{invalid, Result, Tag};

#[derive(Clone, Copy)]
enum Order {
    Little,
    Big,
}

impl Order {
    fn short(self, b: &[u8]) -> u16 {
        let pair = [b[0], b[1]];
        match self {
            Self::Little => u16::from_le_bytes(pair),
            Self::Big => u16::from_be_bytes(pair),
        }
    }

    fn long(self, b: &[u8]) -> u32 {
        let quad = [b[0], b[1], b[2], b[3]];
        match self {
            Self::Little => u32::from_le_bytes(quad),
            Self::Big => u32::from_be_bytes(quad),
        }
    }
}

pub(super) struct Directory<'a> {
    entries: BTreeMap<u16, Field<'a>>,
}

impl<'a> Directory<'a> {
    pub(super) fn parse(bytes: &'a [u8]) -> Result<Self> {
        if bytes.len() > super::MAX_BYTES {
            return Err(invalid("profile exceeds 16 MiB"));
        }
        let header = bytes.get(..8).ok_or_else(|| invalid("short header"))?;
        let order = match &header[..4] {
            b"IIRC" => Order::Little,
            b"MMCR" => Order::Big,
            _ => return Err(invalid("expected standalone camera profile")),
        };
        let start = order.long(&header[4..]) as usize;
        if !(8..bytes.len()).contains(&start) {
            return Err(invalid("invalid directory offset"));
        }
        let dir = &bytes[start..];
        let count = order.short(dir.get(..2).ok_or_else(|| invalid("short directory"))?) as usize;
        let end = 2 + count * 12;
        if count > 512 || dir.len() < end + 4 || order.long(&dir[end..]) != 0 {
            return Err(invalid("excessive, truncated or chained directory"));
        }
        let mut entries = BTreeMap::new();
        for entry in dir[2..end].chunks_exact(12) {
            let tag = order.short(entry);
            let ty = order.short(&entry[2..]);
            let count = order.long(&entry[4..]) as usize;
            let width = match ty {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => return Err(invalid("unknown field type")),
            };
            let len = count
                .checked_mul(width)
                .ok_or_else(|| invalid("size overflow"))?;
            let data = if len <= 4 {
                &entry[8..8 + len]
            } else {
                let offset = order.long(&entry[8..]) as usize;
                let limit = offset
                    .checked_add(len)
                    .ok_or_else(|| invalid("offset overflow"))?;
                if offset < 8 || (offset < start + end + 4 && limit > start) {
                    return Err(invalid("field overlaps header or directory"));
                }
                bytes
                    .get(offset..limit)
                    .ok_or_else(|| invalid("truncated field"))?
            };
            if entries.insert(tag, Field { order, ty, data }).is_some() {
                return Err(invalid("duplicate tag"));
            }
        }
        Ok(Self { entries })
    }

    pub(super) fn has_gain_map(&self) -> bool {
        // DNG 1.7.1 pp. 71, 86–88. Only the newer tag belongs in a camera
        // profile. Decline either spelling without decoding a spatial table.
        const PROFILE_GAIN_TABLE_MAP_2: u16 = 52544;
        self.get(Tag::ProfileGainTableMap).is_some()
            || self.entries.contains_key(&PROFILE_GAIN_TABLE_MAP_2)
    }

    pub(super) fn requires_hdr(&self) -> Result<bool> {
        // DNG 1.7.1 pp. 94–95. Rawler does not yet name this optional tag.
        const PROFILE_DYNAMIC_RANGE: u16 = 52551;
        let Some(field) = self.entries.get(&PROFILE_DYNAMIC_RANGE) else {
            return Ok(false);
        };
        if field.ty != 7 || field.data.len() != 8 {
            return Err(invalid("invalid ProfileDynamicRange format"));
        }
        // This UNDEFINED payload is big-endian in practice (ExifTool).
        // The spec leaves that implicit. Version 1 distinguishes it from
        // writers using the byte order of the enclosing directory.
        let order = [Order::Big, field.order]
            .into_iter()
            .find(|order| order.short(field.data) == 1)
            .ok_or_else(|| invalid("unsupported ProfileDynamicRange version"))?;
        let range = order.short(&field.data[2..]);
        let hint = f32::from_bits(order.long(&field.data[4..]));
        // A nonpositive hint means unknown. Only the range field selects HDR.
        if range > 1 || !hint.is_finite() || (range == 0 && hint > 1.) {
            return Err(invalid("invalid ProfileDynamicRange values"));
        }
        Ok(range == 1)
    }

    pub(super) fn get(&self, tag: Tag) -> Option<&Field<'a>> {
        self.entries.get(&(tag as u16))
    }

    pub(super) fn require(&self, tag: Tag) -> Result<&Field<'a>> {
        self.get(tag)
            .ok_or_else(|| invalid(&format!("missing {tag:?}")))
    }

    pub(super) fn text(&self, tag: Tag) -> Result<Option<String>> {
        self.get(tag).map(Field::text).transpose()
    }

    pub(super) fn long(&self, tag: Tag) -> Result<Option<u32>> {
        self.get(tag)
            .map(|field| Ok(field.longs::<1>()?[0]))
            .transpose()
    }
}

pub(super) struct Field<'a> {
    order: Order,
    ty: u16,
    data: &'a [u8],
}

impl Field<'_> {
    fn text(&self) -> Result<String> {
        if !matches!(self.ty, 1 | 2) || self.data.len() > 4096 {
            return Err(invalid("invalid text field"));
        }
        let bytes = self
            .data
            .strip_suffix(&[0])
            .ok_or_else(|| invalid("unterminated text"))?;
        let value = std::str::from_utf8(bytes).map_err(|_| invalid("invalid UTF-8"))?;
        if value.contains('\0') {
            return Err(invalid("embedded NUL"));
        }
        Ok(value.to_owned())
    }

    pub(super) fn short(&self) -> Result<u16> {
        if self.ty != 3 || self.data.len() != 2 {
            return Err(invalid("expected one SHORT"));
        }
        Ok(self.order.short(self.data))
    }

    pub(super) fn longs<const N: usize>(&self) -> Result<[u32; N]> {
        if self.ty != 4 || self.data.len() != N * 4 {
            return Err(invalid("invalid LONG field"));
        }
        Ok(std::array::from_fn(|i| {
            self.order.long(&self.data[4 * i..])
        }))
    }

    pub(super) fn rationals<const N: usize>(&self) -> Result<[f32; N]> {
        if self.ty != 10 || self.data.len() != N * 8 {
            return Err(invalid("invalid SRATIONAL field"));
        }
        let mut result = [0.0; N];
        for (out, pair) in result.iter_mut().zip(self.data.chunks_exact(8)) {
            let n = self.order.long(pair) as i32;
            let d = self.order.long(&pair[4..]) as i32;
            if d == 0 {
                return Err(invalid("zero denominator"));
            }
            *out = n as f32 / d as f32;
        }
        Ok(result)
    }

    pub(super) fn floats<const N: usize>(
        &self,
        counts: std::ops::RangeInclusive<usize>,
    ) -> Result<Vec<[f32; N]>> {
        let stride = N * 4;
        if self.ty != 11
            || !self.data.len().is_multiple_of(stride)
            || !counts.contains(&(self.data.len() / stride))
        {
            return Err(invalid("invalid FLOAT array size or type"));
        }
        self.data
            .chunks_exact(stride)
            .map(|item| {
                let values =
                    std::array::from_fn(|i| f32::from_bits(self.order.long(&item[4 * i..])));
                if values.iter().all(|v| v.is_finite()) {
                    Ok(values)
                } else {
                    Err(invalid("non-finite FLOAT"))
                }
            })
            .collect()
    }
}

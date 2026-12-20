use crate::{Error, Intent};
use moxcms::{ColorProfile, DataColorSpace, ParsingOptions, ProfileClass};

/// Maximum complete ICC profile length. File readers should cap reads
/// before allocating their input buffer.
pub const MAX_PROFILE_BYTES: usize = 8 * 1024 * 1024;

/// Parsed color data. Callers retain the original bytes for embedding.
#[derive(Debug)]
pub struct Profile {
    pub(crate) inner: ColorProfile,
    lut: bool,
}

impl Profile {
    /// Parse one complete ICC profile. Table availability is checked for
    /// each requested direction and intent when building a transform.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let (data, lut) = transform_data(bytes)?;
        let inner = ColorProfile::new_from_slice_with_options(
            &data,
            ParsingOptions {
                max_profile_size: MAX_PROFILE_BYTES + 1,
                max_allowed_clut_size: 4 * 1024 * 1024,
                max_allowed_trc_size: 32_768,
            },
        )?;
        if !matches!(
            inner.profile_class,
            ProfileClass::DisplayDevice | ProfileClass::OutputDevice | ProfileClass::ColorSpace
        ) || inner.color_space != DataColorSpace::Rgb
            || !matches!(inner.pcs, DataColorSpace::Xyz | DataColorSpace::Lab)
        {
            return Err(Error::Unsupported);
        }
        if !lut {
            if inner.pcs != DataColorSpace::Xyz || !inner.is_matrix_shaper() {
                return Err(Error::Unsupported);
            }
            if inner.colorant_matrix().determinant().is_none() {
                return Err(Error::Malformed);
            }
        }
        Ok(Self { inner, lut })
    }

    pub(crate) fn require_display(&self) -> Result<(), Error> {
        if self.inner.profile_class == ProfileClass::OutputDevice {
            return Err(Error::WrongDisplayClass);
        }
        Ok(())
    }

    pub(crate) fn require_output(&self, intent: Intent) -> Result<(), Error> {
        if self.lut {
            match intent {
                Intent::RelativeColorimetric if self.inner.lut_b_to_a_colorimetric.is_none() => {
                    return Err(Error::MissingTable("B2A1"));
                }
                Intent::Perceptual if self.inner.lut_b_to_a_perceptual.is_none() => {
                    return Err(Error::MissingTable("B2A0"));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(crate) fn require_reverse(&self) -> Result<(), Error> {
        if self.lut && self.inner.lut_a_to_b_colorimetric.is_none() {
            return Err(Error::MissingTable("A2B1"));
        }
        Ok(())
    }
}

// Check the envelope before handing color tags to the CMS. Exclude text and
// unused metadata from this private directory copy so localized descriptions
// cannot expand the transform's memory footprint. Preserve shared tag bodies.
fn transform_data(bytes: &[u8]) -> Result<(Vec<u8>, bool), Error> {
    const HEADER: usize = 132;
    const MAX_TAGS: usize = 128;
    if bytes.len() > MAX_PROFILE_BYTES {
        return Err(Error::TooLarge);
    }
    let word = |at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    if bytes.len() < HEADER || word(0) != bytes.len() || &bytes[36..40] != b"acsp" {
        return Err(Error::Malformed);
    }
    let count = word(128);
    if count > MAX_TAGS || HEADER + count * 12 > bytes.len() {
        return Err(Error::Malformed);
    }
    let end = HEADER + count * 12;
    let mut data = bytes.to_vec();
    let mut seen = std::collections::BTreeSet::new();
    let mut lut = false;
    for index in (HEADER..end).step_by(12) {
        let id = &bytes[index..index + 4];
        let (start, size) = (word(index + 4), word(index + 8));
        if !seen.insert(id) || start < end || size < 8 || size > bytes.len().saturating_sub(start) {
            return Err(Error::Malformed);
        }
        match id {
            b"rXYZ" | b"gXYZ" | b"bXYZ" | b"rTRC" | b"gTRC" | b"bTRC" | b"wtpt" | b"bkpt"
            | b"chad" => {}
            b"A2B0" | b"A2B1" | b"B2A0" | b"B2A1" => {
                lut = true;
                if size < 48 {
                    return Err(Error::Malformed);
                }
                if bytes[start + 8..start + 10] != [3, 3] {
                    return Err(Error::Unsupported);
                }
                // The type must agree with the direction. Degenerate grids
                // cannot interpolate neighboring device colors.
                match &bytes[start..start + 4] {
                    b"mft1" | b"mft2" if bytes[start + 10] >= 2 => {}
                    b"mAB " | b"mBA " if bytes[start + 1] == id[0] => {
                        let offset = word(start + 24);
                        if offset != 0
                            && (offset > size - 20
                                || bytes[start + offset..start + offset + 3]
                                    .iter()
                                    .any(|&n| n < 2))
                        {
                            return Err(Error::Malformed);
                        }
                    }
                    _ => return Err(Error::Malformed),
                }
            }
            // A saturation-only profile cannot supply either requested intent.
            b"A2B2" | b"B2A2" => {
                lut = true;
                data[index..index + 4].fill(0);
            }
            _ if id.starts_with(b"D2B") || id.starts_with(b"B2D") => {
                return Err(Error::Unsupported)
            }
            _ => data[index..index + 4].fill(0),
        }
    }
    Ok((data, lut))
}

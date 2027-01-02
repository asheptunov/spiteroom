//! Optional denoise attachments travel with a catalog without changing its schema.
//! A source hash and exact reconstruction identify the lossless camera RGB result.
use rpe_core::{denoise_codec, AiPlate, DevelopSettings, ProcessVersion};
use std::{
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

const MAGIC: &[u8] = b"SRNRPORT1";

#[derive(Clone, Copy)]
pub struct Identity<'a> {
    pub source_hash: &'a str,
    pub frame: u32,
    pub lens: bool,
    pub detail: bool,
}

impl<'a> Identity<'a> {
    pub fn for_settings(source_hash: &'a str, frame: u32, settings: &DevelopSettings) -> Self {
        Self {
            source_hash,
            frame,
            lens: settings.process_version == ProcessVersion::V2 && settings.dng_lens_correction,
            detail: settings.ai_denoise.detailed_input(),
        }
    }

    fn tag(self) -> u8 {
        u8::from(self.lens) | (u8::from(self.detail) << 1)
    }

    fn valid(self) -> bool {
        self.source_hash.len() == 64 && self.source_hash.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

pub fn directory(catalog: &Path) -> Option<PathBuf> {
    let mut filename = catalog.file_name()?.to_os_string();
    filename.push(".denoise-results");
    Some(catalog.with_file_name(filename))
}

pub fn path(catalog: &Path, identity: Identity<'_>) -> Option<PathBuf> {
    identity.valid().then_some(())?;
    Some(directory(catalog)?.join(format!(
        "{}-{}-{}.srnr",
        identity.source_hash,
        identity.frame,
        identity.tag()
    )))
}

pub(crate) fn header(identity: Identity<'_>, (w, h): (usize, usize)) -> io::Result<Vec<u8>> {
    if !identity.valid()
        || w.checked_mul(h)
            .is_none_or(|n| !(1..=128_000_000).contains(&n))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid denoise attachment identity",
        ));
    }
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(identity.source_hash.as_bytes());
    bytes.extend_from_slice(&identity.frame.to_le_bytes());
    bytes.push(identity.tag());
    bytes.extend_from_slice(&(w as u32).to_le_bytes());
    bytes.extend_from_slice(&(h as u32).to_le_bytes());
    Ok(bytes)
}

/// Call only after verifying a desktop cache against the original and model.
pub fn write(out: &mut impl Write, identity: Identity<'_>, plate: &AiPlate) -> io::Result<()> {
    out.write_all(&header(identity, (plate.width, plate.height))?)?;
    denoise_codec::write(out, plate)
}

pub fn read(
    reader: &mut impl Read,
    identity: Identity<'_>,
    dimensions: (usize, usize),
    downsample: usize,
    max_pixels: usize,
    cancel: Option<&AtomicBool>,
) -> io::Result<AiPlate> {
    verify_header(reader, identity, dimensions)?;
    denoise_codec::read_reduced(reader, dimensions, downsample, max_pixels, cancel)
}

/// Validate portable identity and build a bounded seek index for native windows.
/// Callers keep the same file handle while using the returned index.
pub fn open_index(
    reader: &mut (impl Read + Seek),
    identity: Identity<'_>,
    dimensions: (usize, usize),
) -> io::Result<denoise_codec::StripIndex> {
    verify_header(reader, identity, dimensions)?;
    denoise_codec::StripIndex::open(reader, dimensions)
}

fn verify_header(
    reader: &mut impl Read,
    identity: Identity<'_>,
    dimensions: (usize, usize),
) -> io::Result<()> {
    let expected = header(identity, dimensions)?;
    let mut stored = vec![0; expected.len()];
    reader.read_exact(&mut stored)?;
    if stored != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Denoise attachment does not match original",
        ));
    }
    Ok(())
}

#[test]
fn rejects_mismatched_source_frame_lens_detail_and_dimensions() {
    let hash = "ab".repeat(32);
    let other_hash = "ac".repeat(32);
    let identity = Identity {
        source_hash: &hash,
        frame: 2,
        lens: false,
        detail: true,
    };
    let plate = AiPlate::new(3, 3, vec![[3, 5, 7]; 9]).unwrap();
    let mut data = vec![];
    write(&mut data, identity, &plate).unwrap();
    let load = |key, size| read(&mut data.as_slice(), key, size, 2, 1, None);
    assert_eq!(&*load(identity, (3, 3)).unwrap().rgb, &[[3, 5, 7]]);
    for changed in [
        Identity {
            source_hash: &other_hash,
            ..identity
        },
        Identity {
            frame: 1,
            ..identity
        },
        Identity {
            lens: true,
            ..identity
        },
        Identity {
            detail: false,
            ..identity
        },
    ] {
        assert!(load(changed, (3, 3)).is_err());
    }
    assert!(load(identity, (1, 9)).is_err());
    assert!(path(
        Path::new("test.rpedb"),
        Identity {
            source_hash: "../bad",
            ..identity
        }
    )
    .is_none());
}

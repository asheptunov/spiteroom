use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, Rgb, RgbImage};
use rpe_intake::{
    prepare_image, ColorHandling, ImageLimits, ImageMediaType, ImageSource, PrepareError,
    PreparedImage,
};

use crate::image_server::plain_image;

fn prepare(bytes: &[u8]) -> Result<PreparedImage, PrepareError> {
    prepare_image(ImageSource::File(bytes), &ImageLimits::BUILT_IN)
}

/// What the server would make of the result.
fn check(image: &PreparedImage, limits: &ImageLimits) {
    let (media, width, height) = plain_image(&image.bytes).expect("a plain image");
    assert_eq!(media, image.media_type.as_str());
    assert_eq!((width, height), (image.width, image.height));
    assert!(image.bytes.len() as u64 <= limits.max_bytes);
    assert!(width.max(height) <= limits.max_edge_pixels);
    assert!(u64::from(width) * u64::from(height) <= limits.max_pixels);
    assert_eq!(image.sha256.len(), 64);
}

fn noise(width: u32, height: u32) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..width * height)
        .flat_map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let [r, g, b, _] = state.to_le_bytes();
            [r, g, b, 255]
        })
        .collect()
}

fn png(image: &RgbImage, profile: Option<Vec<u8>>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = PngEncoder::new(&mut bytes);
    if let Some(profile) = profile {
        encoder.set_icc_profile(profile).unwrap();
    }
    encoder
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .unwrap();
    bytes
}

fn jpeg(image: &RgbImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 90)
        .encode_image(image)
        .unwrap();
    bytes
}

/// A JPEG segment.
fn segment(marker: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0xff, marker];
    out.extend(((data.len() + 2) as u16).to_be_bytes());
    out.extend(data);
    out
}

/// Exif with an orientation and a GPS position: latitude reference and a marker.
fn exif(orientation: u16) -> Vec<u8> {
    let entry = |tag: u16, kind: u16, count: u32, value: [u8; 4]| {
        let mut out = Vec::new();
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value);
        out
    };
    let mut tiff = b"II*\0".to_vec();
    tiff.extend(8_u32.to_le_bytes());
    tiff.extend(2_u16.to_le_bytes());
    let [low, high] = orientation.to_le_bytes();
    tiff.extend(entry(0x0112, 3, 1, [low, high, 0, 0]));
    tiff.extend(entry(0x8825, 4, 1, 38_u32.to_le_bytes()));
    tiff.extend(0_u32.to_le_bytes());
    tiff.extend(2_u16.to_le_bytes());
    tiff.extend(entry(1, 2, 2, *b"N\0\0\0"));
    tiff.extend(entry(0x001b, 7, 9, 68_u32.to_le_bytes()));
    tiff.extend(0_u32.to_le_bytes());
    tiff.extend(b"SECRETGPS");
    let mut data = b"Exif\0\0".to_vec();
    data.extend(tiff);
    data
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn location_camera_data_and_comments_are_gone_and_the_picture_is_upright() {
    // Left half red, right half blue, stored lying on its side.
    let source = RgbImage::from_fn(64, 32, |x, _| {
        Rgb(if x < 32 { [220, 0, 0] } else { [0, 0, 220] })
    });
    let mut file = jpeg(&source);
    let mut extra = segment(0xe1, &exif(6));
    extra.extend(segment(
        0xe1,
        b"http://ns.adobe.com/xap/1.0/\0<x>SECRETXMP</x>",
    ));
    extra.extend(segment(0xfe, b"SECRETCOMMENT"));
    file.splice(2..2, extra);
    assert!(contains(&file, b"SECRETGPS") && plain_image(&file).is_none());

    let prepared = prepare(&file).unwrap();

    check(&prepared, &ImageLimits::BUILT_IN);
    assert_eq!(prepared.media_type, ImageMediaType::Jpeg);
    for secret in [&b"SECRET"[..], b"Exif", b"xap"] {
        assert!(!contains(&prepared.bytes, secret));
    }
    assert_eq!((prepared.width, prepared.height), (32, 64));
    let upright = image::load_from_memory(&prepared.bytes).unwrap().to_rgb8();
    assert!(upright.get_pixel(16, 8)[0] > 180);
    assert!(upright.get_pixel(16, 56)[2] > 180);
}

#[test]
fn a_screenshot_stays_png_and_hidden_colors_are_not_sent() {
    let pixels = [200, 100, 50, 0].repeat(100);
    let prepared = prepare_image(
        ImageSource::Rgba {
            width: 10,
            height: 10,
            pixels: &pixels,
        },
        &ImageLimits::BUILT_IN,
    )
    .unwrap();
    check(&prepared, &ImageLimits::BUILT_IN);
    assert_eq!(prepared.media_type, ImageMediaType::Png);
    let decoded = image::load_from_memory(&prepared.bytes).unwrap().to_rgb8();
    assert!(decoded.pixels().all(|p| p.0 == [255, 255, 255]));

    let file = png(&RgbImage::from_pixel(10, 10, Rgb([1, 2, 3])), None);
    assert_eq!(prepare(&file).unwrap().media_type, ImageMediaType::Png);
}

#[test]
fn a_busy_picture_is_compressed_and_shrunk_until_it_fits() {
    let pixels = noise(1600, 1000);
    let source = ImageSource::Rgba {
        width: 1600,
        height: 1000,
        pixels: &pixels,
    };
    let prepared = prepare_image(source, &ImageLimits::BUILT_IN).unwrap();
    check(&prepared, &ImageLimits::BUILT_IN);
    assert_eq!(prepared.media_type, ImageMediaType::Jpeg);
    assert!((640..1600).contains(&prepared.width));

    let tiny = ImageLimits {
        max_bytes: 2_000,
        ..ImageLimits::BUILT_IN
    };
    assert_eq!(
        prepare_image(source, &tiny),
        Err(PrepareError::CannotShrink)
    );
}

#[test]
fn returned_size_limits_are_respected() {
    let limits = ImageLimits {
        max_edge_pixels: 100,
        max_pixels: 5_000,
        png: false,
        ..ImageLimits::BUILT_IN
    };
    let file = png(&RgbImage::from_pixel(400, 300, Rgb([9, 9, 9])), None);
    let prepared = prepare_image(ImageSource::File(&file), &limits).unwrap();
    check(&prepared, &limits);
    assert_eq!(prepared.media_type, ImageMediaType::Jpeg);

    let wide = png(&RgbImage::new(8_000, 40), None);
    let prepared = prepare(&wide).unwrap();
    check(&prepared, &ImageLimits::BUILT_IN);
    assert_eq!(prepared.width, 4_096);
}

#[test]
fn an_embedded_profile_is_converted_to_srgb_or_reported() {
    let color = Rgb([200, 40, 40]);
    let source = RgbImage::from_pixel(4, 4, color);
    let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();

    let prepared = prepare(&png(&source, Some(p3))).unwrap();
    check(&prepared, &ImageLimits::BUILT_IN);
    assert_eq!(prepared.color, ColorHandling::ConvertedToSrgb);
    let converted = image::load_from_memory(&prepared.bytes).unwrap().to_rgb8();
    assert!(converted.get_pixel(0, 0)[0] > color[0]);

    let prepared = prepare(&png(&source, Some(vec![7; 200]))).unwrap();
    check(&prepared, &ImageLimits::BUILT_IN);
    assert_eq!(prepared.color, ColorHandling::ProfileIgnored);
    assert_eq!(
        prepare(&png(&source, None)).unwrap().color,
        ColorHandling::AssumedSrgb
    );
}

/// A PNG that claims a size and holds next to nothing.
fn claiming(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = png(&RgbImage::new(1, 1), None);
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    let mut crc = u32::MAX;
    for byte in &bytes[12..29] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    bytes[29..33].copy_from_slice(&(!crc).to_be_bytes());
    bytes
}

#[test]
fn hostile_and_broken_input_is_an_error() {
    assert_eq!(prepare(&claiming(60_000, 2)), Err(PrepareError::TooLarge));
    assert_eq!(
        prepare(&claiming(20_000, 20_000)),
        Err(PrepareError::TooLarge)
    );
    assert_eq!(
        prepare(b"plain words, no picture"),
        Err(PrepareError::Unsupported)
    );
    assert_eq!(prepare(b""), Err(PrepareError::Unsupported));
    let whole = png(&RgbImage::from_pixel(32, 32, Rgb([5, 5, 5])), None);
    for broken in [&whole[..20], &whole[..whole.len() / 2], &claiming(0, 0)] {
        assert!(matches!(prepare(broken), Err(PrepareError::Unreadable(_))));
    }
    let mut reader = Cursor::new(Vec::new());
    std::io::Write::write_all(&mut reader, &[0xff, 0xd8, 0xff]).unwrap();
    assert!(prepare(reader.get_ref()).is_err());
    for (width, height, length) in [(0, 0, 0), (2, 2, 15), (u32::MAX, u32::MAX, 4)] {
        let pixels = vec![0; length];
        let source = ImageSource::Rgba {
            width,
            height,
            pixels: &pixels,
        };
        assert!(prepare_image(source, &ImageLimits::BUILT_IN).is_err());
    }
}

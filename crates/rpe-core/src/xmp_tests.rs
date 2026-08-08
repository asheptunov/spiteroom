use super::*;
use crate::develop::{ColorGrade, GradeWheel, Profile};

fn sample_settings() -> DevelopSettings {
    DevelopSettings {
        profile: Profile::Camera,
        white_balance: WhiteBalance::Custom {
            temperature: 5200.0,
            tint: 12.0,
        },
        exposure: 1.5,
        contrast: 25.0,
        highlights: -40.0,
        shadows: 30.0,
        whites: 10.0,
        blacks: -15.0,
        vibrance: 20.0,
        saturation: -5.0,
        dehaze: 8.0,
        color_grade: ColorGrade {
            shadows: GradeWheel {
                hue: 215.0,
                sat: 45.0,
                luma: -12.0,
            },
            midtones: GradeWheel {
                hue: 28.0,
                sat: 15.0,
                luma: 5.0,
            },
            highlights: GradeWheel {
                hue: 42.0,
                sat: 55.0,
                luma: 10.0,
            },
            global: GradeWheel {
                hue: 300.0,
                sat: 8.0,
                luma: -3.0,
            },
            blending: 65.0,
            balance: -20.0,
        },
        sharpen: Sharpen {
            amount: 55.0,
            radius: 1.2,
            detail: 30.0,
            masking: 15.0,
        },
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.6,
            height: 0.5,
            angle: -1.5,
        }),
        orientation: Some(Orientation::Rotate90),
        ..DevelopSettings::default()
    }
}

#[test]
fn round_trips_full_sidecar() {
    let original = XmpSidecar {
        rating: Some(4),
        label: Some("Red".to_string()),
        develop: sample_settings(),
    };
    let xmp = original.to_xmp();
    let parsed = XmpSidecar::from_xmp(&xmp).expect("parse");

    assert_eq!(parsed.rating, Some(4));
    assert_eq!(parsed.label.as_deref(), Some("Red"));

    let d = &parsed.develop;
    assert_eq!(
        d.white_balance,
        WhiteBalance::Custom {
            temperature: 5200.0,
            tint: 12.0
        }
    );
    assert!((d.exposure - 1.5).abs() < 1e-4);
    assert_eq!(d.contrast, 25.0);
    assert_eq!(d.highlights, -40.0);
    assert_eq!(d.shadows, 30.0);
    assert_eq!(d.whites, 10.0);
    assert_eq!(d.blacks, -15.0);
    assert_eq!(d.vibrance, 20.0);
    assert_eq!(d.saturation, -5.0);
    assert_eq!(d.dehaze, 8.0);
    assert_eq!(d.color_grade, original.develop.color_grade);
    assert_eq!(d.sharpen.amount, 55.0);
    assert!((d.sharpen.radius - 1.2).abs() < 1e-4);
    assert_eq!(d.sharpen.detail, 30.0);
    assert_eq!(d.sharpen.masking, 15.0);
    assert_eq!(d.orientation, Some(Orientation::Rotate90));

    let crop = d.crop.expect("crop present");
    assert!((crop.x - 0.1).abs() < 1e-5);
    assert!((crop.y - 0.2).abs() < 1e-5);
    assert!((crop.width - 0.6).abs() < 1e-5);
    assert!((crop.height - 0.5).abs() < 1e-5);
    assert!((crop.angle - -1.5).abs() < 1e-4);
}

#[test]
fn round_trips_as_shot_and_no_crop() {
    let original = XmpSidecar {
        rating: None,
        label: None,
        develop: DevelopSettings::default(),
    };
    let xmp = original.to_xmp();
    assert!(!xmp.contains("ColorGrade") && !xmp.contains("SplitToning"));
    let parsed = XmpSidecar::from_xmp(&xmp).expect("parse");
    assert_eq!(parsed, original);
    assert_eq!(parsed.develop.white_balance, WhiteBalance::AsShot);
    assert_eq!(parsed.develop.crop, None);
    assert_eq!(parsed.develop.orientation, None);
    assert_eq!(parsed.rating, None);
}

#[test]
fn reads_lightroom_attribute_form() {
    // Attribute form is what Lightroom writes by default.
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\
         <rdf:Description rdf:about=\"\" \
           xmlns:xmp=\"{NS_XMP}\" xmlns:crs=\"{NS_CRS}\" xmlns:tiff=\"{NS_TIFF}\" \
           xmp:Rating=\"5\" xmp:Label=\"Yellow\" \
           crs:WhiteBalance=\"Custom\" crs:Temperature=\"4800\" crs:Tint=\"-8\" \
           crs:Exposure2012=\"-0.75\" crs:Contrast2012=\"+15\" \
           crs:Highlights2012=\"-100\" crs:Shadows2012=\"+50\" \
           crs:SplitToningShadowHue=\"210\" crs:SplitToningShadowSaturation=\"35\" \
           crs:SplitToningHighlightHue=\"40\" crs:SplitToningHighlightSaturation=\"55\" \
           crs:SplitToningBalance=\"-15\" crs:ColorGradeMidtoneHue=\"25\" \
           crs:ColorGradeMidtoneSat=\"20\" crs:ColorGradeShadowLum=\"-10\" \
           crs:ColorGradeMidtoneLum=\"+5\" crs:ColorGradeHighlightLum=\"+12\" \
           crs:ColorGradeGlobalHue=\"300\" crs:ColorGradeGlobalSat=\"8\" \
           crs:ColorGradeGlobalLum=\"-3\" crs:ColorGradeBlending=\"70\" \
           crs:HasCrop=\"True\" crs:CropTop=\"0.0\" crs:CropLeft=\"0.0\" \
           crs:CropBottom=\"1.0\" crs:CropRight=\"0.5\" crs:CropAngle=\"0\" \
           tiff:Orientation=\"6\"/>\
         </rdf:RDF></x:xmpmeta>"
    );
    let s = XmpSidecar::from_xmp(&xmp).expect("parse");
    assert_eq!(s.rating, Some(5));
    assert_eq!(s.label.as_deref(), Some("Yellow"));
    assert_eq!(
        s.develop.white_balance,
        WhiteBalance::Custom {
            temperature: 4800.0,
            tint: -8.0
        }
    );
    assert!((s.develop.exposure - -0.75).abs() < 1e-4);
    assert_eq!(s.develop.contrast, 15.0);
    assert_eq!(s.develop.highlights, -100.0);
    assert_eq!(s.develop.shadows, 50.0);
    assert_eq!(
        s.develop.color_grade,
        ColorGrade {
            shadows: GradeWheel {
                hue: 210.0,
                sat: 35.0,
                luma: -10.0,
            },
            midtones: GradeWheel {
                hue: 25.0,
                sat: 20.0,
                luma: 5.0,
            },
            highlights: GradeWheel {
                hue: 40.0,
                sat: 55.0,
                luma: 12.0,
            },
            global: GradeWheel {
                hue: 300.0,
                sat: 8.0,
                luma: -3.0,
            },
            blending: 70.0,
            balance: -15.0,
        }
    );
    let crop = s.develop.crop.expect("crop");
    assert!((crop.width - 0.5).abs() < 1e-5);
    assert_eq!(s.develop.orientation, Some(Orientation::Rotate90));
}

#[test]
fn reads_lightroom_element_form() {
    // Some tools serialize crs properties as child elements instead.
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\
         <rdf:Description rdf:about=\"\" \
           xmlns:xmp=\"{NS_XMP}\" xmlns:crs=\"{NS_CRS}\">\
           <xmp:Rating>3</xmp:Rating>\
           <crs:Exposure2012>+2.00</crs:Exposure2012>\
           <crs:Vibrance>+40</crs:Vibrance>\
         </rdf:Description>\
         </rdf:RDF></x:xmpmeta>"
    );
    let s = XmpSidecar::from_xmp(&xmp).expect("parse");
    assert_eq!(s.rating, Some(3));
    assert!((s.develop.exposure - 2.0).abs() < 1e-4);
    assert_eq!(s.develop.vibrance, 40.0);
}

#[test]
fn foreign_sidecar_without_crs_yields_defaults() {
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
           <dc:creator>Someone</dc:creator>\
         </rdf:Description>\
         </rdf:RDF></x:xmpmeta>"
    );
    let s = XmpSidecar::from_xmp(&xmp).expect("parse");
    assert_eq!(s, XmpSidecar::default());
}

#[test]
fn rejects_flag_rating_clamped_to_zero() {
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"{NS_RDF}\">\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmp:Rating=\"-1\"/>\
         </rdf:RDF></x:xmpmeta>"
    );
    let s = XmpSidecar::from_xmp(&xmp).expect("parse");
    assert_eq!(s.rating, Some(0));
}

#[test]
fn label_is_xml_escaped() {
    let s = XmpSidecar {
        label: Some("A & B \"quoted\"".to_string()),
        ..Default::default()
    };
    let parsed = XmpSidecar::from_xmp(&s.to_xmp()).expect("parse");
    assert_eq!(parsed.label.as_deref(), Some("A & B \"quoted\""));
}

#[test]
fn malformed_xml_is_an_error() {
    assert!(matches!(
        XmpSidecar::from_xmp("<not-closed>"),
        Err(XmpError::Parse(_))
    ));
}

#[test]
fn sidecar_path_replaces_extension() {
    assert_eq!(
        sidecar_path(Path::new("/photos/IMG_0001.CR2")),
        PathBuf::from("/photos/IMG_0001.xmp")
    );
}

#[test]
fn writes_and_reads_a_file() {
    let dir = std::env::temp_dir().join(format!("rpe-xmp-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shot.xmp");
    let original = XmpSidecar {
        rating: Some(2),
        label: Some("Green".to_string()),
        develop: sample_settings(),
    };
    original.write(&path).expect("write");
    let read_back = XmpSidecar::read(&path).expect("read");
    assert_eq!(read_back.rating, Some(2));
    assert_eq!(read_back.label.as_deref(), Some("Green"));
    assert_eq!(read_back.develop.contrast, 25.0);
    std::fs::remove_dir_all(&dir).ok();
}

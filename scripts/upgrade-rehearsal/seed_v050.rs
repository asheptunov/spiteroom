//! Adds what the 0.5.0 `rpe` CLI cannot: a second Develop version with masks, a
//! snapshot, a hidden photo and saved Library state. `rehearsal.py baseline`
//! expects this built as an example of `rpe-catalog` inside a v0.5.0 checkout,
//! so every write goes through 0.5.0's own catalog code. Not built from `main`.

use rpe_catalog::{Catalog, DevelopAction, SnapshotSource};
use rpe_core::develop::{LocalAdjustments, Mask, MaskGeometry};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, masked, snapshot, hidden] = args.as_slice() else {
        return Err("usage: seed_v050 CATALOG MASKED_ID SNAPSHOT_ID HIDDEN_ID".into());
    };
    let catalog = Catalog::open(path)?;

    let asset = masked.parse()?;
    let version = catalog.create_develop_version(asset)?;
    catalog.rename_develop_version(asset, version.id, "Masked")?;
    let mask = |geometry, exposure, saturation| {
        let mut mask = Mask::from_geometry(geometry);
        mask.adjustments = LocalAdjustments {
            exposure,
            saturation,
            ..Default::default()
        };
        mask
    };
    let mut develop = version.develop;
    develop.exposure = 0.35;
    develop.masks = vec![
        mask(
            MaskGeometry::Linear {
                start: [0.5, 0.0],
                end: [0.5, 0.6],
            },
            -1.0,
            20.0,
        ),
        mask(
            MaskGeometry::Radial {
                center: [0.5, 0.6],
                radius: [0.25, 0.25],
                feather: 0.5,
                angle: 15.0,
            },
            0.8,
            -30.0,
        ),
    ];
    catalog.commit_develop(version.id, &develop, DevelopAction::ExternalUpdate)?;
    catalog.select_develop_version(asset, version.id)?;

    let primary = catalog.primary_version(snapshot.parse()?)?;
    catalog.create_snapshot(primary.id, SnapshotSource::Current, "Before upgrade")?;
    catalog.hide_assets(&[hidden.parse()?])?;
    rpe_catalog::management::save_library_state(
        &catalog,
        &format!(r#"{{"browse":{{}},"selection":[{asset}],"active":{asset}}}"#),
    )?;
    Ok(())
}

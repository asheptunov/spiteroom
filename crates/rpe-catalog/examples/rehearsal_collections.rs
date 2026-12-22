//! Adds collections to an upgraded catalog for
//! `scripts/upgrade-rehearsal/rehearsal.py rehearse`. The `rpe` CLI has no
//! collection command, so this goes through the same calls the app makes.

use rpe_catalog::collections;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: rehearsal_collections CATALOG ASSET_ID...")?;
    let ids = args.map(|id| id.parse()).collect::<Result<Vec<_>, _>>()?;
    let (catalog, _) = rpe_catalog::management::open_existing(path.as_ref())?;
    collections::create(&catalog, "After the upgrade", &ids)?;
    collections::create(&catalog, "Empty after the upgrade", &[])?;
    for (id, (name, members)) in collections::list(&catalog)?.groups {
        println!("{id}\t{name}\t{members:?}");
    }
    Ok(())
}

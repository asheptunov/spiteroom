use super::*;
pub(crate) fn organize(
    app: &mut RpeApp,
    root: std::path::PathBuf,
    files: Vec<(AssetId, std::path::PathBuf)>,
) {
    let kind = Kind::Move(app.status.clone());
    if let Err(e) = start(
        app,
        kind,
        Box::new(move |catalog, stop, events| {
            let result = rename::organize::move_into(catalog, &root, &files, &mut |p| {
                report(p, stop, events)
            });
            let _ = events.send(Event::Batch(result));
        }),
    ) {
        app.status = format!("Could not move photos. {e}");
    }
}

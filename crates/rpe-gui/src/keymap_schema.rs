//! Defaults migration for saved keymaps.

/// Schema number written into every saved config, and the highest one this
/// build understands. **Bump it whenever a default binding is added on a key
/// that was previously free**, and list the new ids in [`BINDINGS_SINCE`].
///
/// A file's schema tells load which defaults the user has actually seen, so a
/// default shipped after they saved can yield to their own binding instead of
/// invalidating the whole file (#420).
pub(super) const CONFIG_SCHEMA: u32 = 7;

/// Key binding ids that were given a *default key* after a given schema,
/// newest first. A file at schema `n` has never shown the user any id listed
/// under a schema `> n`, so those defaults can yield to what it already binds.
///
/// Only ids added after schema 1 appear here; everything else predates the
/// marker and counts as seen by every file. Ids that ship unbound never
/// contend for a key, so they do not belong here — `develop.label-purple` and
/// `develop.label-none` arrived with these but have no default.
pub(super) const BINDINGS_SINCE: &[(u32, &[&str])] = &[
    (7, &["develop.brush-smaller", "develop.brush-larger"]),
    (6, &["app.back", "app.forward"]),
    (5, &["develop.finish-mask"]),
    (4, &["app.copy-edits", "app.paste-edits"]),
    (
        3,
        &[
            "app.interface-larger",
            "app.interface-larger-alt",
            "app.interface-smaller",
        ],
    ),
    (
        2,
        &[
            "develop.label-red",
            "develop.label-yellow",
            "develop.label-green",
            "develop.label-blue",
        ],
    ),
];

pub(super) const SCHEMA_KEY: &str = "schema";

//! Many small changes as one save.
//!
//! Every statement outside a transaction waits for the disk on its own. Rating
//! 10,000 photos that way took 26 seconds (#529).

use crate::{AssetId, Catalog, Result};

/// Start a batch. Nothing is durable until [`commit`]. Calls that open their own
/// transaction, such as [`Catalog::commit_develop`], fail inside one.
pub fn begin(catalog: &Catalog) -> Result<()> {
    Ok(catalog.conn.execute_batch("BEGIN IMMEDIATE")?)
}

/// Save the batch. On an error none of it is kept, so the caller must reload.
pub fn commit(catalog: &Catalog) -> Result<()> {
    let saved = catalog.conn.execute_batch("COMMIT");
    if saved.is_err() && !catalog.conn.is_autocommit() {
        // A failed COMMIT can leave the transaction open. SQLite has already
        // closed it after errors such as a full disk.
        let _ = catalog.conn.execute_batch("ROLLBACK");
    }
    Ok(saved?)
}

/// Change one tag across several selected photos as one catalog transaction.
pub fn tags(catalog: &Catalog, ids: &[AssetId], tag: &str, add: bool) -> Result<()> {
    let tx = catalog.conn.unchecked_transaction()?;
    for &id in ids {
        if add {
            catalog.add_tag(id, tag)?;
        } else {
            catalog.remove_tag(id, tag)?;
        }
    }
    tx.commit()?;
    Ok(())
}

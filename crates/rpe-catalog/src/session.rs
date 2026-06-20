//! Headless application/session state. This models the "stages of the
//! interface" (modules like Library and Develop) and the current selection,
//! entirely decoupled from any view. A GUI — or the CLI — drives this and reads
//! back state; it owns no rendering or widget concerns.

use rpe_core::DevelopSettings;

use crate::error::Result;
use crate::model::{Asset, AssetId};
use crate::store::Catalog;

/// The interface "modules" — analogous to Lightroom's Library/Develop. More
/// (Map, Print, Export…) can be added without touching the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Module {
    /// Browse, cull, organize the catalog.
    Library,
    /// Adjust develop settings for the active photo.
    Develop,
}

impl Default for Module {
    fn default() -> Self {
        Module::Library
    }
}

/// A working session over a catalog: which module is active, what's selected,
/// and which asset is the focus of single-image operations.
pub struct Session {
    pub catalog: Catalog,
    module: Module,
    selection: Vec<AssetId>,
    active: Option<AssetId>,
}

impl Session {
    pub fn new(catalog: Catalog) -> Self {
        Session {
            catalog,
            module: Module::default(),
            selection: Vec::new(),
            active: None,
        }
    }

    pub fn module(&self) -> Module {
        self.module
    }

    /// Switch modules. Entering Develop with a selection but no active photo
    /// promotes the first selected asset to active.
    pub fn enter_module(&mut self, module: Module) {
        self.module = module;
        if module == Module::Develop && self.active.is_none() {
            self.active = self.selection.first().copied();
        }
    }

    pub fn selection(&self) -> &[AssetId] {
        &self.selection
    }

    /// Replace the current selection. The first item becomes active.
    pub fn select(&mut self, ids: impl IntoIterator<Item = AssetId>) {
        self.selection = ids.into_iter().collect();
        self.active = self.selection.first().copied();
    }

    pub fn active_id(&self) -> Option<AssetId> {
        self.active
    }

    pub fn set_active(&mut self, id: AssetId) {
        self.active = Some(id);
        if !self.selection.contains(&id) {
            self.selection = vec![id];
        }
    }

    /// Load the active asset from the catalog, if any.
    pub fn active_asset(&self) -> Result<Option<Asset>> {
        match self.active {
            Some(id) => self.catalog.get(id),
            None => Ok(None),
        }
    }

    /// Update develop settings for the active asset (Develop module action).
    pub fn update_active_develop(&self, settings: &DevelopSettings) -> Result<()> {
        if let Some(id) = self.active {
            self.catalog.update_develop(id, settings)?;
        }
        Ok(())
    }
}

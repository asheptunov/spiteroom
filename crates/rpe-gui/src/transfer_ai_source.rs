use crate::{Asset, AssetId, RpeApp};
use egui::Context;

#[derive(Clone, PartialEq, Eq)]
pub(in crate::transfer) struct Source {
    hash: String,
    frame: u32,
}

impl Source {
    pub(in crate::transfer) fn from_asset(asset: &Asset) -> Self {
        Self {
            hash: asset.content_hash.clone(),
            frame: asset.frame_index,
        }
    }

    pub(super) fn matches(&self, asset: &Asset) -> bool {
        !self.hash.is_empty() && self.hash == asset.content_hash && self.frame == asset.frame_index
    }
}

pub(in crate::transfer) fn remember_source(app: &RpeApp, ctx: &Context, id: AssetId) {
    let origin = app.asset(id).map(Source::from_asset);
    let key = super::super::draft().with("source");
    ctx.data_mut(|data| {
        data.remove::<Source>(key);
        if let Some(origin) = origin {
            data.insert_temp(key, origin);
        }
    });
}

pub(in crate::transfer) fn finish_source(data: &mut egui::util::IdTypeMap, commit: bool) {
    let draft = super::super::draft().with("source");
    let origin = data.get_temp::<Source>(draft);
    data.remove::<Source>(draft);
    if commit {
        let key = super::super::key().with("source");
        data.remove::<Source>(key);
        if let Some(origin) = origin {
            data.insert_temp(key, origin);
        }
    }
}

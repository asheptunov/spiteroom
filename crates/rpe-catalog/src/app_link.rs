//! How an agent asks the open app to show something.
//!
//! Each request is a file in the agent's folder, and so is its answer. A file
//! needs no open port, and works only for someone who can already write beside
//! the catalog.

use crate::{external::agent_folder, AssetId, DevelopVersionId};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// A request older than this was meant for an app that has since closed.
const STALE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Say what is showing and change nothing.
    State,
    Export {
        ids: Vec<AssetId>,
        folder: Option<PathBuf>,
        subfolder: Option<String>,
    },
    Open(AssetId),
    Next,
    Previous,
    Grid,
    ConfigureGrid(GridOptions),
    Select(Vec<AssetId>),
    /// Step through just these photos.
    Review(Vec<AssetId>),
    /// Move the grid by this many screens, up if negative. A number past the
    /// end stops there.
    Scroll(i32),
    /// Show or hide a panel by name.
    Panel {
        name: String,
        open: bool,
    },
    /// Run one of the app's own commands by name.
    Command(String),
    /// Display two versions of the same photo without selecting either edit.
    CompareVersions {
        id: AssetId,
        versions: [DevelopVersionId; 2],
        mode: Option<VersionComparisonMode>,
    },
    CloseVersionComparison,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionComparisonMode {
    Overlay,
    Wipe,
    Split,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionComparison {
    pub id: AssetId,
    pub versions: [DevelopVersionId; 2],
    pub mode: VersionComparisonMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportState {
    AwaitingApproval,
    Exporting,
    Finished,
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportReport {
    pub export_id: String,
    pub state: ExportState,
    pub exported: usize,
    pub failed: usize,
    pub files: Vec<PathBuf>,
    pub errors: Vec<String>,
}

/// Omitted sections retain the user's choices. An empty filter clears it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridOptions {
    pub filter: Option<GridFilter>,
    pub sort_by: Option<String>,
    pub order: Option<String>,
    pub group_by: Option<String>,
    pub group_order: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GridFilter {
    pub stars: Option<u8>,
    pub comparison: Option<String>,
    pub flag: Option<String>,
    pub label: Option<String>,
    pub tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridState {
    pub options: GridOptions,
    pub matching: usize,
    pub scope: String,
}

/// A description of the workspace without pixels or text from user inputs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<GridState>,
    pub view: String,
    pub new_ui: bool,
    pub tool: Option<String>,
    pub panels: Vec<String>,
    pub dialog: Option<String>,
    pub comparison: Option<String>,
    pub comparing_photos: Option<[AssetId; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparing_versions: Option<VersionComparison>,
    pub reviewing: bool,
}

/// What the app shows after a request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Showing {
    #[serde(default)]
    pub export: Option<ExportReport>,
    #[serde(default)]
    pub screen: Option<Screen>,
    /// The photo that fills the window. None in the grid.
    pub open: Option<AssetId>,
    pub selected: Vec<AssetId>,
    /// The photos the grid shows right now, in reading order.
    #[serde(default)]
    pub on_screen: Vec<AssetId>,
    /// Why the request wasn't carried out, or not fully.
    pub problem: Option<String>,
}

fn folder(catalog: &Path) -> PathBuf {
    agent_folder(catalog).join("app")
}

/// Appears complete or not at all, so a reader never sees half a file.
fn write(file: &Path, value: &impl Serialize) -> io::Result<()> {
    let draft = file.with_extension("tmp");
    std::fs::write(&draft, serde_json::to_vec(value)?)?;
    std::fs::rename(draft, file)
}

/// Ask the app that has `catalog` open. None if no app answers in time.
pub fn ask(catalog: &Path, request: &Request, wait: Duration) -> io::Result<Option<Showing>> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let folder = folder(catalog);
    std::fs::create_dir_all(&folder)?;
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let question = folder.join(format!("{}-{n}.ask", std::process::id()));
    let answer = question.with_extension("answer");
    // One left by an earlier process that had the same number.
    let _ = std::fs::remove_file(&answer);
    write(&question, request)?;
    let started = Instant::now();
    while started.elapsed() < wait {
        if let Ok(bytes) = std::fs::read(&answer) {
            let _ = std::fs::remove_file(&answer);
            return Ok(Some(serde_json::from_slice(&bytes)?));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_file(&question);
    Ok(None)
}

/// Take the requests that are waiting, each with where its answer goes.
pub fn take(catalog: &Path) -> Vec<(PathBuf, Request)> {
    let Ok(files) = std::fs::read_dir(folder(catalog)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for file in files.flatten() {
        let path = file.path();
        if path.extension().is_none_or(|e| e != "ask") {
            continue;
        }
        let age = file.metadata().and_then(|m| m.modified());
        let fresh = age.is_ok_and(|t| t.elapsed().unwrap_or_default() < STALE);
        let bytes = std::fs::read(&path);
        // Only the app that removes a request carries it out.
        if std::fs::remove_file(&path).is_err() || !fresh {
            continue;
        }
        if let Some(request) = bytes.ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            out.push((path.with_extension("answer"), request));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn answer(to: &Path, showing: &Showing) -> io::Result<()> {
    write(to, showing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_reaches_the_app_and_the_answer_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = dir.path().join("photos.rpedb");
        let app = {
            let catalog = catalog.clone();
            std::thread::spawn(move || loop {
                if let Some((to, request)) = take(&catalog).pop() {
                    assert_eq!(request, Request::Open(7));
                    let showing = Showing {
                        open: Some(7),
                        ..Default::default()
                    };
                    return answer(&to, &showing).unwrap();
                }
            })
        };
        let wait = Duration::from_secs(20);
        let got = ask(&catalog, &Request::Open(7), wait).unwrap().unwrap();
        assert_eq!(got.open, Some(7));
        app.join().unwrap();
        assert_eq!(std::fs::read_dir(folder(&catalog)).unwrap().count(), 0);
    }

    #[test]
    fn a_request_nobody_answers_is_withdrawn() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = dir.path().join("photos.rpedb");
        let none = ask(&catalog, &Request::Grid, Duration::from_millis(30)).unwrap();
        assert_eq!(none, None);
        assert!(take(&catalog).is_empty());
    }

    #[test]
    fn older_app_answers_have_no_screen_description() {
        let shown: Showing =
            serde_json::from_str(r#"{"open":null,"selected":[2],"on_screen":[2,1]}"#).unwrap();
        assert_eq!(shown.screen, None);
        assert_eq!(shown.on_screen, [2, 1]);
    }

    #[test]
    fn export_request_keeps_the_photo_order_and_destination() {
        let request = Request::Export {
            ids: vec![4, 2],
            folder: None,
            subfolder: Some("Prints".into()),
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["export"]["ids"], serde_json::json!([4, 2]));
        assert_eq!(serde_json::from_value::<Request>(value).unwrap(), request);
    }

    #[test]
    fn version_comparison_preserves_pair_order_and_mode() {
        let request = Request::CompareVersions {
            id: 3,
            versions: [8, 5],
            mode: Some(VersionComparisonMode::Split),
        };
        let encoded = serde_json::json!({
            "compare_versions": {"id": 3, "versions": [8, 5], "mode": "split"}
        });
        assert_eq!(serde_json::to_value(&request).unwrap(), encoded);
        assert_eq!(serde_json::from_value::<Request>(encoded).unwrap(), request);
        assert_eq!(
            serde_json::to_value(Request::CloseVersionComparison).unwrap(),
            serde_json::json!("close_version_comparison")
        );
        let old = Screen::default();
        let encoded = serde_json::to_value(&old).unwrap();
        assert!(encoded.get("comparing_versions").is_none());
        assert_eq!(serde_json::from_value::<Screen>(encoded).unwrap(), old);
    }

    #[test]
    fn grid_requests_distinguish_omitted_filters_from_clear() {
        for (input, filter) in [
            (r#"{"configure_grid":{"order":"asc"}}"#, None),
            (
                r#"{"configure_grid":{"order":"asc","filter":{}}}"#,
                Some(GridFilter::default()),
            ),
        ] {
            let request: Request = serde_json::from_str(input).unwrap();
            let expected = Request::ConfigureGrid(GridOptions {
                filter,
                order: Some("asc".into()),
                ..Default::default()
            });
            assert_eq!(request, expected);
            let encoded = serde_json::to_vec(&request).unwrap();
            assert_eq!(
                serde_json::from_slice::<Request>(&encoded).unwrap(),
                expected
            );
        }
    }
}

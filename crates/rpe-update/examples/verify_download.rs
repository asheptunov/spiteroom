//! Manual end-to-end check: verifies a real release asset against its real
//! `SHA256SUMS`, using only this crate's public API (`download_verified` +
//! `Sums::parse`). Exercises the same path a GUI update-download flow
//! (#183/#184) will drive, without any of this crate's own test fakes.
//!
//! The `raw-photo-editor` repo's releases are only reachable with GitHub
//! auth, so this serves real, already-downloaded release bytes from a local
//! directory over a throwaway HTTP server rather than hitting GitHub
//! directly — the download/verify logic under test doesn't care where the
//! bytes came from.
//!
//! ```text
//! gh release download v0.1.0 --repo asheptunov/raw-photo-editor \
//!     --dir /tmp/rpe-v0.1.0 --clobber
//! cargo run -p rpe-update --example verify_download -- \
//!     /tmp/rpe-v0.1.0 RawPhotoEditor-0.1.0-x64.msi
//! ```

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;

use rpe_update::{download_verified, ReleaseAsset, Sums};

fn main() {
    let mut args = std::env::args().skip(1);
    let release_dir = PathBuf::from(
        args.next()
            .expect("usage: verify_download <release-dir> <asset-name>"),
    );
    let asset_name = args
        .next()
        .expect("usage: verify_download <release-dir> <asset-name>");

    let sums_body = std::fs::read_to_string(release_dir.join("SHA256SUMS"))
        .expect("failed to read SHA256SUMS from release-dir");
    let sums = Sums::parse(&sums_body).expect("SHA256SUMS did not parse");

    let asset_bytes = std::fs::read(release_dir.join(&asset_name))
        .unwrap_or_else(|e| panic!("failed to read {asset_name} from release-dir: {e}"));
    let base_url = serve_dir(release_dir.clone());

    let asset = ReleaseAsset {
        name: asset_name.clone(),
        browser_download_url: format!("{base_url}/{asset_name}"),
        size: asset_bytes.len() as u64,
    };

    let dest_dir = std::env::temp_dir().join("rpe-update-verify-example");
    std::fs::create_dir_all(&dest_dir).expect("failed to create dest dir");

    println!(
        "downloading {asset_name} ({} bytes) from {base_url}",
        asset_bytes.len()
    );
    let agent = ureq::Agent::new_with_defaults();
    let path = download_verified(&agent, &asset, &sums, &dest_dir, |p| {
        print!("\r{} / {:?} bytes verified so far", p.downloaded, p.total);
        std::io::stdout().flush().ok();
    })
    .expect("download_verified failed");
    println!();

    println!(
        "SHA-256 verified OK against the real release's SHA256SUMS: {}",
        path.display()
    );
}

/// Serves every file in `dir` over a background thread, matching requests
/// by exact `/name` path. Returns the bound `http://127.0.0.1:<port>` base
/// URL. Good enough for this one-shot manual check; not a general server.
fn serve_dir(dir: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                continue;
            }
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let name = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .trim_start_matches('/');
            match std::fs::read(dir.join(name)) {
                Ok(body) => {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                }
                Err(_) => {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n"
                    );
                }
            }
            let _ = stream.flush();
        }
    });
    format!("http://127.0.0.1:{port}")
}

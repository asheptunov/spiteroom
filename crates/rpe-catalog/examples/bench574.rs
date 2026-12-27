use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::Instant;

use rpe_catalog::{rescan, Catalog, NewAsset};
use sha2::{Digest, Sha256};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (dir, count, mb) = (
        PathBuf::from(&args[1]),
        args[2].parse::<usize>().unwrap(),
        args[3].parse::<usize>().unwrap(),
    );
    let size = mb * 1024 * 1024;
    std::fs::create_dir_all(&dir).unwrap();
    let cat = Catalog::open(&dir.join("bench.rpedb")).unwrap();
    let metadata: rpe_core::ImageMetadata = serde_json::from_str(r#"{"make":"T","model":"C","lens":null,"iso":100,"shutter_speed":0.01,"aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25","orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB","cpp":1,"bits_per_sample":14,"white_level":16383,"black_levels":[512,512,512,512],"wb_coeffs":[2,1,1.7,1],"color_matrix":[[1,0,0],[0,1,0],[0,0,1]],"active_area":null,"crop_area":null,"gps":null,"copyright":null,"artist":null}"#).unwrap();
    let mut raw = vec![0u8; size + 4096];
    let at = raw.as_ptr().align_offset(4096);
    let buf = &mut raw[at..at + size];
    let mut x = 0x9E3779B97F4A7C15u64;
    for c in buf.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        c.copy_from_slice(&x.to_le_bytes()[..c.len()]);
    }
    let paths: Vec<PathBuf> = (0..count)
        .map(|i| dir.join(format!("DSC{i:05}.arw")))
        .collect();
    for (i, path) in paths.iter().enumerate() {
        buf[..8].copy_from_slice(&(i as u64).to_le_bytes());
        cat.insert_asset(&NewAsset {
            path: path.clone(),
            filename: format!("DSC{i:05}.arw"),
            content_hash: format!("{:x}", Sha256::digest(&buf[..])),
            file_size: size as u64,
            captured_at: None,
            metadata: metadata.clone(),
            develop: Default::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    }
    // Disconnected: everything is flagged missing.
    rescan(&cat).unwrap();
    // Reconnected, written past the page cache so the first read is from the drive.
    for (i, path) in paths.iter().enumerate() {
        buf[..8].copy_from_slice(&(i as u64).to_le_bytes());
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .custom_flags(0x2000_0000 | 0x8000_0000)
            .open(path)
            .unwrap()
            .write_all(buf)
            .unwrap();
    }
    std::io::stdout().flush().unwrap();
    let time = |label: &str| {
        let start = Instant::now();
        let report = rescan(&cat).unwrap();
        let s = start.elapsed().as_secs_f64();
        let gb = (count * size) as f64 / 1e9;
        println!("{label}: {count} x {mb} MiB = {gb:.1} GB, recovered {}, {s:.2} s, {:.2} ms/file, {:.2} s/GB", report.recovered.len(), s * 1000.0 / count as f64, s / gb);
    };
    time("cold");
    time("already recovered (no reads)");
    let ids: Vec<_> = cat.all_assets().unwrap().iter().map(|a| a.id).collect();
    for id in &ids {
        cat.set_missing(*id, true).unwrap();
    }
    time("cached");
    drop(cat);
    for path in &paths {
        std::fs::remove_file(path).unwrap();
    }
}

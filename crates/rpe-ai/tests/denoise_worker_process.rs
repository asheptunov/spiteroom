//! Process lifecycle tests; an installed optional runtime also exercises real native inference.
use rpe_ai::{denoise::Backend, denoise_process::Process};
use std::{
    io::{Read, Write},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
const VALUES: usize = 3 * 512 * 512;

fn fixture(mode: &str) {
    if mode == "load-hang" {
        std::thread::sleep(Duration::from_secs(10));
        return;
    }
    let mut out = std::io::stdout().lock();
    if mode == "bad-header" {
        out.write_all(b"WRONG001\0\0\0\0").unwrap();
        out.flush().unwrap();
        return;
    }
    out.write_all(b"RPEDN002\0\0\0\0").unwrap();
    out.flush().unwrap();
    let mut input = std::io::stdin().lock();
    let mut bytes = vec![0; VALUES * 4];
    while input.read_exact(&mut bytes).is_ok() {
        if mode == "crash" {
            std::process::exit(42);
        }
        if mode == "infer-hang" {
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
        if mode == "nonfinite" {
            bytes[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        }
        if mode == "reported-error" {
            let reason = b"accelerator allocation failed";
            out.write_all(b"RPEDN002").unwrap();
            out.write_all(&(reason.len() as u32).to_le_bytes()).unwrap();
            out.write_all(reason).unwrap();
            out.flush().unwrap();
            return;
        }
        out.write_all(b"RPEDN002\0\0\0\0").unwrap();
        out.write_all(&bytes).unwrap();
        out.flush().unwrap();
    }
    if mode == "save-cache" {
        std::thread::sleep(Duration::from_millis(75));
        std::fs::write(std::env::args_os().nth(3).unwrap(), b"saved").unwrap();
    } else if mode == "exit-hang" {
        std::thread::sleep(Duration::from_secs(10));
    }
}
fn command(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--fixture", mode]);
    // Cancelled or hung workers can be killed while writing a coverage profile.
    // One cut-off profile fails the whole report, so keep these out of its folder.
    command.env(
        "LLVM_PROFILE_FILE",
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("worker.profraw"),
    );
    command
}
fn token() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

// EOF is a normal worker shutdown: verify the real server completes its response
// and exits cleanly, independently of the parent's forced-termination recovery.
fn native_eof(models: &std::path::Path) {
    use std::process::Stdio;
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("--rpe-denoise-worker")
        .arg(rpe_ai::rtx_store::directory(models))
        .arg(rpe_ai::rtx_store::bundled_graph().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let writer = std::thread::spawn(move || input.write_all(&vec![0; VALUES * 4]));
    let monitor = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return status;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                return child.wait().unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes).unwrap();
    writer.join().unwrap().unwrap();
    assert!(
        monitor.join().unwrap().success(),
        "native EOF shutdown failed"
    );
    assert_eq!(bytes.len(), 24 + VALUES * 4);
    assert_eq!(&bytes[..24], b"RPEDN002\0\0\0\0RPEDN002\0\0\0\0");
    assert!(bytes[24..]
        .chunks_exact(4)
        .all(|b| f32::from_le_bytes(b.try_into().unwrap()).is_finite()));
}

fn native_runtime_if_installed() {
    let Some(dir) = std::env::var_os("RPE_DENOISE_MODELS_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    if !cfg!(windows)
        || !rpe_ai::rtx_store::present(dir)
        || !rpe_ai::rtx_store::bundled_graph().is_some_and(|p| p.is_file())
    {
        return;
    }
    #[cfg(windows)]
    if [rpe_ai::rtx_store::HOST, rpe_ai::rtx_store::PLUGIN]
        .iter()
        .all(|spec| rpe_ai::fetch::verify_model(spec, &rpe_ai::rtx_store::directory(dir)).is_ok())
    {
        let mut last = 0;
        rpe_ai::rtx_store::download(
            dir,
            |done, total| {
                assert!(done >= last && done <= total);
                last = done;
            },
            || false,
        )
        .unwrap();
        assert_eq!(
            last,
            rpe_ai::rtx_store::HOST.bytes + rpe_ai::rtx_store::PLUGIN.bytes
        );
    }
    let path = rpe_ai::denoise_store::verified(dir).unwrap();
    let mut model = rpe_ai::denoise::Model::load(&path, false).unwrap();
    assert_eq!(model.provider, "TensorRT RTX");
    let first = model.infer(vec![0.0; VALUES]).unwrap();
    assert!(first.iter().all(|v| v.is_finite()));
    let bright = model.infer(vec![0.7; VALUES]).unwrap();
    assert_ne!(first, bright);
    assert_eq!(first, model.infer(vec![0.0; VALUES]).unwrap());
    drop(model);
    native_eof(dir);
    println!(
        "PASS: installed native TensorRT worker, verified runtime, retained-session independence"
    );
}

fn main() {
    if let Some(result) = rpe_ai::denoise_worker::entry() {
        result.unwrap();
        return;
    }
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|s| s == "--fixture") {
        fixture(&args[2]);
        return;
    }
    native_runtime_if_installed();
    let tmp = tempfile::tempdir().unwrap();
    let marker = tmp.path().join("cache");
    let mut healthy = Process::spawn(command("save-cache").arg(&marker), token()).unwrap();
    healthy.infer(vec![0.; VALUES]).unwrap();
    drop(healthy);
    assert_eq!(std::fs::read(marker).unwrap(), b"saved");
    let hung = Process::spawn(&mut command("exit-hang"), token()).unwrap();
    let started = Instant::now();
    drop(hung);
    assert!(started.elapsed() < Duration::from_secs(3));
    let canceled = token();
    let hung = Process::spawn(&mut command("exit-hang"), canceled.clone()).unwrap();
    canceled.store(true, Ordering::Relaxed);
    let started = Instant::now();
    drop(hung);
    assert!(started.elapsed() < Duration::from_secs(1));
    let mut worker = Process::spawn(&mut command("identity"), token()).unwrap();
    for value in [0.1, 0.9, 0.1] {
        assert_eq!(
            worker.infer(vec![value; VALUES]).unwrap(),
            vec![value; VALUES]
        );
    }
    assert!(worker.infer(vec![0.; 3]).is_err());
    drop(worker);
    for mode in ["crash", "nonfinite"] {
        let mut worker = Process::spawn(&mut command(mode), token()).unwrap();
        assert!(worker.infer(vec![0.1; VALUES]).is_err());
    }
    let mut failed = Process::spawn(&mut command("reported-error"), token()).unwrap();
    assert!(failed
        .infer(vec![0.1; VALUES])
        .unwrap_err()
        .to_string()
        .contains("accelerator allocation failed"));
    drop(failed);
    assert!(Process::spawn(&mut command("bad-header"), token()).is_err());
    for mode in ["load-hang", "infer-hang"] {
        let cancel = token();
        if mode == "load-hang" {
            let signal = cancel.clone();
            let setter = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                signal.store(true, Ordering::Relaxed);
            });
            let started = Instant::now();
            assert!(Process::spawn(&mut command(mode), cancel).is_err());
            assert!(started.elapsed() < Duration::from_secs(3));
            setter.join().unwrap();
        } else {
            let mut worker = Process::spawn(&mut command(mode), cancel.clone()).unwrap();
            let setter = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Relaxed);
            });
            let started = Instant::now();
            assert!(worker.infer(vec![0.1; VALUES]).is_err());
            assert!(started.elapsed() < Duration::from_secs(3));
            setter.join().unwrap();
        }
    }
    // A fresh worker after a crash/cancel still accepts a new job.
    let mut recovered = Process::spawn(&mut command("identity"), token()).unwrap();
    assert_eq!(recovered.infer(vec![0.3; VALUES]).unwrap()[0], 0.3);
    println!("PASS: retained pipes, input validation, native exit, malformed handshake/output, cancellation, recovery");
}

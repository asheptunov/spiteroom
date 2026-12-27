//! A retained, console-free native worker with bounded requests and interruptible waits.
use crate::{
    denoise::Backend,
    denoise_worker::{read_status, VALUES},
    AiError,
};
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

enum Reply {
    Ready,
    Pixels(Vec<f32>),
    Failed(String),
}
pub struct Process {
    child: Child,
    requests: Option<SyncSender<Vec<f32>>>,
    replies: Receiver<Reply>,
    io: Option<JoinHandle<()>>,
    cancel: Arc<AtomicBool>,
    healthy: bool,
}
impl Process {
    /// The command's executable and arguments must already name the trusted application.
    pub fn spawn(command: &mut Command, cancel: Arc<AtomicBool>) -> Result<Self, AiError> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command.spawn().map_err(failure)?;
        let mut input = child.stdin.take().expect("piped stdin");
        let mut output = child.stdout.take().expect("piped stdout");
        let (requests, pending) = mpsc::sync_channel::<Vec<f32>>(1);
        let (respond, replies) = mpsc::channel();
        let io = thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                read_status(&mut output)?;
                respond.send(Reply::Ready).map_err(|e| e.to_string())?;
                let mut bytes = vec![0u8; VALUES * 4];
                while let Ok(values) = pending.recv() {
                    for (slot, value) in bytes.chunks_exact_mut(4).zip(values) {
                        slot.copy_from_slice(&value.to_le_bytes());
                    }
                    input
                        .write_all(&bytes)
                        .and_then(|_| input.flush())
                        .map_err(|e| e.to_string())?;
                    read_status(&mut output)?;
                    output
                        .read_exact(&mut bytes)
                        .map_err(|e| format!("worker stopped while processing a tile: {e}"))?;
                    let pixels: Vec<_> = bytes
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                        .collect();
                    if pixels.iter().any(|p| !p.is_finite()) {
                        return Err("nonfinite worker output".into());
                    }
                    respond
                        .send(Reply::Pixels(pixels))
                        .map_err(|e| e.to_string())?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                let _ = respond.send(Reply::Failed(error));
            }
        });
        let mut process = Self {
            child,
            requests: Some(requests),
            replies,
            io: Some(io),
            cancel,
            healthy: false,
        };
        match process.wait(Duration::from_secs(180))? {
            Reply::Ready => {
                process.healthy = true;
                Ok(process)
            }
            _ => Err(failure("unexpected native-worker startup reply")),
        }
    }
    pub fn set_cancel(&mut self, cancel: Arc<AtomicBool>) {
        self.cancel = cancel;
    }
    fn wait(&mut self, limit: Duration) -> Result<Reply, AiError> {
        let deadline = Instant::now() + limit;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                let _ = self.child.kill();
                return Err(failure("denoise canceled"));
            }
            match self.replies.recv_timeout(Duration::from_millis(50)) {
                Ok(Reply::Failed(error)) => {
                    let status = self.child.try_wait().ok().flatten();
                    return Err(failure(match status {
                        Some(status) => format!("{error} ({status})"),
                        None => error,
                    }));
                }
                Ok(reply) => return Ok(reply),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(failure("worker disconnected"))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                return Err(failure("worker timed out"));
            }
        }
    }
}
impl Backend for Process {
    fn infer(&mut self, input: Vec<f32>) -> Result<Vec<f32>, AiError> {
        if input.len() != VALUES || input.iter().any(|v| !v.is_finite()) {
            return Err(AiError::BadInput(
                "denoise requires finite 512×512 RGB".into(),
            ));
        }
        self.healthy = false;
        self.requests
            .as_ref()
            .expect("live request channel")
            .send(input)
            .map_err(failure)?;
        match self.wait(Duration::from_secs(30))? {
            Reply::Pixels(pixels) => {
                self.healthy = true;
                Ok(pixels)
            }
            _ => Err(failure("unexpected worker reply")),
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        // EOF releases the native session, which saves compiled GPU kernels
        // during destruction. Keep the exclusive GPU turn until the worker exits.
        self.requests.take();
        let deadline = Instant::now() + Duration::from_millis(1500);
        while self.healthy && !self.cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        // Cancellation, failed protocol or unresponsive native destructor.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(io) = self.io.take() {
            let _ = io.join();
        }
    }
}
fn failure(error: impl std::fmt::Display) -> AiError {
    AiError::Inference(format!("TensorRT RTX worker: {error}"))
}

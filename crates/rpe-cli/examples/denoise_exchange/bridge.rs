//! Fixed 512-pixel binary protocol for measuring the real engine tile loop.
use rpe_ai::{denoise::Backend, AiError};
use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
};
pub struct Bridge {
    child: Child,
    pub native: f64,
    pub exchange: f64,
}
impl Bridge {
    pub fn new(python: &str, script: &str, config: &str) -> anyhow::Result<(Self, f64)> {
        let started = std::time::Instant::now();
        let mut command = Command::new(python);
        command
            .args([script, config])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command.spawn()?;
        let mut bytes = [0u8; 8];
        if let Err(error) = child.stdout.as_mut().unwrap().read_exact(&mut bytes) {
            let status = child.wait()?;
            anyhow::bail!("bridge startup exited {status}: {error}");
        }
        Ok((
            Self {
                child,
                native: 0.0,
                exchange: 0.0,
            },
            started.elapsed().as_secs_f64(),
        ))
    }
}
impl Backend for Bridge {
    fn infer(&mut self, input: Vec<f32>) -> Result<Vec<f32>, AiError> {
        let started = std::time::Instant::now();
        let mut exchange = || -> std::io::Result<(f64, Vec<f32>)> {
            let bytes: Vec<u8> = input.iter().flat_map(|v| v.to_le_bytes()).collect();
            let sender = self.child.stdin.as_mut().unwrap();
            sender.write_all(&bytes)?;
            sender.flush()?;
            let receiver = self.child.stdout.as_mut().unwrap();
            let mut timing = [0u8; 8];
            receiver.read_exact(&mut timing)?;
            let mut bytes = vec![0u8; input.len() * 4];
            receiver.read_exact(&mut bytes)?;
            let values = bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect();
            Ok((f64::from_le_bytes(timing), values))
        };
        let (native, values) = exchange().map_err(|e| AiError::Inference(e.to_string()))?;
        self.native += native;
        self.exchange += started.elapsed().as_secs_f64();
        Ok(values)
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

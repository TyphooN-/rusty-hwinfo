//! Fixed commands only. No shell, inherited environment, or unbounded reads.
use rustix::fs::{OFlags, fcntl_setfl};
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn output(
    tool: &str,
    args: &[&str],
    input: Stdio,
    limit: usize,
    deadline: Instant,
) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = Command::new(tool)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(input)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let result = (|| {
        let mut pipe = child.stdout.take()?;
        fcntl_setfl(&pipe, OFlags::NONBLOCK).ok()?;
        let mut data = Vec::new();
        let mut buf = [0; 4096];
        while data.len() <= limit && Instant::now() < deadline {
            match pipe.read(&mut buf) {
                Ok(0) => {
                    if let Some(status) = child.try_wait().ok()? {
                        return status
                            .success()
                            .then(|| String::from_utf8_lossy(&data).into_owned());
                    }
                }
                Ok(n) => {
                    data.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                _ => return None,
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

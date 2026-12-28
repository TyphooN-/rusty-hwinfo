//! Optional, fixed read-only tools. No shell, PATH lookup or caller-supplied arguments.
use rustix::fs::{OFlags, fcntl_setfl};
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(super) enum Query {
    Firmware,
    Tsc,
    Nvidia,
    NvidiaPower,
}

impl Query {
    pub(super) fn output(self) -> Option<String> {
        let (tool, args, limit): (_, &[&str], _) = match self {
            Self::Firmware => (
                "/usr/bin/udevadm",
                &["info", "--query=property", "--path=/sys/class/dmi/id"],
                65_536,
            ),
            Self::Nvidia => (
                "/usr/bin/nvidia-smi",
                &[
                    "--query-gpu=pci.bus_id,name,power.draw,power.limit,temperature.gpu,utilization.gpu,utilization.memory,clocks.current.graphics,clocks.current.memory,fan.speed,memory.used,memory.total",
                    "--format=csv,noheader,nounits",
                ],
                65_536,
            ),
            Self::NvidiaPower => (
                "/usr/bin/nvidia-smi",
                &[
                    "--query-gpu=pci.bus_id,power.draw.instant,power.draw.average",
                    "--format=csv,noheader,nounits",
                ],
                65_536,
            ),
            Self::Tsc => (
                "/usr/bin/dmesg",
                &["--kernel", "--notime", "--color=never", "--nopager"],
                2 * 1024 * 1024,
            ),
        };
        let mut child = Command::new(tool)
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin")
            .env("LC_ALL", "C")
            .current_dir("/")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let result = (|| {
            let mut pipe = child.stdout.take()?;
            fcntl_setfl(&pipe, OFlags::NONBLOCK).ok()?;
            let deadline = Instant::now() + Duration::from_secs(2);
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
}

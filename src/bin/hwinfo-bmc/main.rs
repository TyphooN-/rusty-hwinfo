//! Explicit one-shot publisher, separate from the always-passive monitor.
#[path = "../../bmc_frame.rs"]
mod bmc_frame;
#[path = "../../bounded.rs"]
mod bounded;
mod readings;
#[cfg(test)]
mod tests;

use bmc_frame::{Frame, Protocol, identifier};
use readings::{ipmi, redfish};
use rustix::fs::{Mode, OFlags, open};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{ExitCode, Stdio};
use std::time::{Duration, Instant};

const HELP: &str = "hwinfo-bmc — publish one private BMC sensor snapshot
Usage: hwinfo-bmc local TARGET
       hwinfo-bmc ipmi TARGET HOST USER PASSWORD_FILE
       hwinfo-bmc redfish TARGET HOST CHASSIS NETRC_FILE
       hwinfo-bmc redfish-sensors TARGET HOST CHASSIS NETRC_FILE
TARGET is a short display alias. HOST is an explicit DNS name or IPv4 address.
Use a read-only account and a private, user-owned file (0600), never a password argument.
Local uses ipmitool open. Remote uses IPMI 2.0 LAN+ cipher 17 or verified HTTPS GET.
Redfish reads Thermal and Power; redfish-sensors reads the Sensors collection.
Only the latest target is retained. Rerun to refresh; samples expire after 120 seconds.";

// Let the transport read the already checked descriptor. The password never
// becomes an argument, environment value, diagnostic or field in the cache.
fn private_input(path: &str) -> Option<Stdio> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(open(path, flags, Mode::empty()).ok()?);
    let m = file.metadata().ok()?;
    if !m.is_file()
        || m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o7777 != 0o600
        || !(1..=4096).contains(&m.len())
    {
        return None;
    }
    Some(Stdio::from(file))
}

fn host_name(host: &str) -> bool {
    host.len() <= 253
        && host
            .split('.')
            .all(|s| identifier(s, 63) && !s.ends_with('-') && !s.contains('_'))
}

fn get(host: &str, path: &str, netrc: &str, deadline: Instant) -> Option<Value> {
    let url = format!("https://{host}{path}");
    let result = bounded::output(
        "/usr/bin/curl",
        &[
            "-q",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--noproxy",
            "*",
            "--netrc-file",
            "/dev/stdin",
            "--connect-timeout",
            "3",
            "--max-time",
            "8",
            "--max-filesize",
            "1048576",
            "--write-out",
            "\n%{http_code}",
            "--url",
            &url,
        ],
        private_input(netrc)?,
        1_048_580,
        deadline,
    )?;
    let (body, status) = result.rsplit_once('\n')?;
    match status {
        "200" => serde_json::from_str::<Value>(body)
            .ok()
            .filter(Value::is_object),
        // Some older chassis implement only one of Thermal and Power.
        "404" if path.ends_with("/Thermal") || path.ends_with("/Power") => Some(Value::Null),
        _ => None,
    }
}

fn sample(args: &[String]) -> Option<Frame> {
    let [mode, target, rest @ ..] = args else {
        return None;
    };
    if !identifier(target, 32) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(45);
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    let sampled_ms = now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000;
    let (protocol, sensors) = match (mode.as_str(), rest) {
        ("local", []) => {
            let text = bounded::output(
                "/usr/bin/ipmitool",
                &["-I", "open", "-c", "sensor", "list"],
                Stdio::null(),
                262_144,
                deadline,
            )?;
            (Protocol::Local, ipmi(&text))
        }
        ("ipmi", [host, user, file]) if host_name(host) && identifier(user, 16) => {
            let args = [
                "-I",
                "lanplus",
                "-C",
                "17",
                "-L",
                "USER",
                "-H",
                host,
                "-U",
                user,
                "-f",
                "/dev/stdin",
                "-c",
                "sensor",
                "list",
            ];
            let text = bounded::output(
                "/usr/bin/ipmitool",
                &args,
                private_input(file)?,
                262_144,
                deadline,
            )?;
            (Protocol::Ipmi, ipmi(&text))
        }
        ("redfish" | "redfish-sensors", [host, chassis, file]) if host_name(host) => {
            let rows = redfish(chassis, mode == "redfish-sensors", |path| {
                get(host, path, file, deadline)
            })?;
            (Protocol::Redfish, rows)
        }
        _ => return None,
    };
    Some(Frame {
        version: 1,
        sampled_ms,
        target: target.to_owned(),
        protocol,
        sensors,
    })
}

fn publish(dir: &Path, frame: &Frame) -> Option<()> {
    use rustix::fs::{AtFlags, Mode, OFlags, open, openat, renameat, unlinkat};
    use std::os::unix::fs::DirBuilderExt;
    if !frame.valid() {
        return None;
    }
    let data = serde_json::to_vec(frame).ok()?;
    if data.len() as u64 > bmc_frame::LIMIT {
        return None;
    }
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => return None,
    }
    let parent = File::from(
        open(
            dir,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?,
    );
    let meta = parent.metadata().ok()?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o7777 != 0o700 {
        return None;
    }
    let tmp = format!(".sensors-{}-{}", std::process::id(), frame.sampled_ms);
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(
        openat(
            &parent,
            tmp.as_str(),
            flags,
            Mode::from_bits_truncate(0o600),
        )
        .ok()?,
    );
    if file.write_all(&data).is_err()
        || renameat(&parent, tmp.as_str(), &parent, "sensors.json").is_err()
    {
        let _ = unlinkat(&parent, tmp.as_str(), AtFlags::empty());
        return None;
    }
    Some(())
}

fn main() -> ExitCode {
    let Ok(args) = std::env::args_os()
        .skip(1)
        .map(|v| v.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        return ExitCode::FAILURE;
    };
    if args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h") {
        let _ = writeln!(std::io::stdout().lock(), "{HELP}");
        return ExitCode::SUCCESS;
    }
    let uid = rustix::process::getuid();
    if uid.is_root() || uid != rustix::process::geteuid() {
        eprintln!("Run hwinfo-bmc as the user who reads the sensors, not under sudo.");
        return ExitCode::FAILURE;
    }
    if sample(&args)
        .and_then(|f| publish(&bmc_frame::directory(), &f))
        .is_none()
    {
        eprintln!("BMC sample unavailable; check --help, transport, access and runtime directory.");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

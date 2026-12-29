//! Version-one snapshots in the service-owned directory. Never follow a redirect
//! or switch directories between checking the owner and opening the record.
use rustix::fs::{Mode, OFlags, open, openat};
use rustix::time::{ClockId, clock_gettime};
use serde::de::DeserializeOwned;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const LIMIT: u64 = 16_384;
pub(super) const SENSOR_AGE: u64 = 8_000;

pub(super) fn now_ms() -> u64 {
    let now = clock_gettime(ClockId::Boottime);
    now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000
}

pub(super) fn fresh(version: u8, stamp: u64, now: u64, max_age: u64) -> bool {
    version == 1 && now.checked_sub(stamp).is_some_and(|age| age <= max_age)
}

pub(super) fn read(system: &Path, leaf: &str) -> Option<Vec<u8>> {
    read_from(&system.join("run/omarchy-hwinfo"), leaf, false)
}

pub(super) fn read_private(path: &Path) -> Option<Vec<u8>> {
    read_from(path, "sensors.json", true)
}

fn read_from(path: &Path, leaf: &str, private: bool) -> Option<Vec<u8>> {
    let limit = if private {
        crate::bmc_frame::LIMIT
    } else {
        LIMIT
    };
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = File::from(open(path, flags | OFlags::DIRECTORY, Mode::empty()).ok()?);
    let d = dir.metadata().ok()?;
    if d.mode() & 0o022 != 0
        || (private
            && (d.mode() & 0o7777 != 0o700 || d.uid() != rustix::process::geteuid().as_raw()))
    {
        return None;
    }
    let file = File::from(openat(&dir, leaf, flags | OFlags::NONBLOCK, Mode::empty()).ok()?);
    let f = file.metadata().ok()?;
    if !f.is_file()
        || f.uid() != d.uid()
        || f.mode() & 0o022 != 0
        || f.len() > limit
        || (private && f.mode() & 0o7777 != 0o600)
    {
        return None;
    }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= limit).then_some(data)
}

pub(super) fn parse<T: DeserializeOwned>(data: &[u8], object_lists: &[&str]) -> Option<T> {
    if data.len() as u64 > LIMIT || !data.is_ascii() {
        return None;
    }
    // Serde also accepts positional structs. Require named objects throughout,
    // then deserialize the original bytes to reject duplicate and unknown keys.
    let shape: serde_json::Value = serde_json::from_slice(data).ok()?;
    for key in object_lists {
        if !shape
            .get(key)?
            .as_array()?
            .iter()
            .all(serde_json::Value::is_object)
        {
            return None;
        }
    }
    serde_json::from_slice(data).ok()
}

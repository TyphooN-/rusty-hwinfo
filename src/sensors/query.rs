//! Optional, fixed read-only tools. No shell, PATH lookup or caller-supplied arguments.
use std::process::Stdio;
use std::time::{Duration, Instant};

pub(super) enum Query {
    Firmware,
    CoreFreq,
    Umc,
    Tsc,
    Nvidia,
    NvidiaPower,
}

impl Query {
    pub(super) fn output(self) -> Option<String> {
        let (tool, args, limit): (_, &[&str], _) = match self {
            Self::Umc => ("/usr/lib/omarchy-hwinfo/umc-reader", &[], 65_536),
            Self::CoreFreq => ("/usr/bin/corefreq-cli", &["-M"], 65_536),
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
        crate::bounded::output(
            tool,
            args,
            Stdio::null(),
            limit,
            Instant::now() + Duration::from_secs(2),
        )
    }
}

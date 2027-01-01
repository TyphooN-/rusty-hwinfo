# ![Rusty HWInfo](docs/assets/rusty-hwinfo.svg)

Rusty HWInfo is a read-only Linux hardware monitor with a terminal interface,
JSON reports and an optional native desktop app. Both binaries use the same
Rust collectors. The terminal app works over SSH without a desktop or Omarchy.

[Install and run](#install-and-run) · [Terminal controls](#terminal-views-and-controls) · [Desktop app](#desktop-app-optional)

[![Electrical view in an 80×24 terminal showing CPU package power, voltages and per-core clocks](docs/assets/terminal.png)](docs/assets/terminal.png)

## Install and run

Use a recent stable Rust toolchain with Cargo on Linux. Run as your normal user.

```sh
git clone https://github.com/TyphooN-/rusty-hwinfo.git
cd rusty-hwinfo
./install.sh
rusty-hwinfo
```

Already cloned? Run `git pull --ff-only` and rerun `./install.sh` to update
both `rusty-hwinfo` and the optional `hwinfo-bmc` sampler. The script uses `cargo install --locked --path .` with an
explicit install root: `CARGO_INSTALL_ROOT`, then `CARGO_HOME`, then
`~/.cargo`. The script prints the installed path and a PATH command if needed.
With the default location, you can also run `~/.cargo/bin/rusty-hwinfo`.

The default install needs no sudo and installs no service. For protected CPU
power and supported Xeon E5 v4 timings on an x86-64 Arch server, use `./install.sh --with-sampler` instead,
or `./install.sh --sampler-only` if the app is already installed. See
[requirements and timer verification](#missing-sensors-or-package-watts).
To build without installing, run `cargo build --locked --release` and then
`./target/release/rusty-hwinfo`.

The TUI works over SSH with a UTF-8 terminal. At 80×24 it shows four value
columns; wider terminals add source hints. Narrow terminals hide history columns
first. Set `NO_COLOR=1` for monochrome output.

## Desktop app (optional)

`rusty-gui-hwinfo` runs on Wayland or X11 with OpenGL. `./install.sh --gui`
installs the terminal tools and the GUI, plus a per-user launcher and icon.
Use the same flag to update all three binaries. The default build leaves out
the GUI and its dependencies. To try the GUI without installing:

```sh
cargo build --release --locked --features gui --bins
./target/release/rusty-gui-hwinfo
```

The window opens on **All sensors**. Select a reading for its source and a
graph of up to 180 samples. Choose a sampling interval from 0.5 to 5 seconds
(default 1.5). Use **Details** for hardware information and **Sensors** for live
values. In a narrow window the page menu replaces the sidebar.

[![Rusty HWInfo on All sensors, showing the source of each reading and a graph of estimated CPU and GPU power](docs/assets/desktop.png)](docs/assets/desktop.png)

| Key | Action |
| --- | --- |
| `1`–`6` | Same views as in the terminal below |
| `0` | System summary |
| `7` / `8` / `9` | Motherboard / Storage / Devices |
| `Ctrl+F` / `Esc` | In a sensor table, focus the filter / clear it while focused |
| `Ctrl+R` | Reset all statistics and graphs when the filter does not have focus |

**Management** shows optional cached BMC readings. **Log CSV** records all
sensor rows on every poll, even when filtered or hidden, until **Stop CSV** or
exit. The app creates a new owner-only file in `$XDG_STATE_HOME/rusty-hwinfo`
(default `~/.local/state/rusty-hwinfo`). The poll timestamp `unix_ms` is
separate from the producer timestamp `sample_ms` when one is available.
Device names and sources can identify hardware; review the log before sharing.

## Terminal views and controls

| Key | View |
| --- | --- |
| `1` | **Electrical** — watts, voltages, current, VID requests, power limits and CPU frequencies |
| `2` | **Temperature** — thermal sensors only |
| `3` | **All sensors** — every device, including boards, drives, batteries and power supplies. Matched physical core clocks appear beside their temperatures. |
| `4` | **Memory** — live DRAM sensors, active controller timings where supported, firmware inventory and stored SPD profiles in one scrollable view |
| `5` | **CPU** — processor identity, topology and cache layout per socket, then live sensors with paired core clocks and temperatures |
| `6` | **Graphics** — every GPU group, including GPU memory, clocks, fans, temperatures, power and limits |
| `H` | **Hardware** — scroll through the full Linux inventory; press `H` again to return |

Use **Hardware** for the motherboard, firmware, chassis, CPU policies, PCIe
links, graphics memory, displays, disks and attached devices. CPU and Graphics
also show their own inventory after the live rows. Reopen the monitor to rescan.

**All sensors** adds total, package and physical-core CPU usage, I/O wait,
steal time, memory and swap usage, disk activity, network throughput, graphics
memory allocations and battery wear where available. Counter rates need two
samples. Unsupported readings are not replaced with zeroes.

- `Tab` / `Shift+Tab` or `←` / `→` cycle views. `↑` / `↓` or `k` / `j` select a row. Use `PgUp`, `PgDn`, `Home` and `End` to jump.
- `Enter` folds or opens the selected device. `G` folds or reopens devices in this view. `S` toggles compact mode.
- `R` restarts statistics from the current sample. In Memory it refreshes the controller, firmware and SPD snapshot instead. Live DRAM readings continue to update independently.
- `?` shows keyboard help. `Q` or `Ctrl+C` quits. `Esc` closes help or exits the monitor.

Sampling continues about every 1.5 seconds while you change views. Select a row
to see its source and method below the table. A dash means **no value**, not
zero. Statistics exclude missing samples, limits and negotiated contracts. A
repeated service timestamp counts once. A sensor that disappears or changes
source, method or scope starts a new history.

The CPU view reads `/proc/cpuinfo` and Linux topology and cache attributes.
It shows the model name, vendor, family/model/stepping, microcode, selected
instruction sets and online dies, cores and threads when available. Each
cache size is **per instance**. Counts exclude duplicate entries on threads
sharing the same cache. Different cache layouts are listed separately.

## Snapshots and scripts

```sh
rusty-hwinfo --once             # all sensor rows, plain text
rusty-hwinfo --memory --once    # DRAM readings and memory inventory
rusty-hwinfo --cpu --once       # CPU details, caches and live readings
rusty-hwinfo --graphics --json  # GPU readings, GPU details and displays
rusty-hwinfo --hardware --once  # human-readable hardware inventory
rusty-hwinfo --hardware --json  # inventory, no live groups
rusty-hwinfo --json             # one sensor snapshot
rusty-hwinfo --modules --json   # inventory only, same as --memory --json
```

`--memory` (alias `--modules`), `--cpu`, `--graphics` and `--hardware` select a starting
view in the TUI or scope a report. In JSON, both Memory spellings preserve
the flat inventory format. For live DRAM values use groups with `kind` set to
`memory` in `--json`. DRAM and integrated GPU power domains stay with Memory
and Graphics even when Linux nests them under a CPU package. System power
has its own `system` group in Electrical, All sensors and the full snapshot.

With no terminal on stdin or stdout, or with `TERM=dumb`, plain text is the
default. `--json` emits one JSON object and exits. Sensor output has `groups`
and `truncated`. Full, CPU and Hardware snapshots include `cpuPackages` when
available. `hardware` is an optional list of sections with `kind`, `title` and
ordered `fields` (pairs of label and formatted value). CPU limits the sections
to `cpu`; Graphics includes `gpu` and `display`. Hardware returns `groups: []`.
Use Memory for the separate DIMM and controller inventory.

Each socket’s `caches` entries give `level`, `type`, `count`,
`sizeKiB`, `ways`, `lineBytes` and `sharedThreads`. Each group contains `sensors` with a `label`, `kind`, `value`,
`source`, `method` and `status`. A missing value is `null`. Units by kind:
`power` and `limit` in W, `voltage` and `vid` in V, `current` in A, `temperature`
in °C, `clock` and `cpu_clock` in MHz, `fan` in RPM, `percent` in %, `mib` in MiB
and `mib_per_sec` in MiB/s.
An `availability` row has a null value and a device status instead of a unit.
Memory inventory output has `firmware`, `modules`, `spd`, `spdUnreadable` and
`controller`. These are the fields inside the Omarchy collector's `memory`
object; Rust returns them directly, without a wrapper. `controller` contains:

- `status`: `""` for decoded timings, `unsupported` for other controllers,
  `sampler_unavailable` for no usable source, or `undecoded` if no channel
  could be decoded. `undecoded` is the count of inconsistent channels, even
  when other channels decoded successfully.
- `grade`: the DDR4 speed grade used for checks, or `null`. `scrambling` is
  `true`, `false` or `null` (unknown, mixed or incomplete state).
- `sets`: each entry groups `channels` with matching `timings`, `chips`,
  `below` and optional `modes`. Available fields depend on the source. Native
  E5 v4 DDR4 has 34 controller counts, MR0 `tWR` and `tRTP` in `chips`, and
  `below` maps timings below the minimum to the required cycles. For example,
  `timings.tRRD = 4` and `below.tRRD = 5` display as `tRRD=4/5`.
- `source` and `type` identify the `amd_k8`, `intel_845`, `xeon_ddr3`,
  `amd_umc` and `corefreq` layouts. Native E5 v4 keeps its original JSON shape.

Reports can contain device names, part numbers and bus locations. Check them
before sharing. The program does not export DIMM serial numbers, register
contents or kernel messages. It never reads the scrambler seed.

## Hardware coverage and missing readings

Open **Graphics** (`6`) to see all graphics readings, not just electrical ones.
Over SSH, run `rusty-hwinfo --graphics --once` for the same view.
PCI display devices, including headless 3D controllers, can appear without a
monitor, a desktop session or a `hwmon` driver. PCI addresses distinguish
identical cards. An `availability` row means the device was identified but has
no readings here. It has no unit and is never treated as zero watts.

- **NVIDIA:** With the NVIDIA driver, run `nvidia-smi -L` as the same user on
  the machine being monitored. If that fails, check that the matching driver
  utilities are installed (`nvidia-utils` on Arch) and the device is accessible
  in that session or container. The optional `/usr/bin/nvidia-smi` query reads
  names, watts, power limits, temperature, utilization, clocks, fan percentage
  and VRAM use without X11. Unsupported fields may be absent. A failed query
  leaves PCI discovery and native sensors intact. To avoid waking a sleeping
  NVIDIA GPU, the all-card query is skipped while one is runtime-suspended.
  Nouveau uses the kernel's sensor interfaces; it does not require NVIDIA tools.
  If both hwmon and `power.draw` lack a reading, a separate query tries
  `power.draw.instant` then `power.draw.average` for that PCI address. The
  collector waits a minute before retrying if neither field returns a usable
  reading on any missing card. A working temperature sensor or a power limit
  does not mean the GPU reports actual watts.
- **AMD and Intel graphics:** AMDGPU can report GPU and memory-controller load
  and VRAM use in addition to `hwmon` readings. Intel i915 and Xe can report
  actual GT clocks via DRM. GPU `devfreq` clocks on platforms such as Mali
  and Adreno are labeled as reported clocks. Memory-controller load measures
  activity; **VRAM used** is the percentage of capacity occupied.
- **CPUs:** Intel `coretemp` and PECI, AMD `k10temp`, `zenpower` and energy
  counters, and CPU or SoC thermal zones are supported where exposed. Without
  CPUFreq policies, a reported MHz value from `/proc/cpuinfo` is for a logical
  CPU, not a measured physical-core clock. This is common in virtual machines.
- **Motherboards:** Open **All sensors** (`3`) for board and chipset identity,
  voltages, VRM temperatures, fan RPM and any other channels Linux exposes.
  ASUS ROG/TUF, Gigabyte/AORUS, MSI, ASRock, EVGA, BIOSTAR and other boards
  use the same driver-based discovery. It covers modern and legacy Nuvoton,
  ITE, Winbond, Fintek and µGuru layouts, vendor firmware interfaces and
  selected onboard PMBus regulators. See the [manufacturer and driver
  matrix](docs/decisions/0001-motherboard-sensors.md) for examples and limits.
  An unlisted brand can work without a profile.
- **Missing or ambiguous readings:** Check CPU (`5`) for labeled CPU rails and
  Memory (`4`) for DRAM/VDIMM and DIMM temperatures. Socket, fan and VRM
  thermistors stay with the board. `VIN5` is a raw pin, not necessarily +5 V.
  Disabled or faulted channels do not enter statistics; a real 0 RPM does.
  If only the board name appears, Linux has not exposed a usable board sensor
  to this user. Running the monitor as root cannot supply a wiring diagram.

No driver is loaded and no hardware permissions are changed by the collector.
The [Linux sensor ABI](https://docs.kernel.org/hwmon/sysfs-interface.html) and
[NVIDIA query interface](https://docs.nvidia.com/deploy/nvidia-smi/) expose
only what the hardware, drivers and current user allow.

## DRAM chip identification

**Memory** (`4`) and `--memory --json` separate the module maker from the DRAM
chips. A supported SPD match includes the chip family, confidence, evidence and
a historical overclocking note. To look up a chip marking without reading any
sensors, run `rusty-hwinfo --dram-ic W942508BH-5`. The catalog is built into
the binary. See [DRAM markings and confidence](docs/dram-ics.md).

## What the numbers mean

- **Power:** Sources include `hwmon`, `powercap`, `power_supply` and NVIDIA SMI.
  Direct power takes precedence over energy deltas. A counter needs two samples;
  a one-shot report waits briefly for the second. Limits are not consumption,
  USB-C contracts are not measured load, and overlapping domains are not summed.
  Battery power is a magnitude; the group status shows charge direction. `~`
  marks estimates, including voltage × current on unambiguous PMBus pages.
- **Total GPU Power Draw** uses one primary reading per reporting GPU: `power1`
  input or driver average, a `hwmon` energy delta on energy-only devices, or
  NVIDIA `power.draw`. Duplicate PCI channels count once.
  **Total System Power Draw** uses a readable RAPL platform (PSys) meter when
  available. An [ACPI meter](https://docs.kernel.org/hwmon/acpi_power_meter.html)
  not marked as a battery appears under **System**. Its scope depends on the
  firmware, so it is not labeled as wall power or added to any other reading.
  Without either reading, **~** marks a CPU package + GPU estimate. It
  excludes other loads such as drives, fans and PSU losses. Integrated GPU and
  package telemetry can overlap. No estimate is shown without both kinds of input;
  a missing sample makes the affected sum unavailable, not zero. Min, Max and Avg
  track the combined readings, not the individual devices’ peaks.
- **CPU:** CPUFreq uses `cpuinfo_cur_freq` or the driver's `scaling_cur_freq`,
  never a configured maximum. A scaling frequency may reflect a requested state.
  SMT siblings share a physical-core row when topology is available. Policies
  spanning cores are marked shared. Unknown mappings stay separate rather than
  attaching a frequency to the wrong temperature or socket. On multi-socket
  hosts, package IDs distinguish identical CPUs. Pairing requires unambiguous
  socket, die and local core IDs, which need not be consecutive.
- **Base and ring clocks:** on supported Intel family 6 models from Sandy
  Bridge through Broadwell, `bus_clock` is the measured TSC rate divided by
  the nominal multiplier. Only the exact MS-7883 rev. 1.0 board uses 1/32 MHz
  steps. The display keeps two decimals for BCLK. The current per-die
  `intel_uncore_frequency` ratio is multiplied by that base to get `ring_clock`.
  Without a measured base, neither clock is guessed. Later CPUs report the
  driver's nominal uncore frequency instead. Both paths require a whole ratio
  from 1 to 127; neither uses min/max settings.
- **Voltages:** VID is a request, not a measured supply. Unknown pins remain raw.
  The [MS-7883 profile][profile] requires the matching board revision, chip and
  driver. Its label and scaling estimates come from synthetic replay, not
  physical calibration. The inspector shows raw millivolts and the multiplier.
  GPU memory stays with its GPU. Explicit system DRAM rails and `jc42` or
  `spd5118` temperatures are grouped under **Memory / DIMMs**.
- **Memory inventory:** inventory is read on demand. `/usr/bin/udevadm`, when available,
  supplies cached firmware properties such as capacity, ranks, configured rate,
  maximum rate and configured voltage. A DDR clock equivalent is half the
  configured transfer rate, not a live measurement. Part-number manufacturer
  matches are labeled. Already-bound `eeprom`, `at24` (named `spd`), `ee1004`
  and `spd5118` devices can supply DDR1–DDR5 SPD. Supported layouts include
  JEDEC, DDR3 XMP 1.1–1.3, DDR4 XMP 2.0, DDR5 XMP 3.0 and EXPO 1.0, with
  secondary timings when available. Neither a stored profile nor the configured
  rate establishes live timings. Bus addresses are not slot numbers.
- **Active DDR1:** selected AMD K8 nodes (direct or cached) and Intel 845
  controllers (direct only). Half-cycle CAS is preserved. These are controller
  settings, not per-DIMM readings. For DDR2 active timings see CoreFreq below.
- **Active DDR3:** selected Xeon E5 v1/v2 controllers expose PCI timing
  registers. The decoder handles each generation's refresh encoding and
  reports only known fields for each controller. No DDR4 MR0 settings or
  speed-grade checks are applied.
- **Active DDR4:** on allowlisted Intel Xeon E5 v4 controllers, the Memory
  snapshot shows CL-tRCD-tRP-tRAS, command rate, the other controller timings
  in cycles and the separate chip settings. Channels are labeled by controller
  layout and prefixed by PCI bus when multiple buses report timings. These are
  not firmware slot labels. CL must agree with MR0 and refresh fields must be
  plausible. The speed checks require a configured rate for every module and
  DDR4 throughout. They use the highest reported rate, a grade from DDR4-1600
  through DDR4-3200 and the widest populated chips per channel (least
  restrictive x4 limits if unknown). Below-minimum values are comparisons,
  not a stability test. Press `R` in Memory to read a new snapshot.
- **Other controllers:** if no native controller set decodes, the app tries
  `/usr/lib/omarchy-hwinfo/umc-reader`, then `/usr/bin/corefreq-cli -M`. The
  first reads AMD DDR4/DDR5 via an existing [ryzen_smu](https://github.com/brauliobo/ryzen_smu)
  driver with unprivileged UMC read support. `UMC2:P1:CS0` identifies the
  controller, active memory state and chip select. The second needs a running
  CoreFreq daemon and access to its shared memory (some CLI versions open it
  read-write even for reports). Recognized legacy, Intel and Zen tables cover
  DDR2–DDR5 where the service provides them. Read and write delays, refresh,
  turnarounds, PHY timings and mode flags vary by provider. The app never
  merges reports from different sources or installs a kernel driver.

### Missing sensors or package watts?

Some kernels expose only a subset of a device's sensors. Missing, sleeping and
permission-denied devices do not require running the TUI as root. When a package
energy counter is denied, the app can read a fresh, matching snapshot from the
optional [Omarchy RAPL sampler][sampler] at `/run/omarchy-hwinfo/power.json`.
Package power is displayed to one decimal place, like GPU power. Sampler 1.6.0
and later supplies tenths; older whole-watt samples still work and show `.0`.
From sampler 1.9.0, `domains.json` also covers protected `core` and `dram`
children, matched by zone, parent package and domain. These can overlap
package power and are not additional terms in the system total.
The same optional runtime directory can supply `clocks.json` for TSC and
permission-denied die ratios, and `memory.json` for controller data. Power
and clocks expire after 8 seconds; memory expires after 150 seconds. Readers
check boot time, exact version-1 schemas, bounds, owner and permissions. They
reject symlinks, future timestamps, duplicate keys and partial records.

On a headless x86-64 Arch host with systemd 253+, `base-devel`, `git`, `jq`
and `sudo`, run these **from this rusty-hwinfo checkout** on the monitored
machine as your regular user. Sampler-only mode does not require Cargo.

```bash
./install.sh --sampler-only
systemctl is-enabled omarchy-hwinfo-rapl.timer omarchy-hwinfo-memory.timer
```

Both sampler options fetch a [pinned omarchy-hwinfo revision][readers] from
GitHub into a temporary directory and verify the commit ID. They build the
Arch package locally, ask for administrator approval to install it and enable
both timers without registering a widget. The memory timer is intentionally
inactive without a candidate PCI layout. Neither timer is needed to read
CPU identity and caches.

The current pin supplies the **1.9.0** readers (Xeon E5 v4 memory). For
protected E5 v1/v2 or K8 registers, or the AMD Zen helper, use the app-only install and
`bash install.sh --readers-only` from a reviewed **omarchy-hwinfo 1.10.0**
or newer checkout instead. The AMD helper runs only on demand and needs the
compatible driver described above.

Rust can also work without those services. It reads fixed PCI configuration
words only for recognized Intel and AMD functions, rechecking the ID on the opened
file. For supported systems without a fresh clock record it can use the
kernel's TSC calibration from a bounded, read-only `/usr/bin/dmesg` query.
If the uncore driver is absent, Intel family 6 models 63, 79 and 86 with
a known base multiplier can use one read of MSR `0x621` per die. These
paths only use access the process already has. The app does not install or
start services, request privileges, change permissions, write hardware,
load drivers or probe raw I²C buses. Without a readable source, the value
stays unavailable.

## Optional Dell iDRAC and Supermicro BMC readings

`./install.sh` installs `hwinfo-bmc` next to the TUI. `hwinfo-bmc --help`
lists the supported modes. The sampler is a separate executable, not a
service or a prerequisite for using `rusty-hwinfo` over SSH.

Use the interface the **management firmware** actually offers. A DDR1-era
system may only have a local IPMI device or no controller at all. A newer
PowerEdge or Supermicro board may offer IPMI 2.0, Redfish, or both. Neither
application contacts a BMC automatically. Run **one** of these one-shot
commands as the user running the monitor, never under sudo:

```sh
hwinfo-bmc local rack1
hwinfo-bmc ipmi rack1 bmc.example.org observer "$HOME/.config/hwinfo/ipmi-password"
hwinfo-bmc redfish rack1 bmc.example.org System.Embedded.1 "$HOME/.config/hwinfo/bmc.netrc"
hwinfo-bmc redfish-sensors rack1 bmc.example.org 1 "$HOME/.config/hwinfo/bmc.netrc"
```

Replace the example host and chassis ID with an authorized target. `rack1`
is a display alias; use a different one for each machine. Local IPMI needs
`/usr/bin/ipmitool` and existing device access. Remote IPMI requires LAN+
cipher 17 and a file containing the password. Redfish needs `/usr/bin/curl`,
a trusted HTTPS certificate and a netrc entry for the exact host. Use a
read-only account and a private regular file you own (mode `0600`, not a
symlink). Never put a password on the command line. `redfish` reads Thermal
and Power; `redfish-sensors` reads the chassis Sensors collection.

Look for **BMC · rack1** in **All sensors**. The last successful publication
replaces the previous target and expires after 120 seconds; rerun the sampler
to refresh. IPMI and Redfish readings never enter local power totals. See
[transport and cache limits](docs/decisions/0004-management-controllers.md).

## Architecture decisions

- [Motherboard identification, raw inputs and calibration](docs/decisions/0001-motherboard-sensors.md)
- [Per-socket caches, clocks and power accounting](docs/decisions/0002-cpu-and-power.md)
- [DDR1–DDR5 profiles, live timings and provider order](docs/decisions/0003-memory-timings.md)
- [Local IPMI and optional out-of-band management](docs/decisions/0004-management-controllers.md)
- [Hardware inventory, live utilization and Linux coverage limits](docs/decisions/0005-hardware-inventory.md)

## Development

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --no-default-features
cargo test --locked --all-features
bash tests/install.sh
cargo build --locked --bins
bash tests/bmc.sh  # Bubblewrap; offline transport fixtures
```

Tests include synthetic sysfs trees, power-counter resets and wraps, CPU topology,
DDR1–DDR5 SPD, XMP, EXPO, UMC and CoreFreq data, PCI and MSR fixtures, snapshot validation, sensor filtering
and terminal layout. CLI tests also exercise
read-only snapshots on the local machine without requiring specific hardware.

## License and origin

GNU General Public License version 3 only. See [LICENSE](LICENSE).
The original sensor behavior and board profiles were ported from
[omarchy-hwinfo 1.5.0][origin]. Controller and clock decoding follow the
newer Omarchy collector. This independent project is not affiliated with HWiNFO.

[origin]: https://github.com/TyphooN-/omarchy-hwinfo/tree/e29f1f6460072ffbaa9b492861372731931d8d28
[profile]: https://github.com/TyphooN-/omarchy-hwinfo/blob/e29f1f6460072ffbaa9b492861372731931d8d28/docs/ms-7883-voltage-profile.md
[sampler]: https://github.com/TyphooN-/omarchy-hwinfo/blob/main/docs/cpu-package-power.md
[readers]: https://github.com/TyphooN-/omarchy-hwinfo/tree/e24e55423a52b0a14f171e0f3302cafa7b610764

# rusty-hwinfo

A read-only hardware monitor for the Linux terminal. Compare current, minimum,
maximum and average readings by device, inspect where a voltage came from, or
check which memory modules the firmware reports. The collectors and terminal
interface are written in Rust. No desktop, Python runtime or Omarchy installation
is required.

## Build and run

Use a recent stable Rust toolchain with Cargo on Linux. Run as your normal user.

```sh
git clone https://github.com/TyphooN-/rusty-hwinfo.git
cd rusty-hwinfo
cargo build --locked --release
./target/release/rusty-hwinfo
```

To put the command in your Cargo bin directory, run `cargo install --locked --path .`.
The TUI works over SSH with a UTF-8 terminal. At 80×24 it shows four value
columns; wider terminals add source hints. Narrow terminals hide history columns
first. Set `NO_COLOR=1` for monochrome output.

## Views and controls

| Key | View |
| --- | --- |
| `1` | **Electrical** — watts, voltages, current, VID requests, power limits and CPU frequencies |
| `2` | **Temperature** — thermal sensors only |
| `3` | **All** — all readings, including fans, GPU clocks and charge level. Matched physical core clocks appear beside their temperatures. |
| `4` | **Modules** — firmware inventory and readable stored SPD profiles |

- `Tab` / `Shift+Tab` or `←` / `→` cycle views. `↑` / `↓` or `k` / `j` select a row. Use `PgUp`, `PgDn`, `Home` and `End` to jump.
- `Enter` folds or opens the selected device. `G` folds all devices or reopens them. `S` toggles compact mode.
- `R` restarts statistics from the current sample. In Modules it refreshes the inventory instead.
- `?` shows keyboard help. `Q` or `Ctrl+C` quits. `Esc` closes help or exits the monitor.

Sampling continues about every 1.5 seconds while you change views. Select a row
to see its source and method below the table. A dash means **no value**, not
zero. Statistics exclude missing samples, limits and negotiated contracts. A
repeated service timestamp counts once. A sensor that disappears or changes
source, method or scope starts a new history.

## Snapshots and scripts

```sh
rusty-hwinfo --once             # all sensor rows, plain text
rusty-hwinfo --modules --once   # memory inventory, plain text
rusty-hwinfo --json             # one sensor snapshot
rusty-hwinfo --modules --json   # one inventory snapshot
```

With no terminal on stdin or stdout, or with `TERM=dumb`, plain text is the
default. `--json` emits one JSON object and exits. Sensor output has `groups`
and `truncated`. Each group contains `sensors` with a `label`, `kind`, `value`,
`source`, `method` and `status`. A missing value is `null`. Units by kind:
`power` and `limit` in W, `voltage` and `vid` in V, `current` in A, `temperature`
in °C, `clock` and `cpu_clock` in MHz, `fan` in RPM and `percent` in %.
Inventory output has `firmware`, `modules`, `spd` and `spdUnreadable`.
Reports can contain device names, part numbers and bus locations. Check them
before sharing. The program does not export DIMM serial numbers.

## What the numbers mean

- **Power:** Linux `hwmon`, `powercap` and `power_supply` determine coverage.
  Direct power takes precedence over energy deltas. A counter needs two samples;
  a one-shot report waits briefly for the second. Limits are not consumption,
  USB-C contracts are not measured load, and overlapping domains are not summed.
  Battery power is a magnitude; the group status shows charge direction. `~`
  marks estimates, including voltage × current on unambiguous PMBus pages.
- **Total GPU Power Draw** sums one primary `power1` reading per reporting GPU,
  preferring input over driver average and counting duplicate PCI channels once.
  **Total System Power Draw** uses a readable RAPL platform (PSys) meter when
  available. Otherwise **~** marks a CPU package + GPU estimate, not wall power. It
  excludes other loads such as drives, fans and PSU losses. Integrated GPU and
  package telemetry can overlap. No estimate is shown without both kinds of input;
  a missing sample makes the affected sum unavailable, not zero. Min, Max and Avg
  track the combined readings, not the individual devices’ peaks.
- **CPU:** CPUFreq uses `cpuinfo_cur_freq` or the driver's `scaling_cur_freq`,
  never a configured maximum. A scaling frequency may reflect a requested state.
  SMT siblings share a physical-core row when topology is available. Policies
  spanning cores are marked shared. Unknown mappings stay separate rather than
  attaching a frequency to the wrong temperature or socket.
- **Voltages:** VID is a request, not a measured supply. Unknown pins remain raw.
  The [MS-7883 profile][profile] requires the matching board revision, chip and
  driver. Its label and scaling estimates come from synthetic replay, not
  physical calibration. The inspector shows raw millivolts and the multiplier.
  GPU memory stays with its GPU. Explicit system DRAM rails and `jc42` or
  `spd5118` temperatures are grouped under **Memory / DIMMs**.
- **Modules:** inventory is read on demand. `/usr/bin/udevadm`, when available,
  supplies cached firmware properties such as capacity, ranks, configured rate,
  maximum rate and configured voltage. A DDR clock equivalent is half the
  configured transfer rate, not a live measurement. Part-number manufacturer
  matches are labeled. Separately, already-bound `ee1004` and `spd5118` drivers
  may expose readable DDR4 or DDR5 EEPROMs. Supported layouts with valid base
  CRCs yield JEDEC timings and, for DDR4, supported XMP 2.0 profiles. They do
  not identify the active profile. Bus addresses are not slot numbers.

### Missing sensors or package watts?

Some kernels expose only a subset of a device's sensors. Missing, sleeping and
permission-denied devices do not require running the TUI as root. When a package
energy counter is denied, the app can read a fresh, matching snapshot from the
optional [Omarchy RAPL sampler][sampler] at `/run/omarchy-hwinfo/power.json`.
Package power is displayed to one decimal place, like GPU power. Sampler 1.6.0
and later supplies tenths; older whole-watt samples still work and show `.0`.
The app does not install or start that service, change permissions, load drivers or
probe raw I²C buses. Without a readable source, the value stays unavailable.

## Development

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked
```

Tests include synthetic sysfs trees, power-counter resets and wraps, DDR4/XMP
and DDR5 data, sensor filtering and terminal layout. CLI tests also exercise
read-only snapshots on the local machine without requiring specific hardware.

## License and origin

GNU General Public License version 3 only. See [LICENSE](LICENSE).
The sensor behavior and board profiles were ported from
[omarchy-hwinfo 1.5.0][origin]. This independent project is not affiliated
with HWiNFO.

[origin]: https://github.com/TyphooN-/omarchy-hwinfo/tree/e29f1f6460072ffbaa9b492861372731931d8d28
[profile]: https://github.com/TyphooN-/omarchy-hwinfo/blob/e29f1f6460072ffbaa9b492861372731931d8d28/docs/ms-7883-voltage-profile.md
[sampler]: https://github.com/TyphooN-/omarchy-hwinfo/blob/e29f1f6460072ffbaa9b492861372731931d8d28/docs/cpu-package-power.md

<div align="center">

# dgxtop

**A terminal monitor for NVIDIA GPUs on Linux and DGX Spark**

Every GPU, each job's share of its memory and the whole machine on one screen,<br>
plus a record of every GPU job from start to end, including how it ended.

[繁體中文](docs/README.zh-TW.md) · [日本語](docs/README.ja.md) · [Project page](https://dennysora.me/en/projects/tools/dgxtop/) · [How it works](https://dennysora.me/en/projects/tools/dgxtop/#architecture)

[![Release](https://img.shields.io/github/v/release/DennySORA/dgxtop)](https://github.com/DennySORA/dgxtop/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100.0-orange.svg)](rust-toolchain.toml)
[![CI](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml/badge.svg)](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml)

<img src="docs/images/screenshots/dgx-spark-overview.png" alt="dgxtop Overview on a DGX Spark: the CPU, the unified memory split into the system and two GPU processes in their colors, the GB10 GPU, the disk and network tables, and the GPU process table" width="100%">

<sub>Overview on a DGX Spark. The GB10 shares memory with the CPU, so the RAM bar shows the system's share and each GPU process's share in its own color.</sub>

</div>

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/DennySORA/dgxtop/main/install.sh | bash
```

Linux on x86_64 or aarch64 with glibc 2.34 or newer (Ubuntu 22.04, Debian 12, RHEL 9 and later),
DGX Spark included. WSL 2 runs the Linux build. GPU metrics need the NVIDIA driver; without it, CPU,
memory, disks and network still work. WSL 1, musl, macOS and Windows are not supported.

The installer picks the build for your CPU, checks it against the release's `SHA256SUMS` and
installs it to `~/.local/bin`. The previous version is kept, and `./install.sh --rollback` brings
it back. For a specific release, append `-s -- --version v2.7.0` to `bash`.

Or build from source with Rust 1.100.0 (pinned by `rust-toolchain.toml`):

```bash
git clone https://github.com/DennySORA/dgxtop.git
cd dgxtop
cargo build --release --locked
./target/release/dgxtop
```

## Features

htop centers on the CPU, and nvtop and nvidia-smi show GPUs only while you watch. dgxtop puts the
GPUs first, shows which job holds how much of their memory, and keeps a record of every GPU job and
of the whole machine.

- **Every GPU at a glance.** Utilization, memory, temperature, power, clocks and fans for each GPU,
  with live charts. Gauges, chart columns and temperatures shade in 100 steps from green at 0 %
  through amber at 50 % to red at 100 % (a temperature on a 0–100 °C scale).
- **Memory by process.** The eight processes holding the most GPU memory each get a color, the same
  in the memory bars, the charts and the process table, so you see which job holds how much;
  however small its share, a job keeps at least one cell of the memory bar. On a DGX Spark a
  column of the chart under that bar lower than a row is drawn a row high, split between the jobs
  and the system in proportion, so both colors always show. The
  color comes from the process name, so a job keeps it when the job or dgxtop restarts, unless another listed process already has it.
- **Named by what they run.** `python -m vllm.entrypoints.openai.api_server` shows as
  `vllm.api_server`, and `python main.py` in a `ComfyUI` folder as `ComfyUI/main`, not as
  `python3`.
- **GPU processes.** Every process using a GPU, with its GPU, type (compute or graphics), GPU use,
  GPU memory, CPU and RAM. Sort by any column, filter by GPU or name, and stop a process with `K`
  (SIGTERM) or `F9` (SIGKILL): dgxtop asks first, `y` sends the signal at once, and the process
  leaves the list as soon as it exits.
- **Process History.** Every GPU process is recorded as a run, from start to end: its runtime, peak
  GPU memory and RAM, GPU and CPU use, and how it ended: exited with a code, killed by a signal,
  stopped from dgxtop, most likely the OOM killer, by an error of its GPU, or still running. Open a
  run for its full command line, working folder and charts of its CPU, memory, GPU, threads, open
  files, disk and network, and of what its GPUs drew and how hot they got. Delete the runs you no
  longer need, marked one by one or all at once.
- **Overview History and GPU History.** Two tabs of bars of 1 second to 24 hours on the local
  clock, with now, average and maximum on every chart and the energy on the power charts. Every
  second is recorded, so last night's training is there second by second: go back in time, or
  click on a chart to look closer. The
  Overview History is the whole machine: CPU, memory and its stall pressure, every temperature it
  reports (CPU, SoC, each GPU, the drive), its power, the disk and the network. The GPU History is
  one GPU: its utilization and memory activity, memory, temperature and fan, and power; with
  several GPUs you pick the one shown, or `GPU Overview` for all of them side by side. Where the
  CPU's power can be read, the machine's power is the total of the CPU and the GPUs and the CPU's
  own, each with its energy.
- **Full GPU details.** One GPU at a time:
  - performance state, throttle reasons and how long each of them held it back, clocks, and the
    errors the driver reported since dgxtop started;
  - its engines, and on a GPU whose driver counts it (an RTX 5080 does; an RTX 3060 and a GB10 do
    not) what the shaders do: graphics, SM, occupancy, tensor, FP64, FP32, FP16, integer and memory
    bandwidth, each as its share of what the chip can do;
  - memory and the memory bus, PCIe link, traffic, recoveries and errors, NVLink-C2C;
  - thermal limits, fans in percent and in rpm, power limits and energy;
  - CUDA, driver, NVML and Linux kernel versions;
  - device, PCI and firmware, NUMA and CPU affinity, P2P paths.

  A value the GPU does not report gets no row.
- **The whole machine.** CPU usage per core, CPU temperature and power and the current and maximum
  frequency of each kind of core, with the cpufreq limit where one caps it; memory, swap with
  what moves in and out of it, buffers and cache; disks with free space, IOPS, latency and drive
  temperature; network throughput, errors and drops. Processes are listed with their owner's
  login name (read from `/etc/passwd` only) and, while one encodes or decodes video, each one's
  share of the GPU's encoder and decoder. Where the CPU's power can be
  read (powercap, or the GB10's power sensors), the header shows what the CPU and the GPUs draw
  together; that is not the power at the wall socket, and it is left out while a part cannot be
  read.
- **What the machine itself does.** A view of its own for the rest of the host: who holds the RAM
  (the kernel, the drivers, programs, shared memory, cache) now and over the last minutes; the
  temperature of every part that has a sensor, down to the RAM modules, the chipset and the Wi-Fi
  card; every fan, turning as fast as it does; interrupts, context switches and how long heat held
  the CPU back; each drive with its model, its link, how busy it is and how long a request takes;
  link speeds, TCP connections and retransmits; and what the machine is, with a word when an update
  waits for a restart.
- **Memory pressure, not a made-up VRAM figure.** The kernel's stall pressure (PSI) of memory,
  CPU and I/O over 10 s, 1 min and 5 min: the share of time work stood still waiting for that
  resource. With it, how many processes the kernel has killed for lack of memory since boot.
  Pressure tells whether a slowdown came from memory; it does not tell how much is left, which
  `avail` on the Memory panel does. A host at 70 % of its RAM can read 0 % pressure. The
  Overview lists a pressure only while one of its averages is above zero, and writes `avail`
  with its share of the RAM, in the color of how little is left.
- **Quiet until something needs you.** One line at the right end of the last row says it, one
  thing at a time and the most serious first. Nothing makes way for it and it covers nothing:
  - a GPU that heat, its power supply or its own protection slows down, with its clock against the
    boost maximum and what to check (`GPU 0 is slowed by heat: 91 °C, 1500 of 3090 MHz · check its
    cooling`);
  - an error of the GPU itself that the driver reports (`Xid`), in words, with what helps;
  - a job that worked for half an hour or longer, then rests far longer than it ever did and still
    holds its GPU memory: it may hang;
  - RAM, GPU memory or a file system that is full within hours at this pace;
  - a run of five minutes or longer that failed or crashed, with how and when.

  It stays until it is over or `Esc` hides it, and `f` opens the run it is about. A long run that
  ended well is told for eight seconds. A power cap or the voltage limit is how a GPU works under
  load: the GPU view names it, no message does.
- **Made for DGX Spark.** On the GB10's unified memory, the RAM bar splits into the system's share
  and each GPU job's share, and the GPU view shows what is still available and the memory
  pressure where other tools print a VRAM size the GPU does not have. dgxtop also reads the
  GB10's CPU cluster temperatures, naming the hottest cluster, its two fans, its NVLink-C2C links
  and the DGX release it runs, and ships a native aarch64 build.
- **Settings in the app.** One page with every setting, what it can be and what that does: theme,
  motion, how often it reads, which panels it shows, whether `K` / `F9` may end processes. Choose
  with the arrows or click a value; a change shows at once and is kept for the next start. Below
  stand the data sources and how each is doing.

## Screens

### Overview

Every GPU with its utilization and memory, the CPU named by its model (on Arm by its kinds of cores,
`10× Cortex-A725 + 10× Cortex-X925` on a DGX Spark), memory, busiest disks and network interfaces,
and the GPU processes in their colors. `c` expands the CPU into its sensors and one cell per core:
a bar, its share, its own temperature and its clock where the machine tells them. `i` / `n`
fold the disk I/O and network panels to one row so the processes get the rest, and `o` unfolds them
(a click on a folded row does too); each foldable panel names its key on its title, and folded
panels stay folded after a restart. The disk and network panels keep their charts however many
processes there are: `z` shows the GPU processes alone on the whole Overview for a moment, to look
through them and act on them; `z` again, `Esc` or another view brings the rest back. The charts do
not start empty: after a restart they go on from the seconds that were recorded before.

<img src="docs/images/screenshots/workstation-overview.png" alt="dgxtop Overview on a workstation with an RTX 5080 at 97 % and an RTX 3060, the disk and network tables, and four GPU processes, each with its color" width="100%">

### Live view

`0` covers the screen with the live view, made to be read from across the room: each GPU's
utilization in digits up to 15 rows high, its memory, temperature, power and clock, the process
holding most of its memory, and its last minutes as a skyline. A digit turns into the next one, and
the northern lights behind them brighten with the load. `0`, `Esc` or a view's key leads back.

### GPU

One GPU at a time: four live bars that stay put, then everything the driver reports. A GPU that
reports no power limit, such as the GB10, draws its power bar against the highest draw the history
kept on disk recorded in the last 30 days, and shows the draw alone until that record reaches
before today. `←` / `→`
(`h` / `l`) switch between GPUs; sections that do not fit go on pages under a line that names the
page and its keys, and `↑` / `↓` turn them.

<img src="docs/images/screenshots/dgx-spark-gpu.png" alt="GPU view of the DGX Spark's GB10: state, clocks, unified memory, PCIe, NVLink-C2C, thermal thresholds, power and energy, CUDA 13.0, driver and Linux kernel, device, PCI and firmware, topology" width="100%">

<img src="docs/images/screenshots/workstation-gpu.png" alt="GPU view of an RTX 5080 under load: power-capped state, clocks, VRAM and BAR1, PCIe Gen5, fans and thresholds, power limits, CUDA 13.4, driver, device, firmware and the path to the second GPU" width="100%">

<sub>GB10 with unified memory and NVLink-C2C (top); RTX 5080 with VRAM and PCIe Gen5 (bottom). Serial numbers and UUIDs are masked.</sub>

### Overview History and GPU History

The history's charts are two tabs, both as bars of 1 second to 24 hours (`←` / `→`, or `w` / `W`),
two in each column, with now, average and maximum on every chart. A bar is the mean of its own
time; nothing between two readings is made up.

`[` goes back by half of what shows and `]` on again, as does a wheel that turns sideways, and the
title names the time. A click on a chart looks closer at the time under it, another bar size keeps
the time in the middle, and `Esc` returns to the present. The charts of an opened run in the
Process History do the same.

**Overview History** (`3`) is the whole machine, whatever GPU you look at: the CPU, the memory,
every temperature the machine reports (each CPU package, the SoC, each GPU and the drive), its
power (the total and the CPU's where they can be read, each GPU's otherwise), the disk and the
network.

**GPU History** (`4`) is one GPU: its utilization, with the share of time its memory was read or
written under it, its memory, its temperature, with its fan's speed under it, and its power. A fan
that never turned, or a memory activity that stayed at zero, has no chart. With several GPUs the
page opens on `GPU Overview`, which sets their utilization, memory, temperature and power side by
side, each GPU in its color; `↑` / `↓` or a click on a name go from there to one GPU, and every
chart on the page is that GPU's. The GPU picked here and the one the GPU view shows are the same.

When a tab's charts do not all fit, a line under the bar sizes says how many are above and below;
`PgUp` / `PgDn` scroll them, and on the Overview History `↑` / `↓` do too. To give the charts you
watch more room, fold the others to their title row, first on the page, with the key each panel
names on its title: on the Overview History `c` CPU, `m` memory, `t` temperature, `p` power, `i`
disk, `n` network; on the GPU History `u` utilization, `v` memory, `t` temperature, `p` power. `o`
unfolds the tab's panels, and folds stay after a restart. `s` hides the memory panel's two
pressure strips, `some` and `full`, and leaves the RAM in use; `s` again, or `o`, brings them
back.

<img src="docs/images/screenshots/workstation-overview-history.png" alt="Overview History of a two-GPU workstation in 1-minute bars: CPU, memory, GPU utilization, GPU memory, GPU temperature, GPU power with energy, disk and network, and a table of each GPU's average and peak" width="100%">

### System

The machine itself. On top, who holds its RAM, as one bar and as a chart of the last minutes, and a
bar for the temperature of each of its parts. Below, in blocks: its fans, the kernel's work, the
memory in detail, the voltages of the mainboard, the network, the drives, and what the machine is.
What it does not tell gets no row.

`h` / `l` lead to what went wrong with it: `Serious` first, then all of it by class, `Power &
crashes`, `Hardware`, `GPU` and `Programs`. dgxtop reads the system's journal for sudden stops,
kernel crashes, CPU, memory, drive, file system and PCIe errors, GPU errors, programs out of memory
or crashed, and failed services, also from before it was started. What is serious is kept for good,
the rest for 7 to 365 days; each kind says how long.

**The last minutes before a stop.** While it runs, dgxtop writes its figures to the disk every ten
seconds, and every two while the CPU or a GPU works hard: power with its peaks and jumps, load,
temperatures, voltages, clocks, limits, memory, fans and the busiest programs. After a sudden stop
the event holds the five minutes before it, and names the part the traces speak for (power supply,
wall power, mainboard, CPU, memory, GPU, drive, cooling or software) with each clue. These are hints
and no proof: a swing shorter than about 20 ms, or a voltage that dips between two readings, is not
seen. The drives' count of power losses needs root and `nvme-cli` or `smartmontools`.

`Enter` opens an event, and `y` copies all of it as JSON that explains itself, to paste to a person
or a language model. `dgxtop --events-json` prints all events that way.

### Process History

Every GPU process as a run, the running ones always on top, then the newest first: when it started,
how long it ran, its peak GPU memory and RAM, and how it ended. `Enter` opens a run: its details
stay put at the top (when it started and ended, how long it ran, its parent, working folder,
program, control group and command line, which `e` shows whole and `y` copies) above its charts;
the GPU panel, titled with each GPU's model (`GPU 0 · RTX 5080`), shows each GPU the run used: its
utilization there (`util 0`, or the GPU's own, `dev 0`,
where the driver gives none per process, as on the GB10) and its memory there (`mem 0`); past four
GPUs, the rest are in the sums (`util Σ`, `mem Σ`). `dev` is every process on that GPU together, so
while two jobs share it, both runs show their sum; the list's start and run times tell which ran at
once. What its GPUs drew, with the energy, and their temperature are the whole GPU's too, and say
so. When the
charts do not fit at a legible height they go on pages under a line that names the page, and
`↑` / `↓` turn them. `/` filters the runs by name or PID. `g` / `G` go to the top / the end of
the list. `Space` marks a run, `a` marks every ended run, and `d` deletes the marked runs, or the selected
one, after a confirmation; a run still running is kept.

<img src="docs/images/screenshots/workstation-process-history.png" alt="Process History listing GPU process runs with their start time, PID, name, GPU, runtime, peak GPU memory and RAM, GPU and CPU use and status, running or ended" width="100%">

<img src="docs/images/screenshots/workstation-process-run.png" alt="An opened run: PID, name, GPU, start, end, runtime and user, then charts of its CPU, memory, GPU utilization, GPU memory, threads and open files, disk and network" width="100%">

<sub>The run's folder, program, cgroup and command line are masked.</sub>

## Capabilities

- **Several GPUs per machine.** Tested on a DGX Spark (GB10) and on a workstation with an RTX 5080
  and an RTX 3060. Each GPU has its model beside its number (`GPU 0 · RTX 5080`) and a color of its
  own, the same in every view. The numbers are the driver's, as `nvidia-smi` shows them; CUDA counts
  the fastest GPU first unless `CUDA_DEVICE_ORDER=PCI_BUS_ID` is set, so a job's `cuda:0` may be
  another card than `GPU 0`.
- **History that lasts, in a small file.** Every second is recorded and packed to a few bits a
  value: about 2 MB a day on a workstation with two GPUs. Seconds stay for about a week, minutes
  for months and quarters of an hour for years, in one file of at most about 40 MB that survives
  restarts and reboots. Process History lists the latest 512 runs. dgxtop records while it runs.
- **Light.** Written in Rust. It reads once a second by default (`+` / `-`, down to 0.1 s), asks a GPU
  for its slow values only while you look at them and draws only what changed: about 3 % of one CPU
  core on a workstation with two GPUs, its flowing charts included. Movements are drawn at up to 60 frames a second.
- **Any terminal size.** Wide, single-column and compact layouts, down to 40×10. In a small window
  a view goes on more pages instead of leaving something out, and a line that is too long loses its
  last figure whole, never half of one. Keyboard and mouse, and four color themes.
- **Private.** No network access and no telemetry. Settings and history are files only you can
  read. Process History keeps the command lines, working folders and programs of GPU processes;
  environments are never stored.
- **Safe process actions.** Only your own processes (under `sudo`, those of the user who ran it;
  never from a plain root login), and only after a confirmation. Signals go through a pidfd to the
  process you saw selected, so a reused PID is never hit. `--read-only` turns them off.
- **Safe upgrades.** The installer verifies every download and keeps the previous version for a
  one-command rollback.

## Architecture

dgxtop is one program. Each adapter reads its part of the hardware in a thread of its own, the readings
flow down the data path, and the Manager turns them into the views the screen draws.

```mermaid
flowchart LR
    kernel["Linux kernel<br/>NVIDIA driver"] --> adapters["Adapters<br/>one thread each"]
    adapters --> collectors[Collectors]
    collectors --> state["State<br/>in memory"]
    state --> history[History]
    history --> compression["Compression<br/>every second, packed"]
    history --> store[("Store<br/>SQLite and files")]
    state --> manager[Manager]
    history --> manager
    manager --> viewer["Viewer<br/>Ratatui"]
    viewer -. keys and mouse .-> manager
    manager -. K or F9, confirmed .-> actions["Process actions<br/>pidfd"]
```

| Component | What it does |
|---|---|
| Adapters | Read the hardware: `/proc`, hwmon, thermal zones, powercap, NVML for the GPUs, network and filesystems, each in its own thread. NVML and the filesystems are asked in a child process, because a driver or a dead mount can hang. A read-only probe follows each GPU process. |
| Collectors | Work out what follows from the readings: rates from counters, one figure from several sensors, one row per process. |
| State | Holds the live snapshot and the short trends, in memory only, and picks the best source of each value. |
| History | Keeps the Overview History and the Process History, and decides what is kept and what goes. |
| Compression | Packs what was recorded, second by second, into a few bits a value, and unpacks what a chart shows. |
| Store | Reads and writes the SQLite database and files, only as it is asked. |
| Manager | One thread that says what is read, takes in what comes, applies settings, hands on what you ask for and builds the views. |
| Viewer | Draws the screens with Ratatui from the Manager's views, and turns keys and mouse clicks into commands. |
| Runtime | Runs the adapters' threads and replaces a child process that hangs or crashes; the terminal, the signals and the log. |

The [technical deep dive](https://dennysora.me/en/projects/tools/dgxtop/#architecture) on the project page
follows one sample from the kernel to the screen, then explains the adapter processes, source selection,
tiered history, Process History, GPU memory colors, safe process actions, limits and overload, and the
files on disk, each with a diagram.

<details>
<summary>Code layout</summary>

The code is a Rust workspace of eleven crates around one shared contract crate.

| Crate | Contains |
|---|---|
| `dgxtop` | The program: command line, modes, startup and wiring |
| `dgxtop-core` | Shared types: metrics, commands, views and the interfaces between components |
| `dgxtop-runtime` | The adapters' threads and child processes, the terminal, the signals, the log and the clocks |
| `dgxtop-adapters` | procfs, hwmon, thermal, powercap, NVML, network, filesystems, the process probe and process actions |
| `dgxtop-collectors` | What follows from the readings: rates, sums and the process table |
| `dgxtop-state` | The live snapshot, the best source of each value and the short trends |
| `dgxtop-history` | Overview History, Process History and what each keeps |
| `dgxtop-compression` | What was recorded, packed to a few bits a value |
| `dgxtop-store` | The SQLite database and files |
| `dgxtop-manager` | The one thread that puts it all together: schedule, settings, commands and what every view shows |
| `dgxtop-ui` | Screens, widgets and the key map |

</details>

## Usage

```bash
dgxtop                       # live monitor
dgxtop -i 0.5                # sample every 0.5 s for this run (saved settings are not changed)
dgxtop -t amber              # color theme for this run: dark, cyan, green or amber
dgxtop --no-gpu              # leave the GPUs out
dgxtop --read-only           # no process actions
sudo -H dgxtop --any-user    # K / F9 reach every user's processes, as htop does as root
dgxtop --replay demo.json    # play a recording: simulated data, read-only, nothing is kept
dgxtop --check-config        # list every setting, and what in the file does not fit
dgxtop --diagnostics-json    # version, files, and what each source finds or misses here, as JSON
dgxtop --snapshot-json       # every current metric and the GPU processes as JSON, then exit
dgxtop --snapshot-json --redact   # the same, fit to share: no host, hardware or user names
dgxtop --events-json         # what went wrong with this machine, as JSON that explains itself
dgxtop --version --verbose   # version, commit, toolchain, target, SQLite runtime
```

**Snapshot for scripts:** `--snapshot-json` reads everything twice within a third of a second, so
rates have a value, prints one JSON document on standard output and exits. It writes no file, runs
beside a running dgxtop and starts no process action. A metric that has no value is printed as
`null` with its reasons, never as 0, and command lines are left out. For example,
`dgxtop --snapshot-json | jq '.processes'`.

A snapshot names the host, the GPU's UUID, mount points, network interfaces, and each GPU process
with its name and its owner's login name. To paste one into an issue or a chat, add `--redact`:
the host's name and id, GPU UUIDs and serial numbers, mount points and other paths, interface
names, and the processes' names and login names are taken out, and every figure stays. A GPU is
then `GPU-redacted-0` wherever it was named, so each metric and process still points at its GPU;
the document says `"redacted": true`.

**Events for a person or a language model:** `--events-json` prints every event with its last
minutes, its clues and the system's own lines, and how to read them. It runs beside a running
dgxtop, or reads the journal alone where dgxtop kept nothing yet. Those lines can name users,
programs and addresses: read them before you share them.

**CPU power and total power:** run dgxtop with `sudo` to read CPU power counters that require
root access. Linux powercap/RAPL energy counters are usually root-only; without access, CPU
power and the CPU + GPU total stay hidden even when GPU power is available.

```bash
sudo -H "$HOME/.local/bin/dgxtop"  # installed with the installer above
sudo -H ./target/release/dgxtop   # built from source; run from the repository directory
```

The hardware and driver must still expose CPU power data, and every GPU must report its power
for the total to appear. `sudo` cannot provide missing sensors. With default paths, these commands
use root's configuration and history. Process termination (`K` / `F9`) acts for the user who ran
`sudo`: it reaches that user's processes only, never root's or another user's, and a root session
started without `sudo` cannot terminate processes. `--any-user` lifts that for one run, as `htop` run
as root does: `K` / `F9` reach any process the OS lets root signal, root's, other users' and containers' too,
while PID 1 and dgxtop's own processes stay protected and the header shows `ANY-USER`.

`--config` and `--state-dir` take absolute paths for the configuration file and the state
directory. Command-line values override saved settings only for the current run.

Each panel names its own keys at the right of its title, and a view with pages names the keys
turning them on the line above the pages; the footer keeps the global ones. On a
keyboard without arrow keys, `h` / `j` / `k` / `l` stand in for `←` / `↓` / `↑` / `→`, `Ctrl-U` /
`Ctrl-D` for `PgUp` / `PgDn`, and `<` / `>` for `Home` / `End`.

| Key | Action |
|---|---|
| `1`–`7`, `Tab`, `Shift-Tab` | Overview, GPU, Overview History, GPU History, System, Process History, Settings (`F2` too) |
| `0` | The live view: every GPU in large digits, to be read from across the room (`0`, `Esc` or a view's key leads back) |
| `q`, `Ctrl-C` | Quit (`q` is text while typing a filter; `Ctrl-C` always quits) |
| `+` / `-` | Faster / slower sampling |
| `j`/`k`, arrows, `PgUp`/`PgDn` (`Ctrl-U`/`Ctrl-D`), `Home`/`End` (`<`/`>`) | Move the selection in the Overview and Settings |
| `c` | Show or hide the CPU sensors and per-core bars (or click the CPU panel) |
| `i` / `n`, `o` | Fold the Overview's disk I/O / network panel to one row, or unfold every panel (kept after a restart) |
| `[` / `]` | Scroll the GPU processes of the memory panel; in the history views and an opened run: earlier / later (a wheel turned sideways too) |
| Click on a history chart, `Esc` | Look closer at the time under the mouse; back to the present |
| `z` | Show the GPU processes alone on the whole Overview, or everything again (`Esc` too) |
| `s` / `r` | Next sort column / reverse order |
| `g` | Cycle the GPU filter (all GPUs → each GPU) |
| `/` | Filter processes, or Process History's runs, by name or PID (`Enter` applies, `Esc` clears; `Ctrl-B`/`Ctrl-F`/`Ctrl-A`/`Ctrl-E` move the cursor) |
| `K` / `F9` | Stop the selected process with SIGTERM / SIGKILL (asks for confirmation) |
| `f`, `Esc` | Open the run that the message in the last row is about; hide the message |
| `y`/`Enter`, `n`/`Esc` | Answer the question: do it / leave it |
| `h`/`l`, `←`/`→` | Previous / next GPU in the GPU view; previous / next bar size in the history views (also `W` / `w`) |
| `k`/`j`, `↑`/`↓` | Previous / next page in the GPU view and of an opened run's charts; previous / next run in the Process History list; `GPU Overview` and each GPU in the GPU History; scroll the Overview History's charts when they do not all fit |
| `PgUp`/`PgDn`, `Ctrl-U`/`Ctrl-D` | Previous / next page in the GPU view and of an opened run's charts; scroll the Overview History's or the GPU History's charts when they do not all fit |
| `g`/`Home`/`<`, `G`/`End`/`>` | Top / end of the Process History list; first / last page of an opened run's charts and in the GPU view; first / last charts in the Overview History and the GPU History |
| `c`/`m`/`t`/`p`/`i`/`n`, `o` | Fold an Overview History panel to its title row (CPU, memory, temperature, power, disk, network), or unfold them all (kept after a restart) |
| `u`/`v`/`t`/`p`, `o` | Fold a GPU History panel to its title row (utilization, memory, temperature, power), or unfold them all (kept after a restart) |
| `s` | Hide / show the pressure strips (`some`, `full`) of the Overview History's memory panel (kept after a restart) |
| `Enter` | Open or close the selected run in Process History |
| `h`/`l`, `j`/`k`, `Enter`, `y` | In System: previous / next page; select an event, open or close it, copy it as JSON |
| `e` / `y` | Show the whole command line of the opened run / copy it (OSC 52) |
| `Space` | Mark or unmark the selected run in Process History |
| `h`/`l`, `←`/`→`, `Space` | In Settings: the value before / after the one the selected setting has; the next one, round and round |
| `a` | Mark every ended run in Process History, or unmark them all (`Esc` drops the marks) |
| `d`, `Delete` | Delete the marked runs, else the selected run, from Process History (asks for confirmation; a running run is kept) |

## Configuration and files

| Purpose | Location |
|---|---|
| Configuration, and the folded panels | `$XDG_CONFIG_HOME/dgxtop/v2/config.json` (`~/.config/dgxtop/v2/config.json`) |
| Overview History, GPU History and Process History (at most about 40 MB) | `$XDG_STATE_HOME/dgxtop/v2/recorded.sqlite3` (`~/.local/state/...`) |
| What went wrong with the machine, and its last 15 minutes | `$XDG_STATE_HOME/dgxtop/v2/events.sqlite3` |
| Log file and instance lock | `$XDG_STATE_HOME/dgxtop/v2/dgxtop.log`, `instance.lock` |

Directories are created `0700` and files `0600`. When the history is full, the oldest data gives way
first: of a week ago the seconds go and the minutes stay; in Process History, the ended runs seen
longest ago. dgxtop deletes none of these files. A database it cannot use, damaged or of another
format, is set aside as `<name>.unusable` (the latest one is kept) and a new one is started. What
versions up to 2.7 recorded, in `history_tiers.sqlite3`, `process_history.sqlite3`,
`history.sqlite3` and `process_recent.json`, goes into the new file once, and those then end in
`.before-3`; an `audit.sqlite3`, the log of process actions up to 2.7.0, is no longer used and stays
where it is.

`config.json` needs to name only what differs from the defaults; `dgxtop --check-config` lists every
setting. A name dgxtop does not know is skipped, and a value that does not fit is told, with the
default that holds instead. What an earlier version saved still counts; its file is kept as
`config.json.before-3` when the first change is saved, and one that cannot be read as
`config.json.unusable`. The file of dgxtop v1, `~/.config/dgxtop/config.json`, is neither read nor
changed.

## License

Apache-2.0. See [LICENSE](LICENSE).

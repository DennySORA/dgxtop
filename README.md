<div align="center">

# dgxtop

**See what your GPUs do, what they did last night, and why the machine died.**

A terminal monitor for NVIDIA GPUs on Linux, made for DGX Spark and at home on any workstation.

[繁體中文](docs/README.zh-TW.md) · [日本語](docs/README.ja.md) · [Project page](https://dennysora.me/en/projects/tools/dgxtop/) · [Releases](https://github.com/DennySORA/dgxtop/releases)

[![Release](https://img.shields.io/github/v/release/DennySORA/dgxtop)](https://github.com/DennySORA/dgxtop/releases/latest)
[![CI](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml/badge.svg)](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

<img src="docs/images/tour.gif" alt="A tour of dgxtop on a workstation with two GPUs: the live view in large digits, the Overview, the GPU view, both histories, the Process History with an opened render, and the System view" width="100%">

<sub>Half a minute with dgxtop on a workstation with two GPUs, at its everyday work.</sub>

</div>

Most monitors show the present and forget it. dgxtop also **remembers**: every second of every GPU,
every GPU job from start to end, and the hours around each problem.

- **Who holds my GPU memory?** Every job has its own color, the same in every bar, chart and list.
- **What happened to last night's training?** Open its run: how long it ran, how it ended, and its
  charts second by second.
- **What went wrong on this machine?** dgxtop collects the errors from the system's log by itself,
  sorts them and says in plain words what each one means.
- **Why did the machine turn off?** dgxtop keeps a flight recorder and names the parts to suspect.
- **Does it cost much?** About 3 % of one CPU core and 75 MB of RAM, with two busy GPUs.

**New in 3.0:** a new interface that glides instead of jumping, the live view, a history of every
second, an error log that collects itself, the flight recorder for crashes, GPUs side by side, voltages, RAM modules and fans, quiet
messages, and an engine rebuilt to stay light. [All that changed](docs/releases/v3.0.0.md)

## Install

**Ubuntu, Debian and DGX OS**, with updates through `apt`:

```bash
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop-archive-keyring.gpg -o /etc/apt/keyrings/dgxtop-archive-keyring.gpg
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop.sources -o /etc/apt/sources.list.d/dgxtop.sources
sudo apt update && sudo apt install dgxtop
```

**Fedora, RHEL, Rocky and AlmaLinux** (`yum` works the same):

```bash
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop.repo -o /etc/yum.repos.d/dgxtop.repo
sudo dnf install dgxtop
```

**openSUSE:**

```bash
sudo zypper addrepo https://dennysora.github.io/dgxtop/dgxtop.repo
sudo zypper install dgxtop
```

**Any other Linux**, without root:

```bash
curl -fsSL https://raw.githubusercontent.com/DennySORA/dgxtop/main/install.sh | bash
```

Then type `dgxtop`.

It runs on x86_64 and aarch64 with glibc 2.34 or newer: Ubuntu 22.04, Debian 12, RHEL 9 and later,
and WSL 2. GPU values need the NVIDIA driver; without one, the CPU, memory, disks and network still
show. The script checks what it downloads and keeps the version before: `./install.sh --rollback`
brings it back, and `bash -s -- --version v3.0.0` takes a certain one. If you change from the script
to a package, delete `~/.local/bin/dgxtop`, or that one may still start.

<details>
<summary>How do I know a package is genuine?</summary>

These are the author's own repositories, not those of your distribution. The packages hold the same
binaries as the [releases](https://github.com/DennySORA/dgxtop/releases), which GitHub Actions builds
from this source. They are signed with one key, and your package manager refuses what does not carry
its signature. The key's fingerprint is

`22ED 169B 416D 4E46 7B17  CEEE 320C F4AC 75B8 4A1D`

and this shows the one that is served:

```bash
curl -fsSL https://dennysora.github.io/dgxtop/rpm/dgxtop.asc | gpg --show-keys --fingerprint
```
</details>

<details>
<summary>Build it yourself</summary>

```bash
git clone https://github.com/DennySORA/dgxtop.git
cd dgxtop
cargo build --release --locked
./target/release/dgxtop
```

Rust 1.100.0 is pinned by `rust-toolchain.toml`.
</details>

## The first minute

| Press | You get |
|---|---|
| `1` … `7` | The seven views, from left to right |
| `0` | The live view, to be read from across the room |
| `Enter` | More about what is selected |
| `Esc` | Back |
| `q` | Quit |

The rest you need not learn: every panel names its own keys at its top right corner, and the mouse
works too. Click a tab, a row or a point in a chart.

## What you can do with it

### See everything at once · `1`

<img src="docs/images/overview.png" alt="Overview of a workstation: CPU and memory, an RTX 5080 at 99 % and an RTX 3060, disks, network and the GPU processes in their colors" width="100%">

Every GPU with its load, memory, temperature, power, clock and fan; below them the disks, the network
and every process on a GPU. The processes have the names people know them by:
`python -m vllm.entrypoints.openai.api_server` is `vllm.api_server`, not `python3`.

- `s` sorts the processes, `/` finds one by name or PID, `g` shows one GPU only, `z` gives them the
  whole screen.
- `K` asks a process to end and `F9` kills it, always after a question. `--read-only` turns both off.
- `c` opens every CPU core.

### Read it from across the room · `0`

<img src="docs/images/live.gif" alt="The live view with two GPUs: 99 % and 0 % in large glowing digits, and the last minutes as a skyline before northern lights" width="100%">

Large digits, the job that holds the most memory, and the last minutes as a skyline. The northern
lights grow with the load.

### Go back in time · `3` and `4`

<img src="docs/images/gpu-history.png" alt="GPU History with GPU Overview: utilization, memory, temperature and power of two GPUs side by side" width="100%">

One bar can be a second or a day. `←` / `→` change that, `[` / `]` go earlier and later, a click on a
chart looks closer, and `Esc` returns to now. `4` is about the GPUs, side by side or one at a time;
`3` is about the whole machine: CPU, memory, every temperature, power with its energy, disk and
network.

<img src="docs/images/overview-history.png" alt="Overview History of a workstation: CPU, memory, four temperatures, total and CPU power with energy, disk and network over more than an hour" width="100%">

Seconds stay for about a week, minutes for months, quarters of an hour for years. These histories
share a file of at most about 40 MB. The flight recorder has a separate file. dgxtop records while it runs.

### Find out how a job ended · `6`

<img src="docs/images/run.png" alt="An opened run of a render job: when it started, its command, and charts of its CPU, memory, GPU, power, temperature, threads, files, disk and network" width="100%">

Every process that touched a GPU is a run in this list: when it started, how long it took, its peak
memory, and its end: a clean exit, an error code, a signal, out of memory, an error of the GPU, or a
restart of the machine. `Enter` opens it with its command and charts. `e` shows the whole command and
`y` copies it. `Space` marks runs and `d` deletes them.

### Have every error collected · `5`

<img src="docs/images/errors.png" alt="The page Serious of a workstation: seven sudden stops and a drive error with their dates, and below them the suspects and clues of the selected one" width="100%">

<sub>The real record of a workstation, found in its system log. The log lines below it are cut off.</sub>

You no longer search `journalctl` and `dmesg` yourself. dgxtop reads the system's log, picks out what
matters, sorts it into pages (`h` / `l`) and keeps it, also after the system has thrown its own log
away:

| Page | What it collects | Kept |
|---|---|---|
| `Power & crashes` | Sudden stops, kernel crashes, standstills | for good |
| | Proper restarts | 365 days |
| `Hardware` | Errors of the CPU, memory, drives and file systems, voltages out of range | for good |
| | Corrected PCIe errors, a CPU that got too warm | 90 days |
| `GPU` | Failures of the GPU itself | for good |
| | Errors of a program on the GPU, a GPU held back by heat or power | 90 days |
| `Programs` | Out of memory | for good |
| | Crashed programs and failed services | 30 days |
| | Other errors of the kernel | 7 days |

`Serious` gathers all that is kept for good. The same error within an hour is one row with a count.
`Enter` opens a row: what it means, when it began and ended, and the original log lines.

It also finds what happened while dgxtop was closed, and before it was installed, as far back as the
system's log goes. Linux shows that log to root and to the groups `adm` and `systemd-journal`.

**Export a problem.** `y` copies one event as JSON and `dgxtop --events-json` lists all events.
Use a problem's `number` with `dgxtop --incident-json NUMBER` in the same state directory to stream
the event, every recorded sample in its time range and a count of gaps.

### Replay the hours around a problem · `5` then `t`

On **System → Machine**, press `t` for the last **24 hours**. Select a problem in an event list
and press `t` for **six hours before and six hours after**. For repeated errors the range runs from
six hours before the first to six hours after the last. For a sudden stop it extends six hours
past the next boot. An orderly restart alone saves no extra readings.

At startup dgxtop checks the log, keeps the readings it still has and resumes recording.
Time with the machine or dgxtop off stays blank. Overlapping events share the same samples,
which stay available as long as any of those events is kept.

Use `a` to fit the captured span. Zoom to an hour or less for individual samples.
Compare disk throughput, IOPS, queue depth and wait time with CPU, memory and I/O pressure.
These readings describe the machine as a whole.

**Events file** shows the size of the database. **Recent samples** estimates one day's worth of
stored readings at the recent rate, excluding indexes and transaction logs. Actual disk writes
can be higher.

### Find out why the machine died · `5`

<img src="docs/images/sudden-stop.png" alt="A sudden stop opened: suspect power supply, then wall power or mainboard; seven clues; and three and a half minutes of power, load, voltages and temperatures before it" width="100%">

<sub>A rehearsal: the readings are real ones of this workstation, the power cut was staged.</sub>

dgxtop saves key readings such as power peaks, voltages and temperatures every ten seconds,
every two under load. A fuller snapshot with the busiest programs follows every minute, every ten
seconds under load. Open a sudden stop with `Enter` for a separate summary of up to five minutes
before it and **the parts to suspect**, each with its reason. These can include the power supply,
wall power, mainboard, CPU, memory, GPU, drive, cooling or software. Press `t` for the full timeline.

> The suspects are hints, not proof. A swing shorter than about 20 ms, or a voltage that dips
> between two readings, is not seen.

### Know your hardware · `2` and `5`

<img src="docs/images/gpu.png" alt="GPU view of an RTX 5080: state, engines, activity of the shaders, clocks, memory, PCIe, thermal limits, power, CUDA, driver and firmware" width="100%">

`2` shows all a GPU tells about itself: why its clocks are held back and for how long, what its
shaders work on, PCIe, limits, fans, CUDA, driver and firmware.

<img src="docs/images/system.png" alt="System view: who holds the RAM, nine temperatures, fans, seven voltages, kernel, drives, network and the machine" width="100%">

`5` opens on the rest of the machine: who holds the RAM, every temperature, fan and voltage it
reports, the drives and the connections. What your hardware does not report gets no empty row.

### Hear about it only when it matters

One quiet line at the foot of the screen, no pop-ups and no sound:

- heat or the power supply slows a GPU down, or the driver reports an error of it, in plain words;
- a long job stands still but still holds its GPU memory;
- RAM, GPU memory or a disk is full within hours at this pace;
- a long run failed, or the machine had stopped suddenly.

`Esc` hides it, `f` opens the run it is about.

## Made for DGX Spark

<img src="docs/images/dgx-spark.png" alt="Overview of a DGX Spark: the unified memory split into the system and three GPU jobs, and the GB10 at 96 %" width="100%">

The CPU and the GPU of a DGX Spark share one memory, so a plain "VRAM" figure misleads. dgxtop splits
that memory into the system and each GPU job, and shows what is left. It knows the GB10's core
clusters, both fans, NVLink-C2C and the DGX release, and comes as a native aarch64 build.

## All keys

<details>
<summary>Show the table</summary>

| Key | What it does |
|---|---|
| **Everywhere** | |
| `1`–`7`, `Tab`, `Shift-Tab` | Overview, GPU, Overview History, GPU History, System, Process History, Settings (also `F2`) |
| `0` | The live view |
| `+` / `-` | Read more or less often, from ten times a second to once a minute |
| `f`, `Esc` | Open what the message at the foot is about; hide it |
| `q`, `Ctrl-C` | Quit |
| `h` `j` `k` `l` | The arrow keys, for keyboards without them |
| **Overview** | |
| `↑` / `↓`, `Enter` | Select a process; open its run |
| `s` / `r` | Sort by the next column; the other way round |
| `g`, `/` | One GPU only; find by name or PID |
| `K` / `F9` | End (SIGTERM) or kill (SIGKILL) the process, after a question |
| `c`, `i`, `n`, `o` | CPU cores; fold the disks or the network; unfold all |
| `z` | The processes on the whole screen |
| **GPU** | |
| `←` / `→`, `↑` / `↓` | Another GPU; another page |
| **Overview History, GPU History** | |
| `←` / `→` | Shorter or longer bars |
| `[` / `]`, click, `Esc` | Earlier or later; look closer; back to now |
| `↑` / `↓` | In GPU History: all GPUs, or one |
| `c` `m` `t` `p` `i` `n` / `u` `v` `t` `p`, `o` | Fold a panel; unfold all |
| `s` | In Overview History: memory pressure |
| **System** | |
| `←` / `→` | Machine, Serious, Power & crashes, Hardware, GPU, Programs, Timeline |
| `↑` / `↓`, `Enter`, `y` | Select an event; open it; copy it for a person or an AI |
| `t` | Replay the last 24 hours from Machine or the hours around the selected problem |
| **Timeline** | |
| `a` | Fit the available readings to the chart |
| `z` / `Z`, click a chart | Zoom in or out, or zoom in where you click |
| `[` / `]`, `,` / `.` | Pan earlier or later, move the cursor |
| `Enter`, `r`, `Esc` | Inspect a reading, reset the range, go back |
| **Process History** | |
| `↑` / `↓`, `g` / `G`, `/` | Select; first or last; find |
| `Enter`, `e`, `y` | Open the run; its whole command; copy that |
| `Space`, `a`, `d` | Mark; mark every ended run; delete, after a question |
| **Settings** | |
| `↑` / `↓`, `←` / `→` | Select a setting; change it. It applies at once and is kept |

</details>

## On the command line

```bash
dgxtop -i 0.5                    # read twice a second, this time
dgxtop -t amber                  # colors: dark, cyan, green or amber
dgxtop --read-only               # processes cannot be ended
dgxtop --events-json             # what went wrong with this machine, for a person or an AI
dgxtop --incident-json NUMBER    # all readings around a problem listed by --events-json
dgxtop --snapshot-json           # every value once, for scripts
dgxtop --snapshot-json --redact  # the same without names and ids, fit to share
dgxtop --help                    # the rest
```

**Run it as root to see more.** Linux lets only root read the power of most CPUs, and how often a
drive lost its power (this also needs `nvme-cli` or `smartmontools`): `sudo -H dgxtop`, or
`sudo -H ~/.local/bin/dgxtop` after the script. `K` and `F9` still reach only your own processes,
unless you add `--any-user`.

## Good to know

- **Does it send anything?** No. dgxtop uses no network and has no telemetry. Its files are on your
  machine and only you can read them. They hold the command lines of GPU processes and lines of the
  system's log, so review the output of `--events-json` and `--incident-json` before sharing.
- **Which machines is it tested on?** A DGX Spark (GB10), and a workstation with an RTX 5080 and an
  RTX 3060. More GPUs should work, but nobody has tested them here yet: please tell how it goes.
- **AMD or Intel GPUs?** No. [nvtop](https://github.com/Syllo/nvtop) shows those.
- **How small may the window be?** 40×10. Small windows get more pages, not less content.
- **Does it need to run all the time?** To record, yes. Leave it in `tmux`.

<details>
<summary>Files</summary>

| What | Where |
|---|---|
| Settings | `~/.config/dgxtop/v2/config.json` |
| Histories | `~/.local/state/dgxtop/v2/recorded.sqlite3` |
| Events, the last 24 hours and readings around problems | `~/.local/state/dgxtop/v2/events.sqlite3` |
| Log | `~/.local/state/dgxtop/v2/dgxtop.log` |

`XDG_CONFIG_HOME` and `XDG_STATE_HOME` are followed. The records of version 2 are taken over at the
first start, and its files are kept with the ending `.before-3`.
</details>

The pictures were taken on real machines. Names of users, hosts, drives and some programs, paths and
serial numbers were replaced.

## Help and contribute

Something is wrong, or a value is missing on your GPU?
[Open an issue](https://github.com/DennySORA/dgxtop/issues) with the output of
`dgxtop --snapshot-json --redact`. How dgxtop works inside is told on the
[project page](https://dennysora.me/en/projects/tools/dgxtop/#architecture).

[Apache-2.0](LICENSE)

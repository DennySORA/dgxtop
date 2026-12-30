<div align="center">

# dgxtop

**See what your GPUs do, what they did last night, and why the machine died.**

A terminal monitor for NVIDIA GPUs on Linux, made for DGX Spark and at home on any workstation.

[繁體中文](docs/README.zh-TW.md) · [日本語](docs/README.ja.md) · [Project page](https://dennysora.me/en/projects/tools/dgxtop/) · [Releases](https://github.com/DennySORA/dgxtop/releases)

[![Release](https://img.shields.io/github/v/release/DennySORA/dgxtop)](https://github.com/DennySORA/dgxtop/releases/latest)
[![CI](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml/badge.svg)](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

<img src="docs/images/tour.gif" alt="A tour of dgxtop on a workstation with two GPUs: the live view in large digits, the Overview, the GPU view, the System view with its load, its temperatures and its errors, the GPU History, and the Process History with an opened render" width="100%">

<sub>Half a minute with dgxtop on a workstation with two GPUs, at its everyday work. The bar at the foot shows each key as it is pressed.</sub>

</div>

Most monitors show the present and forget it. dgxtop also **remembers**: every second of every GPU,
every GPU job from start to end, and the hours around each problem.

- **Who holds my GPU memory?** Every job has its own color, the same in every bar, chart and list.
- **What happened to last night's training?** Open its run: how long it ran, how it ended, and its
  charts second by second.
- **What went wrong on this machine?** dgxtop collects the errors from the system's log by itself,
  sorts them and says in plain words what each one means.
- **Why did the machine turn off, or the GPU hang?** dgxtop keeps a flight recorder. It names the
  program and the driver function that stood still, what was different just before, and the parts to
  suspect.
- **Does it cost much?** About 3 % of one CPU core and 75 MB of RAM, with two busy GPUs.

**New in 3.4:** **System** tells when the machine was busy and why, on one view instead of two, and a time
you pick holds on every page with charts. The number keys moved. [All that changed](docs/releases/v3.4.0.md)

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
| `1` … `6` | The six views, from left to right |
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

<img src="docs/images/processes.gif" alt="The list of GPU programs at work: it takes the whole screen, is sorted by GPU and by CPU use, kept to one GPU and searched by name; then a program is chosen, and dgxtop asks before it ends it" width="100%">

<sub>`z` the whole screen · `s` sort · `g` one GPU · `/` find by name · `K` end a program, after a question</sub>

### Read it from across the room · `0`

<img src="docs/images/live.gif" alt="The live view with two GPUs: 99 % and a few percent in large glowing digits, and the last minutes as a skyline before northern lights" width="100%">

Large digits, the job that holds the most memory, and the last minutes as a skyline. The northern
lights grow with the load.

### Go back in time · `3` and `4`

<img src="docs/images/system-load.png" alt="The Load page of the System view: nearly two hours of charts for the CPU, who holds the memory and how long tasks waited for it, the power of the machine with its energy, how busy three drives are with what the busiest one reads and writes, and the network; beside them the memory in detail, each drive and each interface" width="100%">

`3` tells when the machine was busy, and with what: the CPU, who held the memory, the power with its
energy, the drives and the network. `→` leads to the next page, how warm each part was and how fast
the fans turned. `4` is about the GPUs, side by side or one at a time (`←` / `→`).

<img src="docs/images/gpu-history.png" alt="GPU History with GPU Overview: utilization, memory, temperature and power of two GPUs side by side" width="100%">

One bar can be a second or a day. `Shift` with `←` / `→` changes that, `[` / `]` go earlier and later,
a click on a chart looks closer, and `Esc` returns to now. A time you pick holds on both.

<img src="docs/images/history.gif" alt="Going back in time: longer bars, a click on a peak of the CPU, an earlier time, then the temperatures and the GPUs of that same time, and back to now" width="100%">

<sub>`3` System · `Shift`+`→` longer bars · click a peak · `[` earlier · `→` and `4` the same time on other pages · `Esc` back to now</sub>

Seconds stay for about a week, minutes for months, quarters of an hour for years. These histories
share a file of at most about 40 MB. The flight recorder has a separate file. dgxtop records while it runs.

### Find out how a job ended · `5`

<img src="docs/images/run.png" alt="An opened run of a render job: when it started, its command, and charts of its CPU, memory, GPU, power, temperature, threads, files, disk and network" width="100%">

Every process that touched a GPU is a run in this list: when it started, how long it took, its peak
memory, and its end: a clean exit, an error code, a signal, out of memory, an error of the GPU, or a
restart of the machine. `Enter` opens it with its command and charts. `e` shows the whole command and
`y` copies it. `Space` marks runs and `d` deletes them.

<img src="docs/images/run.gif" alt="Finding a run: the list of every program that used a GPU is searched for blender, a run is opened, its bars become seconds, and the next page shows more of its charts" width="100%">

<sub>`5` Process History · `/` find by name · `Enter` open a run · `Shift`+`→` other bars · `↓` more charts · `Esc` back</sub>

### Have every error collected · `3`

<img src="docs/images/errors.png" alt="The page GPU and driver of a workstation: nine troubles by day with how often each happened, those of NVIDIA's driver marked, and below them a chart of each day. Beside the list stands the selected one with the driver's own lines, the versions and the words to search for" width="100%">

<sub>The real record of a workstation, found in its system log.</sub>

You no longer search `journalctl` and `dmesg` yourself. dgxtop reads the system's log, picks out what
matters, sorts it into pages (`←` / `→`) and keeps it, also after the system has thrown its own log
away:

| Page | What it collects | Kept |
|---|---|---|
| `Crashes & hangs` | Sudden stops, kernel crashes, standstills | for good |
| `GPU & driver` | Failures of the GPU itself | for good |
| | Errors of the driver, errors of a program on the GPU, a GPU held back by heat or power | 90 days |
| `Hardware & kernel` | Errors of the CPU, memory, drives and file systems, voltage alarms, changes to CPU and GPU power limits | for good |
| | Corrected PCIe errors, a CPU that got too warm | 90 days |
| | Other errors of the kernel | 30 days |
| `Apps & services` | Out of memory | for good |
| | Crashed programs and failed services | 30 days |

The number beside a page says how many troubles wait there: red when the machine or a part of it failed
in the last 7 days, amber for the rest of these days, gray for what is older. The list stands at the
left. At the right is all about the selected one: what it means, the parts to suspect, the lines of the
log that tell something, the versions, the words to search for and where to report it. Every part of
the machine has one color wherever it is named, and failures are red in every sentence.

The same trouble again and again is one row with `×N`, its first and its last time. `[` / `]` go through
them one by one. The strip below the list shows the days on which they came. `◆` marks what NVIDIA's
driver is part of, and `Enter` gives the selected trouble the whole screen.

It also finds what happened while dgxtop was closed, and before it was installed, as far back as the
system's log goes. Linux shows that log to root and to the groups `adm` and `systemd-journal`.

**Hand it all over.** `e`, or **Settings → Error report**, writes everything about the machine's
errors into one package in `~/dgxtop-reports`, as a folder and as a `.tar.gz`: a readme that begins
with the troubles and their clues, every event, and for each serious one the log of the kernel and of
the system around it with all readings as a table. It is written for somebody who has never seen the
machine, a person or an AI. `dgxtop --export-report` does the same from a script.

`y` copies one event as JSON and `dgxtop --events-json` lists all events. Use a problem's `number`
with `dgxtop --incident-json NUMBER` in the same state directory to stream the event, every recorded
sample in its time range and a count of gaps.

### Replay the hours around a problem · `3` then `t`

<img src="docs/images/replay.gif" alt="Replaying a standstill: from the list of troubles to the hours around it, closer and closer until the readings of both GPUs stop while the CPU goes on, and then everything that was read at one moment as tables" width="100%">

<sub>`↓` choose a problem · `t` the timeline · `a` fit · `Shift`+`←` look closer · click a moment · `Enter` everything read then</sub>

On **System → Load** or **Machine**, press `t` for the last **24 hours**. Select a problem in an event list
and press `t` for **six hours before and six hours after**, or up to now. For repeated errors the range
runs from six hours before the first to six hours after the last. For a sudden stop it extends six
hours past the next boot. An orderly restart alone saves no extra readings.

What moved is drawn: power, voltages, load, temperatures, fans, memory, waiting and drives, each under
its own title. What held is told in words under **Held steady**. The troubles of that time stand beside
the charts. `Enter` opens everything that was known at the cursor as tables, the GPUs beside each
other and a row for each CPU, drive, file system and network.

At startup dgxtop checks the log, keeps the readings it still has and resumes recording.
Time with the machine or dgxtop off stays blank. Overlapping events share the same samples,
which stay available as long as any of those events is kept.

Use `a` to fit the captured span. Zoom to an hour or less for individual samples.
Compare disk throughput, IOPS, queue depth and wait time with CPU, memory and I/O pressure.
These readings describe the machine as a whole.

**events file** is the size of the database, followed by about how much a day of readings takes at the
recent rate, without indexes and transaction logs. Actual disk writes can be higher.

### Find out why the GPU hung or the machine died · `3`

<img src="docs/images/standstill.png" alt="A standstill opened: blender is stuck in a function of NVIDIA's driver for ten minutes and six programs wait; who called it, the suspects software and drive with nine clues, and charts of the five minutes before: power, voltage, load, temperature, memory and the busiest programs" width="100%">

<sub>A real case: a program hung in the driver of a GPU, and the machine had to be restarted.</sub>

dgxtop saves key readings such as power peaks, voltages and temperatures every ten seconds,
every two under load. A fuller snapshot with the busiest programs follows every minute, every ten
seconds under load. When something goes wrong it puts them beside what the system wrote:

- **Where it stands still.** The program, the function of the driver or the kernel it is stuck in, who
  called that, and which programs only wait for it.
- **What was different.** Whether the memory of a GPU was full and how rarely it is, which programs had
  just come, errors of the driver before it, and readings that are hardly ever reached.
- **The parts to suspect**, each with its reason: power supply, wall power, mainboard, CPU, memory, GPU,
  drive, cooling or software.
- **How to go on.** The versions of driver and kernel, the words to search for and where to report it,
  so a trouble that nobody has seen before can be looked into as well.

Press `t` for the full timeline. Open a sudden stop to see which programs and loads it shared
with earlier stops. Resets after a hang or a kernel crash are compared separately. Older events
can lack readings. The comparison tells you how many stops had enough information.

### Follow the power, now and over days · `3` then `p`

<img src="docs/images/power.gif" alt="Following the power: the last 30 seconds of the CPU and two GPUs, held still and gone through reading by reading, then minutes with the energy they took, a click that looks closer, and back" width="100%">

<sub>`p` power · `Enter` hold still · `,` one reading back · `Shift`+`→` longer · click a chart to look closer · `Esc` back</sub>

**Power** shows the last 30 seconds of every part and voltage. `Shift+→` goes on into the recorded
hours and days with the bar sizes of the other charts, and `Shift+←` comes back. A time you picked on
another page is shown here at once. Beside the charts stand the energy each part used and how near its peak
came to the power limit that held at that time.

Open a stop with a saved trace and press `p` for its last seconds. Each device has its own scale.
Click a peak or a voltage change to see the readings there and what every other part read last before
it. Dots mark gaps. Their peaks can happen at different times.

- The CPU and the board are polled independently about every 50 ms. Package power is the mean
  over the actual interval shown. Board sensors can refresh much more slowly. The trace keeps
  each named rail, its range and any alarms the chip reports.
- GPU readings keep the driver's timestamps down to microseconds. An idle card may supply few
  readings. When the stream stays empty, dgxtop tries the timestamped instant power field
  and labels those readings. A stalled driver leaves a gap while the other parts keep recording.
- Where available, CPU and GPU limits are read about once a second. **Hardware & kernel**
  keeps the previous and new settings, observation times and nearby local journal entries.
  A nearby command or device handoff alone cannot establish what caused a change.

The recorder runs only while dgxtop monitors this machine. With disk history enabled it syncs
short batches about every 100 ms. On the next boot it attaches the last available window to
the stop. A power cut can still lose the last batch, and a dip between sensor updates can go
unseen. These readings cannot establish the cause of an electrical failure by themselves.

`y` copies the trace as JSON. For terminals that reject large clipboard messages, the local
report also includes `power.json` from this boot and the saved traces in `events.json`.

### Know your hardware · `2` and `3`

<img src="docs/images/gpu.png" alt="GPU view of an RTX 5080: state, engines, activity of the shaders, clocks, memory, PCIe, thermal limits, power, CUDA, driver and firmware" width="100%">

`2` shows all a GPU tells about itself: why its clocks are held back and for how long, what its
shaders work on, PCIe, limits, fans, CUDA, driver and firmware.

<img src="docs/images/system-machine.png" alt="The Machine page of the System view: nearly two hours of seven temperatures and five fans, and beside them the counts of the kernel, the mainboard, the processor and the system" width="100%">

**Machine**, the second page of `3`, shows every temperature and fan your machine reports, what the
kernel counts, and which board, processor and system it is. Right after the first start the charts
begin with bars of seconds, so there is something to see at once. What your hardware does not report
gets no empty row.

### Hear about it only when it matters

One quiet line at the foot of the screen, no pop-ups and no sound:

- heat or the power supply slows a GPU down, or the driver reports an error of it, in plain words;
- a long job stands still but still holds its GPU memory;
- RAM, GPU memory or a disk is full within hours at this pace;
- a long run failed, or the machine had stopped suddenly.

`Esc` hides it, `f` opens the run it is about.

## Made for DGX Spark

<img src="docs/images/dgx-spark.png" alt="Overview of a DGX Spark: the unified memory split into the system and two GPU jobs, and the GB10 at 96 %" width="100%">

The CPU and the GPU of a DGX Spark share one memory, so a plain "VRAM" figure misleads. dgxtop splits
that memory into the system and each GPU job, and shows what is left. It knows the GB10's core
clusters, both fans, NVLink-C2C and the DGX release, and comes as a native aarch64 build.

## All keys

<details>
<summary>Show the table</summary>

| Key | What it does |
|---|---|
| **Everywhere** | |
| `1`–`6`, `Tab`, `Shift-Tab` | Overview, GPU, System, GPU History, Process History, Settings (also `F2`) |
| `0` | The live view |
| `+` / `-` | Read more or less often, from ten times a second to once a minute |
| `f`, `Esc` | Open what the message at the foot is about; hide it |
| `q`, `Ctrl-C` | Quit |
| `←` / `→` | The one beside: another GPU, page or value |
| `↑` / `↓` | Along the list, or down the page |
| `Shift+←` / `Shift+→` | In charts: a shorter or longer time (also `z` / `Z`) |
| `[` / `]` | In charts: earlier or later |
| `h` `j` `k` `l`, `H` `L` | The arrow keys, for keyboards without them; with `Shift` |
| **Overview** | |
| `↑` / `↓`, `Enter` | Select a process; open its run |
| `s` / `r` | Sort by the next column; the other way round |
| `g`, `/` | One GPU only; find by name or PID |
| `K` / `F9` | End (SIGTERM) or kill (SIGKILL) the process, after a question |
| `c`, `i`, `n`, `o` | CPU cores; fold the disks or the network; unfold all |
| `z` | The processes on the whole screen |
| `←` / `→` | The GPU processes in the memory panel, where they do not all fit |
| **GPU** | |
| `←` / `→`, `↑` / `↓` | Another GPU; another page |
| **System** | |
| `←` / `→` | Load, Machine, Crashes & hangs, GPU & driver, Hardware & kernel, Apps & services, Power, Timeline |
| `Shift+←` / `Shift+→`, `[` / `]`, click, `Esc` | On Load, Machine and Power: shorter or longer bars; earlier or later; look closer; back to now |
| `↑` / `↓`, `Enter`, `y` | Select a trouble; open it; copy it for a person or an AI |
| `[` / `]`, `Shift+←` / `Shift+→` | In a list of troubles: the one before or after in a row with `×N`; fewer or more days in the strip |
| `PgUp` / `PgDn` | Turn the pages of the selected trouble |
| `e` | Write everything about the errors into one package |
| `t` | Replay the last 24 hours from Load or Machine, or the hours around the selected problem |
| **Power** | |
| `p` from Load or Machine | The last 30 seconds, or the time picked on another page |
| `p` from a recorded stop | Its saved power trace |
| `Shift+→` / `Shift+←`, `Esc` | From the last 30 seconds into the recorded time, and back |
| `Enter`, click a chart | Freeze at the latest reading or inspect the selected point |
| `,` / `.`, `[` / `]`, `Home` / `End` | Move by one poll, one second, or to the first or last poll |
| `Enter` / `Esc`, `c`, `y` | Return, find the latest limit change, or copy the full trace |
| **Timeline** | |
| `a` | Fit the available readings to the chart |
| `Shift+←` / `Shift+→`, click a chart | A shorter or longer time, or a closer look where you click |
| `[` / `]`, `,` / `.` | Pan earlier or later, move the cursor |
| `Enter`, `r`, `Esc` | Everything known at the cursor, reset the range, go back |
| **GPU History** | |
| `←` / `→` | All GPUs side by side, or one after the other |
| `Shift+←` / `Shift+→` | Shorter or longer bars |
| `[` / `]`, click, `Esc` | Earlier or later; look closer; back to now |
| `u` `v` `t` `p`, `o` | Fold a panel; unfold all |
| **Process History** | |
| `↑` / `↓`, `g` / `G`, `/` | Select; first or last; find |
| `Enter`, `e`, `y` | Open the run; its whole command; copy that |
| `Space`, `a`, `d` | Mark; mark every ended run; delete, after a question |
| **Settings** | |
| `↑` / `↓`, `←` / `→` | Select a setting; change it. It applies at once and is kept |
| `Enter` | On the error report: write the package |

</details>

## On the command line

```bash
dgxtop -i 0.5                    # read twice a second, this time
dgxtop -t amber                  # colors: dark, cyan, green or amber
dgxtop --read-only               # processes cannot be ended
dgxtop | less                    # the Overview once, as plain text: also into a file or a mail
dgxtop --export-report           # everything about the machine's errors in one package
dgxtop --power-json              # the latest local power trace of this boot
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
  system's log, so review an error report and the output of `--events-json` and `--incident-json`
  before sharing.
- **Which machines is it tested on?** A DGX Spark (GB10), and a workstation with an RTX 5080 and an
  RTX 3060. More GPUs should work, but nobody has tested them here yet: please tell how it goes.
- **AMD or Intel GPUs?** No. [nvtop](https://github.com/Syllo/nvtop) shows those.
- **How small may the window be?** 40×10. Small windows get more pages, not less content.
- **Which terminals does it run in?** Nearly any, and nothing has to be set: dgxtop asks the terminal
  what it can show and draws for that. It uses 24-bit color, 256 or 16 colors or none (`NO_COLOR`), the
  characters of the Linux text console, or ASCII alone on a serial console or without UTF-8. Over a
  serial line nothing moves, so little is sent. In a pipe or with `TERM=dumb` it prints the Overview as
  text.
- **Does it need to run all the time?** To record, yes. Leave it in `tmux`.

<details>
<summary>Files</summary>

| What | Where |
|---|---|
| Settings | `~/.config/dgxtop/v2/config.json` |
| Histories | `~/.local/state/dgxtop/v2/recorded.sqlite3` |
| Events, the last 24 hours and readings around problems | `~/.local/state/dgxtop/v2/events.sqlite3` |
| Log | `~/.local/state/dgxtop/v2/dgxtop.log` |
| Error reports you asked for | `~/dgxtop-reports` |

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

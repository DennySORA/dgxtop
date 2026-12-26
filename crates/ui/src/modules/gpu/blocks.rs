//! What the GPU view says about one GPU (D-50), in blocks read top to bottom:
//! values compared stand one above the other (transmit over receive, the
//! thresholds as they rise) and a value now beside its maximum. A value the
//! GPU does not report gets no row, and a block without rows is left out.

use dgxtop_core::entity::attributes;
use dgxtop_core::gpu_state::{GpuPeer, PeerAccess, parse_peers};
use dgxtop_core::view::{GpuCard, GpuDetails, MetricCell};
use ratatui::style::Style;
use ratatui::text::Span;

use super::facts::{attribute, exact_count, throttle_style, throttle_text};
use crate::format::{
    clean, fixed, format_duration_ms, format_energy, format_percent, format_si_rate, value_text,
};
use crate::modules::entries::{dotted, fan, part_of, reading, reading_in, share, words};
use crate::modules::pressure;
use crate::theme::ThemePalette;
use crate::widgets::{Block, BlockRow, Value};

/// Throttle causes listed even at zero: the common ones.
const USUAL_THROTTLE_CAUSES: usize = 2;
/// Watts two power limits may differ by and still be one limit.
const SAME_LIMIT_WATTS: f64 = 0.0005;
const NOW_AND_MAX: [&str; 2] = ["now", "max"];

type Rows = Vec<Option<BlockRow>>;

/// The blocks of `card`, in reading order; `kernel` is the host's, which the
/// driver's module is built for.
pub(super) fn blocks(card: &GpuCard, kernel: Option<&str>, theme: &ThemePalette) -> Vec<Block> {
    let gpu = Gpu {
        card,
        details: card.details.as_deref(),
        theme,
    };
    let blocks = [
        Block::of("State", gpu.state()),
        Block::of("Engines", gpu.engines()),
        Block::of("Activity", gpu.activity()),
        Block::of("Clocks", gpu.clocks()).map(|clocks| clocks.headed(NOW_AND_MAX)),
        Block::of("Memory", gpu.memory()),
        Block::of("PCIe", gpu.pcie()).map(|link| link.headed(NOW_AND_MAX)),
        Block::of("NVLink-C2C", gpu.c2c()),
        Block::of("Thermal", gpu.thermal()),
        Block::of("Power", gpu.power()),
        Block::of("CUDA", gpu.cuda()),
        Block::of("Driver", gpu.driver(kernel)),
        Block::of("Device", gpu.device()),
        Block::of("PCI & firmware", gpu.pci_and_firmware()),
        Block::of("Health", gpu.health()),
        Block::of("Topology", gpu.topology()),
    ];
    blocks.into_iter().flatten().collect()
}

/// What the blocks are made from.
#[derive(Debug, Clone, Copy)]
struct Gpu<'a> {
    card: &'a GpuCard,
    details: Option<&'a GpuDetails>,
    theme: &'a ThemePalette,
}

impl Gpu<'_> {
    fn reading(&self, key: &'static str, cell: &MetricCell) -> Option<BlockRow> {
        reading(key, cell, self.theme)
    }

    fn detail(&self, key: &'static str, cell: fn(&GpuDetails) -> &MetricCell) -> Option<BlockRow> {
        self.reading(key, cell(self.details?))
    }

    fn words(&self, key: &'static str, text: impl Into<String>) -> BlockRow {
        words(key, text.into(), self.theme)
    }

    /// What the driver says of the GPU, or of itself.
    fn attribute(&self, key: &'static str, name: &str) -> Option<BlockRow> {
        Some(self.words(key, attribute(self.card, name)?))
    }

    /// The P-state (P0 is the fastest), why the clocks are held back now and
    /// for how long they were.
    fn state(&self) -> Rows {
        let state = &self.card.performance_state;
        let state = match state.value_f64() {
            Some(_) => Some(self.words("P-state", format!("P{}", value_text(state)))),
            None => self.reading("P-state", state),
        };
        let reasons = &self.card.throttle_reasons;
        let throttle = exact_count(reasons).map_or_else(
            || self.reading("throttle", reasons),
            |bits| {
                let style = throttle_style(self.card, self.theme);
                let reasons = Span::styled(throttle_text(bits), style);
                Some(BlockRow::new("throttle", vec![reasons]))
            },
        );
        let mut rows = vec![state, throttle];
        rows.extend(self.throttle_time().into_iter().map(Some));
        rows
    }

    /// `throttled for  power 3.2 s` with each further cause under it: power
    /// and thermal always, the rarer ones once they did.
    fn throttle_time(&self) -> Vec<BlockRow> {
        let causes = self
            .details
            .map_or(&[][..], |details| &details.throttle_time);
        let causes = causes.iter().enumerate().filter_map(|(position, cause)| {
            let time = cause.cell.value_f64()?;
            let is_told = position < USUAL_THROTTLE_CAUSES || time > 0.0;
            is_told.then(|| {
                let time = self.theme.value(format_duration_ms(time));
                vec![self.theme.aside(format!("{} ", cause.label)), time]
            })
        });
        let keys = std::iter::once("throttled for").chain(std::iter::repeat(""));
        let rows = keys
            .zip(causes)
            .map(|(key, cause)| BlockRow::new(key, cause));
        rows.collect()
    }

    /// How busy the parts beside the graphics engine are, which has the bar
    /// above.
    fn engines(&self) -> Rows {
        let share = |key: &'static str, cell| share(key, cell, self.theme);
        vec![
            share("memory", &self.card.memory_busy),
            share("encoder", &self.card.encoder),
            share("decoder", &self.card.decoder),
            share("JPEG", &self.card.jpeg),
            share("optical flow", &self.card.optical_flow),
            self.encoder_sessions(),
        ]
    }

    /// `1 · 60 fps · 2.5 ms` while the encoder has sessions.
    fn encoder_sessions(&self) -> Option<BlockRow> {
        let details = self.details?;
        let sessions = details.encoder_sessions.value_f64();
        let mut parts = vec![fixed(sessions.filter(|count| *count > 0.0)?, 0)];
        let frames = details.encoder_fps.value_f64();
        parts.extend(frames.map(|frames| format!("{} fps", fixed(frames, 0))));
        let latency = details.encoder_latency.value_f64();
        parts.extend(latency.map(|_| value_text(&details.encoder_latency)));
        Some(self.words("encoder sessions", parts.join(" · ")))
    }

    /// What the chip's own counters say it computes (D-167).
    fn activity(&self) -> Rows {
        let Some(activity) = self.details.and_then(|details| details.activity.as_ref()) else {
            return Vec::new();
        };
        let share = |key: &'static str, cell| share(key, cell, self.theme);
        vec![
            share("graphics", &activity.graphics),
            share("SM", &activity.sm),
            share("SM occupancy", &activity.sm_occupancy),
            share("tensor", &activity.tensor),
            share("FP64", &activity.fp64),
            share("FP32", &activity.fp32),
            share("FP16", &activity.fp16),
            share("integer", &activity.integer),
            share("memory bandwidth", &activity.memory),
        ]
    }

    /// Each clock now and, when reported, at most.
    fn clocks(&self) -> Rows {
        let clock = |label: &str| {
            let mut clocks = self.card.clocks.iter();
            Some(&clocks.find(|clock| clock.label == label)?.cell)
        };
        let domains = [
            ("graphics", "graphics"),
            ("SM", "sm"),
            ("memory", "memory"),
            ("video", "video"),
        ];
        let rows = domains.map(|(key, domain)| {
            let mut row = self.reading(key, clock(domain)?)?;
            let most = clock(&format!("{domain} max")).filter(|cell| cell.value.is_some());
            row.cells
                .extend(most.map(|most| vec![self.theme.value(value_text(most))]));
            Some(row)
        });
        rows.into()
    }

    /// The memory's use, BAR1 and the bus. A GPU on unified memory has none
    /// of its own to fill: its room is what the system can still hand out,
    /// its health the memory's stall pressure (D-135).
    fn memory(&self) -> Rows {
        let card = self.card;
        let mut rows = if card.unified_memory {
            self.unified_memory()
        } else {
            vec![
                self.reading("total", &card.framebuffer_total),
                self.used_memory(),
                self.reading("free", &card.framebuffer_free),
                self.reading("reserved", &card.framebuffer_reserved),
                self.reading("processes", &card.process_allocated),
            ]
        };
        let details = self.details;
        let width = details.map(|details| &details.memory_bus_width);
        let width = width.filter(|width| width.value.is_some());
        let peak = details.and_then(|details| details.memory_bandwidth_max.value_f64());
        rows.extend([
            details.and_then(|details| {
                part_of("BAR1", &details.bar1_used, &details.bar1_total, self.theme)
            }),
            width.map(|width| self.words("bus width", format!("{}-bit", value_text(width)))),
            peak.map(|peak| self.rate("peak bandwidth", peak, " theoretical")),
        ]);
        rows
    }

    fn unified_memory(&self) -> Rows {
        let mut rows = vec![
            Some(self.words("memory", "unified with system RAM")),
            self.reading("processes", &self.card.process_allocated),
        ];
        let system = self
            .details
            .and_then(|details| details.unified_memory.as_ref());
        rows.extend(system.map(|system| {
            let total = &self.card.system_ram_total;
            part_of("available", &system.available, total, self.theme)
        }));
        if let Some(stalls) = system.and_then(|system| system.pressure.as_ref()) {
            let mut some = pressure::averages(&stalls.some, self.theme);
            some.push(self.theme.aside(format!("  {}", pressure::SPANS)));
            rows.push(Some(BlockRow::new("pressure some", some)));
            let full = stalls.full.as_ref();
            let full = full.map(|full| pressure::averages(full, self.theme));
            rows.push(full.map(|full| BlockRow::new("pressure full", full)));
        }
        rows
    }

    /// `1.2 GiB · 7.5%`.
    fn used_memory(&self) -> Option<BlockRow> {
        let (used, total) = (&self.card.framebuffer_used, &self.card.framebuffer_total);
        let mut row = self.reading("used", used)?;
        let total = total.value_f64().filter(|total| *total > 0.0);
        if let Some((used, total)) = used.value_f64().zip(total) {
            let percent = self.theme.value(format_percent(used / total * 100.0));
            let share = [self.theme.aside(" · "), percent];
            row.cells
                .iter_mut()
                .for_each(|value| value.extend(share.clone()));
        }
        Some(row)
    }

    /// `960 GB/s theoretical`.
    fn rate(&self, key: &'static str, rate: f64, note: &'static str) -> BlockRow {
        let rate = self.theme.value(format_si_rate(rate));
        BlockRow::new(key, vec![rate, self.theme.aside(note)])
    }

    /// The link and what it can carry, now and at most, then the traffic.
    fn pcie(&self) -> Rows {
        let (card, details) = (self.card, self.details);
        let link = |generation: &MetricCell, width: &MetricCell| {
            let is_known = generation.value.is_some() && width.value.is_some();
            is_known.then(|| format!("Gen{} x{}", value_text(generation), value_text(width)))
        };
        let capacity = |cell: fn(&GpuDetails) -> &MetricCell| {
            Some(format_si_rate(cell(details?).value_f64()?))
        };
        let table = |key: &'static str, now: Option<String>, most: Option<String>| {
            let mut row = self.words(key, now?);
            row.cells
                .extend(most.map(|most| vec![self.theme.value(most)]));
            Some(row)
        };
        // In the driver's own unit while it is not known to be bytes.
        let traffic = |key: &'static str, cell, driver: fn(&GpuDetails) -> Option<f64>| {
            self.reading(key, cell).or_else(|| {
                let kilobytes = fixed(driver(details?)?, 0);
                Some(self.words(key, format!("{kilobytes} KB/s")))
            })
        };
        vec![
            table(
                "link",
                link(&card.pcie_generation, &card.pcie_width),
                link(&card.pcie_generation_max, &card.pcie_width_max),
            ),
            table(
                "bandwidth",
                capacity(|details| &details.pcie_bandwidth),
                capacity(|details| &details.pcie_bandwidth_max),
            ),
            traffic("transmit", &card.pcie_tx, |details| {
                details.pcie_tx_driver_kb
            }),
            traffic("receive", &card.pcie_rx, |details| {
                details.pcie_rx_driver_kb
            }),
            self.detail("replays", |details| &details.pcie_replays),
            self.detail("recoveries", |details| &details.pcie_recoveries),
            self.pcie_errors(),
        ]
    }

    /// `errors  0`, or `3 corrected · 1 fatal` once there were some.
    fn pcie_errors(&self) -> Option<BlockRow> {
        let told = self.details?.pcie_errors.iter();
        let told = told.filter_map(|errors| Some((&errors.label, exact_count(&errors.cell)?)));
        let mut told = told.peekable();
        told.peek()?;
        let some = told.filter(|(_, count)| *count > 0).map(|(label, count)| {
            let bad = Style::new().fg(self.theme.warning);
            Span::styled(format!("{count} {label}"), bad)
        });
        let some = dotted(some, self.theme);
        Some(if some.is_empty() {
            self.words("errors", "0")
        } else {
            BlockRow::new("errors", some)
        })
    }

    /// The links to the CPU that carry the data of a GPU like GB10 (D-56).
    fn c2c(&self) -> Rows {
        let rate = attribute(self.card, attributes::C2C_LINK_BANDWIDTH);
        let rate = rate.and_then(|rate| rate.parse::<f64>().ok());
        let rate = rate.filter(|rate| rate.is_finite() && *rate > 0.0);
        vec![
            self.attribute("links", attributes::C2C_LINKS),
            rate.map(|rate| self.rate("bandwidth", rate, " per link")),
        ]
    }

    /// How warm it is (D-104), what its fans do, and its thresholds as they
    /// rise.
    fn thermal(&self) -> Rows {
        let card = self.card;
        let now = self.theme.temperature_style(&card.temperature);
        let mut rows = vec![reading_in(
            "temperature",
            &card.temperature,
            now,
            self.theme,
        )];
        rows.extend(self.fans());
        let mut thresholds = vec![
            ("slowdown", &card.temperature_slowdown),
            ("shutdown", &card.temperature_shutdown),
        ];
        if let Some(details) = self.details {
            thresholds.push(("max operating", &details.temperature_max_operating));
            thresholds.push(("target", &details.temperature_target));
        }
        let rank = |cell: &MetricCell| cell.value_f64().unwrap_or(f64::INFINITY);
        thresholds.sort_by(|(_, left), (_, right)| rank(left).total_cmp(&rank(right)));
        rows.extend(thresholds.iter().map(|(key, cell)| self.reading(key, cell)));
        rows
    }

    /// `fan 0  45.0% · 1480 rpm`, each with a row.
    fn fans(&self) -> Rows {
        match self.details.map_or(&[][..], |details| &details.fans) {
            [] => {
                let style = self.theme.fan_style(&self.card.fan);
                vec![reading_in("fan", &self.card.fan, style, self.theme)]
            }
            [only] => vec![fan("fan", only, self.theme)],
            fans => {
                let rows = fans
                    .iter()
                    .map(|one| fan(clean(&one.label), one, self.theme));
                rows.collect()
            }
        }
    }

    /// What it draws, the limit and what that can be set to, the energy.
    fn power(&self) -> Rows {
        let card = self.card;
        let range = self.details.and_then(|details| {
            let (least, most) = (&details.power_limit_minimum, &details.power_limit_maximum);
            let is_known = least.value.is_some() && most.value.is_some();
            is_known.then(|| format!("{}–{}", value_text(least), value_text(most)))
        });
        let energy = card.energy.value_f64().map(|joules| {
            let energy = self.theme.value(format_energy(joules));
            BlockRow::new(
                "energy",
                vec![energy, self.theme.aside(" since driver load")],
            )
        });
        vec![
            self.reading("draw", &card.power_draw),
            self.detail("instant", |details| &details.power_instant),
            self.reading("limit", &card.power_limit),
            self.requested_limit(),
            self.detail("default limit", |details| &details.power_limit_default),
            range.map(|range| self.words("limit range", range)),
            energy.or_else(|| self.reading("energy", &card.energy)),
        ]
    }

    /// The limit asked for, when another one holds the GPU below it or it is
    /// not known what does.
    fn requested_limit(&self) -> Option<BlockRow> {
        let requested = &self.details?.power_limit_requested;
        let both = requested.value_f64().zip(self.card.power_limit.value_f64());
        let is_enforced = both
            .is_some_and(|(requested, enforced)| (requested - enforced).abs() < SAME_LIMIT_WATTS);
        if is_enforced {
            return None;
        }
        self.reading("requested limit", requested)
    }

    /// What CUDA the driver has, and the toolkits installed beside it.
    fn cuda(&self) -> Rows {
        let toolkit = attribute(self.card, attributes::CUDA_TOOLKIT);
        let path = attribute(self.card, attributes::CUDA_TOOLKIT_PATH);
        let nvcc = self.attribute("nvcc", attributes::NVCC_VERSION);
        let no_nvcc = toolkit.as_ref().map(|_| {
            let missing = self.theme.aside("not installed");
            BlockRow::new("nvcc", vec![missing])
        });
        let others = attribute(self.card, attributes::CUDA_TOOLKITS).map(|all| {
            let others = all
                .split(", ")
                .filter(|one| Some(*one) != toolkit.as_deref());
            others.collect::<Vec<_>>().join(", ")
        });
        let toolkit = toolkit.map(|toolkit| {
            let mut value = vec![self.theme.value(toolkit)];
            value.extend(path.map(|path| self.theme.aside(format!(" {path}"))));
            BlockRow::new("toolkit", value)
        });
        vec![
            self.attribute("version", attributes::CUDA_DRIVER_VERSION),
            self.compute_capability(),
            toolkit,
            nvcc.or(no_nvcc),
            others
                .filter(|others| !others.is_empty())
                .map(|others| self.words("other toolkits", others)),
        ]
    }

    /// `12.0 · sm_120`: the compute capability and what nvcc calls it.
    fn compute_capability(&self) -> Option<BlockRow> {
        let capability = attribute(self.card, attributes::COMPUTE_CAPABILITY)?;
        let target = capability.split_once('.').and_then(|(major, minor)| {
            let (major, minor): (u32, u32) = (major.parse().ok()?, minor.parse().ok()?);
            Some(format!("sm_{major}{minor}"))
        });
        let parts = std::iter::once(capability).chain(target);
        let parts = parts.map(|part| self.theme.value(part));
        Some(BlockRow::new(
            "compute capability",
            dotted(parts, self.theme),
        ))
    }

    fn driver(&self, kernel: Option<&str>) -> Rows {
        vec![
            self.attribute("version", attributes::DRIVER_VERSION),
            self.attribute("kernel module", attributes::KERNEL_MODULE),
            kernel.map(|kernel| self.words("Linux kernel", clean(kernel))),
            self.attribute("NVML", attributes::NVML_VERSION),
            self.attribute("persistence", attributes::PERSISTENCE_MODE),
            self.attribute("compute mode", attributes::COMPUTE_MODE),
        ]
    }

    /// What the GPU is and how the system names it.
    fn device(&self) -> Rows {
        let uuid = self.card.uuid.as_deref().map(clean);
        let uuid = uuid.or_else(|| attribute(self.card, attributes::UUID));
        let node = attribute(self.card, attributes::MINOR_NUMBER);
        vec![
            self.attribute("architecture", attributes::ARCHITECTURE),
            self.attribute("brand", attributes::BRAND),
            self.detail("CUDA cores", |details| &details.cores),
            self.attribute("board part", attributes::BOARD_PART_NUMBER),
            self.attribute("serial", attributes::SERIAL),
            uuid.map(|uuid| self.words("UUID", uuid)),
            node.map(|node| self.words("device node", format!("/dev/nvidia{node}"))),
        ]
    }

    /// Where the GPU sits on the bus, and its firmware.
    fn pci_and_firmware(&self) -> Rows {
        vec![
            self.attribute("bus id", attributes::PCI_BUS_ID),
            self.attribute("device id", attributes::PCI_DEVICE_ID),
            self.attribute("subsystem", attributes::PCI_SUBSYSTEM_ID),
            self.attribute("VBIOS", attributes::VBIOS_VERSION),
            self.attribute("InfoROM", attributes::INFOROM_IMAGE),
            self.attribute("GSP firmware", attributes::GSP_FIRMWARE),
        ]
    }

    /// The errors its driver reported while dgxtop watched: `none seen`,
    /// `2 seen · Xid 31`.
    fn errors(&self) -> Option<BlockRow> {
        let details = self.details?;
        let Some(count) = exact_count(&details.errors) else {
            return self.reading("driver errors", &details.errors);
        };
        let theme = self.theme;
        if count == 0 {
            return Some(self.words("driver errors", "none seen"));
        }
        let warning = Style::new().fg(theme.warning);
        let seen = Span::styled(format!("{count} seen"), warning);
        let code = exact_count(&details.error_code);
        let code = code.map(|code| theme.value(format!("Xid {code}")));
        let parts = std::iter::once(seen).chain(code);
        Some(BlockRow::new("driver errors", dotted(parts, theme)))
    }

    /// What went wrong on the GPU, as far as it keeps count of it.
    fn health(&self) -> Rows {
        let card = self.card;
        vec![
            self.errors(),
            self.reading("ECC corrected", &card.ecc_corrected),
            self.reading("ECC uncorrected", &card.ecc_uncorrected),
            self.reading("retired SBE", &card.retired_single),
            self.reading("retired DBE", &card.retired_double),
            self.reading("NVLink links", &card.nvlink_active),
        ]
    }

    /// The NUMA node and CPUs nearest the GPU (D-54), then the path to each
    /// other GPU.
    fn topology(&self) -> Rows {
        let mut rows = vec![
            self.attribute("NUMA node", attributes::NUMA_NODES),
            self.attribute("CPU affinity", attributes::CPU_AFFINITY),
        ];
        let peers = attribute(self.card, attributes::GPU_PEERS);
        let peers = peers.map_or_default(|peers| parse_peers(&peers));
        let keys = std::iter::once("peers").chain(std::iter::repeat(""));
        let peers = keys.zip(&peers);
        rows.extend(peers.map(|(key, peer)| Some(BlockRow::new(key, self.peer(*peer)))));
        rows
    }

    /// `GPU 1 · host bridge (PHB) · no P2P`, the peer in its GPU's color
    /// (D-123).
    fn peer(&self, peer: GpuPeer) -> Value {
        let theme = self.theme;
        let style = theme.text_style().fg(theme.gpu_color(peer.index));
        let path = peer.link.map_or_else(
            || "path unknown".to_owned(),
            |link| format!("{} ({})", link.label(), link.code()),
        );
        let access = peer.access.map_or("P2P unknown", PeerAccess::label);
        let parts = [
            Span::styled(format!("GPU {}", peer.index), style),
            theme.value(path),
            theme.value(access),
        ];
        dotted(parts, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{exact, gpu_view, missing, ok};
    use dgxtop_core::metric::Unit;
    use dgxtop_core::view::{CellState, FanView};
    use ratatui::text::Line;

    /// A block in one line.
    fn block_text(block: &Block) -> String {
        let rows: Vec<String> = block
            .rows
            .iter()
            .map(|row| {
                let cells: Vec<String> = row
                    .cells
                    .iter()
                    .map(|cell| Line::from(cell.clone()).to_string())
                    .collect();
                let joined = cells.join(" / ");
                if row.key.content.is_empty() {
                    joined
                } else {
                    format!("{} {joined}", row.key.content)
                }
            })
            .collect();
        format!("{}: {}", block.title, rows.join(", "))
    }

    fn texts(card: &GpuCard) -> Vec<String> {
        blocks(card, None, ThemePalette::dark())
            .iter()
            .map(block_text)
            .collect()
    }

    fn block<'a>(texts: &'a [String], title: &str) -> &'a str {
        texts
            .iter()
            .find(|text| text.starts_with(&format!("{title}: ")))
            .map_or("", String::as_str)
    }

    /// The Thermal block writes the temperature now in its level color
    /// (D-104) and the device's fixed thresholds plainly.
    #[test]
    fn the_temperature_now_takes_its_level_color_and_thresholds_stay_plain() {
        let theme = ThemePalette::dark();
        let card = gpu_view().cards.remove(0);
        let shown = blocks(&card, None, theme);
        let thermal = shown.iter().find(|block| block.title == "Thermal").unwrap();
        let style_of = |key: &str| {
            thermal
                .rows
                .iter()
                .find(|row| row.key.content == key)
                .map(|row| row.cells[0][0].style)
                .unwrap()
        };
        assert_eq!(
            style_of("temperature").fg,
            Some(crate::test_fixtures::temperature_color(71.0))
        );
        assert_eq!(style_of("slowdown"), theme.text_style());
    }

    #[test]
    fn a_unified_gpu_shows_the_ram_it_holds_and_the_driver_traffic() {
        let card = gpu_view().cards.remove(1);
        let texts = texts(&card);
        assert!(
            block(&texts, "Memory").starts_with(
                "Memory: memory unified with system RAM, processes 10.0 GiB, \
                 available 51.7 GiB of 64.0 GiB, BAR1"
            ),
            "{texts:#?}"
        );
        assert!(
            block(&texts, "PCIe").contains("transmit 2243 KB/s, receive 1767 KB/s"),
            "{texts:#?}"
        );
    }

    /// A unified-memory GPU has no memory of its own to fill: its Memory
    /// block says what the system can still hand out and how much time
    /// tasks lose waiting for memory (D-135), each average in its level
    /// color. A GPU with a framebuffer shows neither.
    #[test]
    fn a_unified_gpu_shows_the_memory_pressure_of_the_system() {
        let theme = ThemePalette::dark();
        let mut card = gpu_view().cards.remove(1);
        let details = card.details.as_mut().unwrap();
        details.unified_memory.as_mut().unwrap().pressure = Some(
            crate::test_fixtures::pressure_view([12.0, 3.1, 0.4], Some([2.0, 0.6, 0.0])),
        );
        let texts = texts(&card);
        assert!(
            block(&texts, "Memory").starts_with(
                "Memory: memory unified with system RAM, processes 10.0 GiB, \
                 available 51.7 GiB of 64.0 GiB, \
                 pressure some 12.0% 3.1% 0.4%  (10s 1m 5m), pressure full 2.0% 0.6% 0.0%, BAR1"
            ),
            "{texts:#?}"
        );
        let blocks = blocks(&card, None, theme);
        let memory = blocks.iter().find(|block| block.title == "Memory").unwrap();
        let some = memory
            .rows
            .iter()
            .find(|row| row.key.content == "pressure some")
            .unwrap();
        let color = |text: &str| {
            some.cells[0]
                .iter()
                .find(|span| span.content == text)
                .and_then(|span| span.style.fg)
        };
        assert_eq!(color("0.4%"), Some(theme.success));
        assert_ne!(color("12.0%"), Some(theme.success));
        let discrete = gpu_view().cards.remove(0);
        let memory = block(&tests::texts(&discrete), "Memory").to_owned();
        assert!(!memory.contains("pressure") && !memory.contains("available"));
    }

    /// GB10 moves its data over NVLink-C2C, not its `PCIe` link: both are
    /// shown, the C2C links in a block of their own after the `PCIe` block.
    #[test]
    fn a_gpu_with_chip_to_chip_links_shows_them_beside_pcie() {
        let mut card = gpu_view().cards.remove(1);
        let details = card.details.as_deref_mut().unwrap();
        details.attributes.extend([
            ("c2c_links".to_owned(), "8".to_owned()),
            ("c2c_link_bandwidth".to_owned(), "43125000000".to_owned()),
        ]);
        let shown = texts(&card);
        assert_eq!(
            block(&shown, "NVLink-C2C"),
            "NVLink-C2C: links 8, bandwidth 43.1 GB/s per link"
        );
        let titles: Vec<&str> = shown
            .iter()
            .map(|text| text.split(':').next().unwrap_or_default())
            .collect();
        let pcie = titles.iter().position(|title| *title == "PCIe").unwrap();
        assert_eq!(titles.get(pcie + 1), Some(&"NVLink-C2C"));
        // A GPU without C2C links has no such block.
        let discrete = texts(&gpu_view().cards.remove(0));
        assert!(
            !discrete.iter().any(|text| text.starts_with("NVLink-C2C")),
            "{discrete:#?}"
        );
    }

    #[test]
    fn power_fans_and_topology_add_rows_only_with_something_to_say() {
        let mut card = gpu_view().cards.remove(0);
        let shown = texts(&card);
        assert!(
            block(&shown, "Power")
                .starts_with("Power: draw 120 W, instant 123 W, limit 250 W, default"),
            "{shown:#?}"
        );
        assert_eq!(
            block(&shown, "Topology"),
            "Topology: NUMA node 0, CPU affinity 0-31, peers GPU 1 · host bridge (PHB) · no P2P"
        );
        // The peer is in its GPU's color (D-123).
        let theme = ThemePalette::dark();
        let peer = blocks(&card, None, theme)
            .into_iter()
            .flat_map(|block| block.rows)
            .flat_map(|row| row.cells)
            .flatten()
            .find(|span| span.content == "GPU 1")
            .unwrap();
        assert_eq!(peer.style.fg, Some(theme.gpu_color(1)));
        let details = card.details.as_deref_mut().unwrap();
        // A lower enforced limit shows the requested one beside it.
        details.power_limit_requested = ok(300.0, Unit::Watts);
        details.fans = [45.0, 47.0]
            .into_iter()
            .enumerate()
            .map(|(fan, speed)| FanView {
                label: format!("fan {fan}"),
                speed: ok(speed, Unit::Percent),
                rpm: ok(1_480.0, Unit::Rpm),
            })
            .collect();
        details.attributes.retain(|(key, _)| key != "gpu_peers");
        details
            .attributes
            .push(("gpu_peers".into(), "1:?:rw 2:SYS:? 3".into()));
        let shown = texts(&card);
        assert!(
            block(&shown, "Power").contains("limit 250 W, requested limit 300 W, default"),
            "{shown:#?}"
        );
        assert!(
            block(&shown, "Thermal").starts_with(
                "Thermal: temperature 71°C, fan 0 45.0% · 1480 rpm, fan 1 47.0% · 1480 rpm"
            ),
            "{shown:#?}"
        );
        // Each fan in its level color: green up to 50 % (D-126).
        let speeds: Vec<_> = blocks(&card, None, theme)
            .into_iter()
            .flat_map(|block| block.rows)
            .filter(|row| row.key.content.starts_with("fan "))
            .flat_map(|row| row.cells)
            .flatten()
            .filter(|span| span.content.ends_with('%'))
            .map(|span| span.style.fg)
            .collect();
        assert_eq!(speeds, vec![Some(theme.success); 2]);
        // What the driver could not name says so; a cut entry is left out.
        assert!(
            block(&shown, "Topology").ends_with(
                "peers GPU 1 · path unknown · P2P read/write, GPU 2 · across NUMA nodes (SYS) · P2P unknown"
            ),
            "{shown:#?}"
        );
    }

    #[test]
    fn unreported_values_get_no_row_and_empty_blocks_are_left_out() {
        let mut card = gpu_view().cards.remove(0);
        for cell in [
            &mut card.ecc_corrected,
            &mut card.ecc_uncorrected,
            &mut card.retired_single,
            &mut card.retired_double,
            &mut card.nvlink_active,
        ] {
            *cell = missing(Unit::Count, CellState::Unsupported);
        }
        let details = card.details.as_deref_mut().unwrap();
        details.errors = missing(Unit::Count, CellState::Unsupported);
        details.encoder_sessions = exact(1, Unit::Count);
        details.encoder_fps = ok(59.6, Unit::CountPerSecond);
        details.encoder_latency = ok(2.5, Unit::Milliseconds);
        details.throttle_time[3].cell = ok(5_000.0, Unit::Milliseconds);
        details.temperature_target = ok(83.0, Unit::DegC);
        details.attributes.retain(|(key, _)| key != "nvcc_version");
        let shown = texts(&card);
        assert!(block(&shown, "Health").is_empty(), "{shown:#?}");
        assert!(
            block(&shown, "State").ends_with("thermal 0 ms, board limit 5.0 s"),
            "{shown:#?}"
        );
        assert!(
            block(&shown, "Engines").ends_with("encoder sessions 1 · 60 fps · 2.5 ms"),
            "{shown:#?}"
        );
        // The target joins the thresholds in its place.
        assert!(
            block(&shown, "Thermal").contains("target 83°C, max operating 88°C, slowdown 90°C"),
            "{shown:#?}"
        );
        assert!(!block(&shown, "Thermal").contains("fan"), "{shown:#?}");
        assert!(
            block(&shown, "CUDA").contains("nvcc not installed"),
            "{shown:#?}"
        );
        // Without details only the card's own values remain.
        card.details = None;
        let bare = texts(&card);
        assert!(!block(&bare, "PCIe").contains("replays"), "{bare:#?}");
        assert!(
            block(&bare, "Device").contains("UUID GPU-0-uuid"),
            "{bare:#?}"
        );
    }

    /// The errors of the driver come first of what went wrong (D-175).
    #[test]
    fn the_errors_seen_are_counted_and_the_last_is_named() {
        let mut card = gpu_view().cards.remove(0);
        let shown = texts(&card);
        let health = block(&shown, "Health");
        assert!(health.starts_with("Health: driver errors none seen, ECC"));
        let details = card.details.as_deref_mut().unwrap();
        details.errors = exact(2, Unit::Count);
        details.error_code = exact(31, Unit::Count);
        let shown = texts(&card);
        let health = block(&shown, "Health");
        assert!(health.contains("driver errors 2 seen · Xid 31, ECC"));
    }

    /// The driver block names the host's kernel next to the kernel module
    /// (D-91); without a kernel release the row is left out.
    #[test]
    fn the_driver_block_shows_the_host_kernel() {
        let card = gpu_view().cards.remove(0);
        let with_kernel: Vec<String> = blocks(&card, Some("6.12.0-acme"), ThemePalette::dark())
            .iter()
            .map(block_text)
            .collect();
        let driver = block(&with_kernel, "Driver");
        assert!(driver.contains("Linux kernel 6.12.0-acme"), "{driver}");
        let module = driver.find("kernel module").unwrap();
        assert!(module < driver.find("Linux kernel").unwrap(), "{driver}");
        assert!(!block(&texts(&card), "Driver").contains("Linux kernel"));
        let hostile: Vec<String> = blocks(&card, Some("6.1\u{1b}[31m"), ThemePalette::dark())
            .iter()
            .map(block_text)
            .collect();
        assert!(block(&hostile, "Driver").contains("Linux kernel 6.1"));
        assert!(!block(&hostile, "Driver").contains('\u{1b}'));
    }
}

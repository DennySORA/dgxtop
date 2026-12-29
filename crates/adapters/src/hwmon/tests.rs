use dgxtop_core::entity::EntityKind;
use dgxtop_core::reading::{Quality, Sample};
use dgxtop_core::testing::FakeClock;

use super::*;
use crate::files::tests::Tree;

const NVME0: &str = "pci0000:00/0000:00:06.0/0000:02:00.0/nvme/nvme0";

/// A chip below `device`, a path below `/sys/devices`, with its files.
fn chip(tree: &Tree, number: u32, device: &str, name: &str, files: &[(&str, &str)]) -> String {
    let device = format!("/sys/devices/{device}");
    let folder = format!("{device}/hwmon/hwmon{number}");
    tree.write(&format!("{folder}/name"), &format!("{name}\n"));
    for (file, text) in files {
        tree.write(&format!("{folder}/{file}"), &format!("{text}\n"));
    }
    tree.link(&format!("{folder}/device"), &device);
    tree.link(&format!("{CLASS}/hwmon{number}"), &folder);
    folder
}

fn coretemp(tree: &Tree, number: u32, package: &str) -> String {
    let files = [
        ("temp1_label", format!("Package id {package}")),
        ("temp1_input", "61000".to_owned()),
        ("temp2_label", "Core 0".to_owned()),
        ("temp2_input", "0".to_owned()),
        ("temp38_label", "Core 36".to_owned()),
        ("temp38_input", "not a number".to_owned()),
        ("temp39_input", "1000".to_owned()),
    ];
    let files: Vec<_> = files
        .iter()
        .map(|(file, it)| (*file, it.as_str()))
        .collect();
    let device = format!("platform/coretemp.{package}");
    chip(tree, number, &device, "coretemp", &files)
}

/// A disk or a partition below `parent`, a path below `/sys/devices`.
fn block(tree: &Tree, parent: &str, name: &str, number: &str) -> String {
    let folder = format!("/sys/devices/{parent}/{name}");
    tree.write(&format!("{folder}/dev"), &format!("{number}\n"));
    tree.link(&format!("{}/{name}", drives::CLASS), &folder);
    folder
}

fn nvme(tree: &Tree, number: u32, device: &str, temperature: &str) {
    let files = [
        ("temp1_label", "Composite"),
        ("temp1_input", temperature),
        ("temp1_alarm", "0"),
        ("temp2_label", "Sensor 1"),
        ("temp2_input", "99000"),
    ];
    chip(tree, number, device, "nvme", &files);
}

fn hwmon(tree: &Tree) -> Hwmon {
    Hwmon::new(tree.root(), FakeClock::new(1))
}

type Told = (String, String, Answer);

/// The sources of all groups with what they tell, as
/// `metric entity scope rank`.
fn told_by(hwmon: &mut Hwmon, catalog: &Catalog) -> Vec<Told> {
    let groups = [
        ReadGroup::Sensors,
        ReadGroup::DriveTemperature,
        ReadGroup::Board,
    ];
    let readings = groups.map(|group| hwmon.read(group, &[]));
    let mut told = Vec::new();
    for (place, source) in (0..).zip(&catalog.sources) {
        let read = readings.iter().find(|it| it.group == source.group).unwrap();
        let mut values = read.values.iter().filter(|value| value.source == place);
        let answer = match values.next().unwrap().sample {
            Ok(Sample::Level(level)) => Ok(level),
            Ok(other) => panic!("a sensor tells a level, not {other:?}"),
            Err(why) => Err(why),
        };
        let series = &source.series;
        let (metric, entity, scope) = (series.metric, &series.entity, &series.scope);
        let what = format!("{metric} {entity} {scope} {}", source.rank);
        told.push((source.id.to_string(), what, answer));
    }
    let values: usize = readings.iter().map(|it| it.values.len()).sum();
    assert_eq!(values, told.len(), "each source is read in its group only");
    told
}

fn told(hwmon: &mut Hwmon) -> Vec<Told> {
    let catalog = hwmon.discover().unwrap();
    told_by(hwmon, &catalog)
}

fn row(id: &str, what: &str, answer: Answer) -> Told {
    (id.to_owned(), what.to_owned(), answer)
}

const fn level(level: f64) -> Scalar {
    Scalar::Real(level)
}

#[test]
fn an_intel_chip_names_its_package_and_its_cores() {
    let tree = Tree::new("hwmon-intel");
    coretemp(&tree, 1, "1");
    let mut hwmon = hwmon(&tree);
    let catalog = hwmon.discover().unwrap();
    assert_eq!(
        told_by(&mut hwmon, &catalog),
        [
            row(
                "hwmon:coretemp@platform/coretemp.1:temp1",
                "cpu.temperature.package cpu.package.1 package:1 0",
                Ok(level(61.0))
            ),
            row(
                "hwmon:coretemp@platform/coretemp.1:temp2",
                "cpu.temperature.core cpu.package.1 core:0 0",
                Ok(level(0.0))
            ),
            row(
                "hwmon:coretemp@platform/coretemp.1:temp38",
                "cpu.temperature.core cpu.package.1 core:36 0",
                Err(Missing::Invalid)
            ),
        ]
    );
    assert_eq!(catalog.entities, [Entity::cpu_package(1)]);
    let mut qualities = catalog.sources.iter().map(|source| source.quality);
    assert!(qualities.all(|quality| quality == Quality::Verified));
}

/// A board's chip has a temperature for everything but says of none what it
/// is, and a thermal zone is listed as a chip of its own.
#[test]
fn a_chip_nobody_knows_is_not_read() {
    let tree = Tree::new("hwmon-unknown");
    let board = [("temp1_input", "44000"), ("temp1_label", "CPUTIN")];
    chip(&tree, 1, "platform/nct6775.656", "nct6798", &board);
    let zone = [("temp1_input", "27800")];
    chip(&tree, 2, "virtual/thermal/thermal_zone0", "acpitz", &zone);
    let nameless = [("temp1_input", "50000")];
    chip(&tree, 3, "platform/coretemp.0", "coretemp", &nameless);
    let mut hwmon = hwmon(&tree);
    let catalog = hwmon.discover().unwrap();
    assert_eq!(catalog.sources, []);
    assert_eq!(catalog.absent[0].what, "hwmon");
    assert_eq!(hwmon.discover(), None);

    let nothing = Tree::new("hwmon-none");
    assert_eq!(told(&mut Hwmon::new(nothing.root(), FakeClock::new(1))), []);
}

#[test]
fn a_broken_sensor_has_no_temperature() {
    let tree = Tree::new("hwmon-fault");
    let folder = coretemp(&tree, 1, "0");
    tree.write(&format!("{folder}/temp1_fault"), "1\n");
    let mut hwmon = hwmon(&tree);
    assert_eq!(told(&mut hwmon)[0].2, Err(Missing::SensorFault));
    tree.write(&format!("{folder}/temp1_fault"), "0\n");
    let catalog = hwmon.told.clone().unwrap();
    assert_eq!(told_by(&mut hwmon, &catalog)[0].2, Ok(level(61.0)));
}

/// The numbers are given anew with each start and each driver that is
/// loaded; the sources stay the same and lead to the right chip.
#[test]
fn a_chip_is_followed_to_its_new_number() {
    let tree = Tree::new("hwmon-numbers");
    let folder = coretemp(&tree, 1, "0");
    let mut hwmon = hwmon(&tree);
    let before = told(&mut hwmon);
    tree.remove(&format!("{CLASS}/hwmon1"));
    tree.remove(&folder);
    let board = [("temp1_input", "1000")];
    chip(&tree, 1, "platform/nct6775.656", "nct6798", &board);
    let folder = coretemp(&tree, 2, "0");
    tree.write(&format!("{folder}/temp1_input"), "62000\n");
    assert_eq!(hwmon.discover(), None, "the same sources");
    let catalog = hwmon.told.clone().unwrap();
    let after = told_by(&mut hwmon, &catalog);
    assert_eq!(after[0].2, Ok(level(62.0)));
    assert_eq!(after[1..], before[1..]);

    tree.remove(&format!("{CLASS}/hwmon2"));
    assert_eq!(hwmon.discover().unwrap().sources, [], "it is gone");
}

/// A chip is listed before its files are there.
#[test]
fn what_is_new_is_looked_at_twice() {
    let tree = Tree::new("hwmon-late");
    let folder = chip(&tree, 1, "platform/coretemp.0", "coretemp", &[]);
    let mut hwmon = hwmon(&tree);
    assert_eq!(told(&mut hwmon), []);
    tree.write(&format!("{folder}/temp1_label"), "Package id 0\n");
    tree.write(&format!("{folder}/temp1_input"), "40000\n");
    assert_eq!(told(&mut hwmon).len(), 1);
    assert_eq!(hwmon.discover(), None);
}

#[test]
fn only_the_two_rails_together_are_a_gb10() {
    let tree = Tree::new("hwmon-gb10");
    let files = [
        ("power1_label", "CPU_P"),
        ("power1_input", "12000000"),
        ("power1_average", "11500000"),
        ("power2_label", "cpu_e"),
        ("power2_input", "3500000"),
        ("power3_label", "soc_pkg"),
        ("power3_input", "30000000"),
        ("power4_label", "dc_input"),
        ("power4_input", "60000000"),
    ];
    chip(&tree, 4, "platform/gb10", "spbm", &files);
    let id = |channel: &str| format!("hwmon:spbm@platform/gb10:{channel}");
    let mut gb10 = hwmon(&tree);
    let fast = "cpu.power.cluster cpu.package.0 cluster:p";
    assert_eq!(
        told(&mut gb10),
        [
            row(&id("power1_average"), &format!("{fast} 1"), Ok(level(11.5))),
            row(&id("power1"), &format!("{fast} 0"), Ok(level(12.0))),
            row(
                &id("power2"),
                "cpu.power.cluster cpu.package.0 cluster:e 0",
                Ok(level(3.5))
            ),
            row(
                &id("power3"),
                "cpu.power.platform host platform 0",
                Ok(level(30.0))
            ),
        ]
    );
    let sources = gb10.told.unwrap().sources;
    assert!(sources.iter().all(|it| it.quality == Quality::Usable));

    let other = Tree::new("hwmon-half-a-gb10");
    chip(&other, 4, "platform/other", "other", &files[..3]);
    assert_eq!(told(&mut hwmon(&other)), []);
}

#[test]
fn an_amd_chip_counts_where_it_is_the_only_one() {
    let tree = Tree::new("hwmon-amd");
    let die = [
        ("temp1_label", "Tctl"),
        ("temp1_input", "80000"),
        ("temp2_label", "Tdie"),
        ("temp2_input", "60000"),
        ("temp3_label", "Tccd1"),
        ("temp3_input", "58000"),
    ];
    let device = "pci0000:00/0000:00:18.3";
    chip(&tree, 1, device, "k10temp", &die);
    let package = "cpu.temperature.package cpu.package.0 package:0";
    let id = |channel: &str| format!("hwmon:k10temp@{device}:{channel}");
    assert_eq!(
        told(&mut hwmon(&tree)),
        [row(&id("temp2"), &format!("{package} 0"), Ok(level(60.0)))]
    );
    chip(&tree, 2, "pci0000:00/0000:00:19.3", "zenpower", &die);
    assert_eq!(told(&mut hwmon(&tree)), [], "which is in which package?");

    let tree = Tree::new("hwmon-amd-control");
    chip(&tree, 1, device, "k10temp", &die[..2]);
    assert_eq!(
        told(&mut hwmon(&tree)),
        [row(&id("temp1"), &format!("{package} 1"), Ok(level(80.0)))]
    );
}

#[test]
fn a_drive_has_the_temperature_of_its_controller() {
    let tree = Tree::new("hwmon-nvme");
    nvme(&tree, 1, NVME0, "41850");
    // Its name begins like the first one's.
    let tenth = format!("{NVME0}0");
    nvme(&tree, 2, &tenth, "45000");
    block(&tree, NVME0, "nvme0n1", "259:0");
    block(&tree, NVME0, "nvme0n2", "259:3");
    let partition = block(&tree, &format!("{NVME0}/nvme0n1"), "nvme0n1p1", "259:1");
    tree.write(&format!("{partition}/partition"), "1\n");
    block(&tree, &tenth, "nvme00n1", "259:8");
    block(&tree, "pci0000:00/ata1/block", "sda", "8:0");
    let mut hwmon = hwmon(&tree);
    let catalog = hwmon.discover().unwrap();
    let id = |device: &str, disk: &str| format!("hwmon:nvme@{device}:temp1@{disk}");
    let what = |disk: &str| format!("disk.temperature blockdev:{disk} device 0");
    assert_eq!(
        told_by(&mut hwmon, &catalog),
        [
            row(&id(NVME0, "259:0"), &what("259:0"), Ok(level(41.85))),
            row(&id(NVME0, "259:3"), &what("259:3"), Ok(level(41.85))),
            row(&id(&tenth, "259:8"), &what("259:8"), Ok(level(45.0))),
        ]
    );
    assert_eq!(catalog.entities, [], "procfs tells what the disks are");
}

#[test]
fn a_sata_disk_has_the_temperature_of_its_drive() {
    let tree = Tree::new("hwmon-sata");
    let drive = "pci0000:00/0000:00:17.0/ata1/host0/target0:0:0/0:0:0:0";
    let files = [("temp1_input", "33000"), ("temp1_lowest", "20000")];
    chip(&tree, 3, drive, "drivetemp", &files);
    block(&tree, &format!("{drive}/block"), "sda", "8:0");
    assert_eq!(
        told(&mut hwmon(&tree)),
        [row(
            &format!("hwmon:drivetemp@{drive}:temp1@8:0"),
            "disk.temperature blockdev:8:0 device 0",
            Ok(level(33.0))
        )]
    );
}

/// The disk is then below no controller, and each way to it is a hidden disk
/// of its own.
#[test]
fn a_disk_with_two_ways_to_it_has_a_temperature_only_from_one_controller() {
    let tree = Tree::new("hwmon-ways");
    nvme(&tree, 1, NVME0, "41850");
    let head = block(
        &tree,
        "virtual/nvme-subsystem/nvme-subsys0",
        "nvme0n1",
        "259:0",
    );
    let way = |device: &str, name: &str, number: &str| {
        let way = block(&tree, device, name, number);
        tree.write(&format!("{way}/hidden"), "1\n");
        tree.link(&format!("{head}/multipath/{name}"), &way);
    };
    way(NVME0, "nvme0c0n1", "259:6");
    let disks = |tree: &Tree| told(&mut hwmon(tree)).len();
    assert_eq!(disks(&tree), 1);
    let second = "pci0000:00/0000:00:1c.0/0000:05:00.0/nvme/nvme1";
    nvme(&tree, 2, second, "50000");
    way(second, "nvme0c1n1", "259:7");
    assert_eq!(disks(&tree), 0);
}

/// The fans and the parts of the board by what they are called, with the
/// group they are read in.
fn parts(hwmon: &mut Hwmon) -> Vec<(String, ReadGroup, Answer)> {
    drop(hwmon.discover());
    let catalog = hwmon.told.clone().unwrap();
    let told = told_by(hwmon, &catalog);
    let parts = catalog.sources.iter().zip(told);
    let parts = parts.filter_map(|(source, (_, _, answer))| {
        let mut entities = catalog.entities.iter();
        let part = entities.find(|it| it.id == source.series.entity)?;
        let (kind, metric) = (part.kind, source.series.metric);
        let is_right = match metric {
            Metric::FanSpeed => kind == EntityKind::Fan,
            Metric::BoardTemperature => kind == EntityKind::Sensor,
            _ => return None,
        };
        assert!(is_right, "{metric} of {part:?}");
        Some((part.name.clone(), source.group, answer))
    });
    parts.collect()
}

fn on_board(name: &str, answer: Answer) -> (String, ReadGroup, Answer) {
    (name.to_owned(), ReadGroup::Board, answer)
}

const BOARD: &str = "platform/nct6775.656";

/// A header nobody put a fan on tells 0 like a fan that stands still.
#[test]
fn a_fan_counts_from_the_moment_it_turned() {
    let tree = Tree::new("hwmon-fans");
    let fans = [
        ("fan1_input", "1187"),
        ("fan2_input", "0"),
        ("fan2_min", "300"),
        ("fan10_input", "900"),
    ];
    let folder = chip(&tree, 1, BOARD, "nct6798", &fans);
    let mut hwmon = hwmon(&tree);
    let expected = |second| {
        [
            on_board("fan 1", Ok(level(1_187.0))),
            on_board("fan 2", second),
            on_board("fan 3", Ok(level(900.0))),
        ]
    };
    assert_eq!(parts(&mut hwmon), expected(Err(Missing::Unsupported)));
    let second = format!("{folder}/fan2_input");
    tree.write(&second, "450\n");
    assert_eq!(parts(&mut hwmon), expected(Ok(level(450.0))));
    tree.write(&second, "0\n");
    assert_eq!(parts(&mut hwmon), expected(Ok(level(0.0))), "it stands");
    // The chips are looked at anew because of a disk.
    block(&tree, "pci0000:00/ata1/block", "sda", "8:0");
    let look = Look::at(&hwmon.root);
    assert_ne!(look, hwmon.seen);
    assert_eq!(parts(&mut hwmon), expected(Ok(level(0.0))));
    assert_eq!(look, hwmon.seen);
}

/// Those of ACPI are read in no time, so they go with the CPU's sensors.
#[test]
fn the_fans_of_all_chips_are_counted_together() {
    let tree = Tree::new("hwmon-acpi-fans");
    let own = [
        ("fan1_input", "800"),
        ("fan2_input", "2500"),
        ("fan2_label", "PUMP"),
    ];
    chip(&tree, 1, BOARD, "nct6798", &own);
    // The kernel lists them in the order it finds them.
    chip(
        &tree,
        2,
        "platform/PNP0C0B:01",
        "acpi_fan",
        &[("fan1_input", "2191")],
    );
    chip(
        &tree,
        3,
        "platform/PNP0C0B:00",
        "acpi_fan",
        &[("fan1_input", "2139")],
    );
    let fast = |name: &str, speed| (name.to_owned(), ReadGroup::Sensors, Ok(level(speed)));
    assert_eq!(
        parts(&mut hwmon(&tree)),
        [
            fast("fan 1", 2_139.0),
            fast("fan 2", 2_191.0),
            on_board("fan 3", Ok(level(800.0))),
            on_board("PUMP", Ok(level(2_500.0))),
        ]
    );
}

/// The firmware says 0 of a fan that turns while another program asks it:
/// only a 0 that stays is one, and a fan that stands is not doubted twice.
#[test]
fn a_fan_of_acpi_stands_only_if_it_says_so_again() {
    let turns: Answer = Ok(level(2_191.0));
    let gone: Answer = Err(Missing::Removed);
    for (answers, expected, expected_waits) in [
        (&[turns][..], turns, 0),
        (&[STILL, turns], turns, 1),
        (&[STILL, STILL, turns], turns, 2),
        (&[STILL, STILL, STILL], STILL, 2),
        (&[STILL, gone], gone, 1),
        (&[gone], gone, 0),
    ] {
        let mut waits = 0;
        let mut answers = answers.iter().copied();
        let told = settled(|| answers.next().unwrap(), DOUBTS, || waits += 1);
        assert_eq!((told, waits), (expected, expected_waits));
        assert_eq!(answers.next(), None, "it is asked no more than needed");
    }
    let tree = Tree::new("hwmon-acpi-fan-stands");
    let fan = |speed| [("fan1_input", speed)];
    let folder = chip(&tree, 1, "platform/PNP0C0B:00", "acpi_fan", &fan("2191"));
    chip(&tree, 2, BOARD, "nct6798", &fan("800"));
    let mut hwmon = hwmon(&tree);
    let fast = |answer| ("fan 1".to_owned(), ReadGroup::Sensors, answer);
    let own = on_board("fan 2", Ok(level(800.0)));
    assert_eq!(parts(&mut hwmon), [fast(turns), own.clone()]);
    tree.write(&format!("{folder}/fan1_input"), "0\n");
    assert_eq!(parts(&mut hwmon), [fast(STILL), own.clone()]);
    let doubted: Vec<_> = hwmon.sensors.iter().map(|it| it.stands).collect();
    assert_eq!(doubted, [Some(true), None], "the board's fans are believed");
    tree.write(&format!("{folder}/fan1_input"), "2191\n");
    assert_eq!(parts(&mut hwmon), [fast(turns), own]);
    assert_eq!(hwmon.sensors[0].stands, Some(false));
}

#[test]
fn a_part_of_the_board_is_known_by_its_chip_or_its_label() {
    let tree = Tree::new("hwmon-board");
    let board = [
        ("temp1_input", "24000"),
        ("temp1_label", "SYSTIN"),
        ("temp2_input", "35000"),
        ("temp2_label", "CPUTIN"),
        ("temp3_input", "127000"),
        ("temp3_label", "AUXTIN0"),
        ("temp13_input", "44000"),
        ("temp13_label", "PCH_CHIP_TEMP"),
        ("in0_input", "1200"),
    ];
    chip(&tree, 1, BOARD, "nct6798", &board);
    let module = |number, address: &str, temperature| {
        let device = format!("pci0000:00/0000:00:1f.4/i2c-14/14-{address}");
        let files = [("temp1_input", temperature), ("temp1_crit", "85000")];
        chip(&tree, number, &device, "spd5118", &files)
    };
    let second = module(2, "0053", "35500");
    module(3, "0051", "36500");
    let warm = [("temp1_input", "33000")];
    chip(
        &tree,
        4,
        "virtual/thermal/thermal_zone1",
        "iwlwifi_1",
        &warm,
    );
    let card = [
        ("temp1_input", "61000"),
        ("temp1_label", "asic"),
        ("temp2_input", "50000"),
        ("temp2_label", "module0"),
    ];
    chip(&tree, 5, "pci0000:00/0000:01:00.0", "mlx5", &card);
    let mut hwmon = hwmon(&tree);
    let told = |hwmon: &mut Hwmon| {
        let mut parts = parts(hwmon);
        parts.sort_by(|left, right| left.0.cmp(&right.0));
        parts
    };
    let warm = |name: &str, degrees| on_board(name, Ok(level(degrees)));
    let expected = [
        warm("RAM module 1", 36.5),
        warm("RAM module 2", 35.5),
        warm("Wi-Fi", 33.0),
        warm("chipset", 44.0),
        warm("mainboard", 24.0),
        warm("network card", 61.0),
    ];
    assert_eq!(told(&mut hwmon), expected);
    let catalog = hwmon.told.clone().unwrap();
    let chipset = catalog
        .sources
        .iter()
        .find(|it| it.id.as_str().ends_with(":temp13"));
    let id = chipset.unwrap().series.entity.as_str();
    assert_eq!(id, "sensor:hwmon:nct6798@platform/nct6775.656:temp13");

    // One of the modules goes; the other needs no number.
    tree.remove(&second);
    tree.remove(&format!("{CLASS}/hwmon2"));
    assert_eq!(told(&mut hwmon)[0], warm("RAM module", 36.5));
}

/// The chip of a mainboard works 50 ms before it gives a label.
#[test]
fn a_label_is_read_once() {
    let tree = Tree::new("hwmon-labels");
    let board = [("temp1_input", "24000"), ("temp1_label", "SYSTIN")];
    let folder = chip(&tree, 1, BOARD, "nct6798", &board);
    let mut hwmon = hwmon(&tree);
    let mainboard = [on_board("mainboard", Ok(level(24.0)))];
    assert_eq!(parts(&mut hwmon), mainboard);
    tree.spoil(&format!("{folder}/temp1_label"));
    block(&tree, "pci0000:00/ata1/block", "sda", "8:0");
    assert_eq!(parts(&mut hwmon), mainboard);
    // One that was not there yet is read as soon as it is.
    tree.write(&format!("{folder}/temp2_input"), "44000\n");
    block(&tree, "pci0000:00/ata2/block", "sdb", "8:16");
    assert_eq!(parts(&mut hwmon), mainboard);
    tree.write(&format!("{folder}/temp2_label"), "PCH_CHIP_TEMP\n");
    let names: Vec<String> = parts(&mut hwmon).into_iter().map(|it| it.0).collect();
    assert_eq!(names, ["mainboard", "chipset"]);
}

/// The voltages by what they are called.
fn voltages(tree: &Tree) -> Vec<(String, Answer)> {
    let mut hwmon = hwmon(tree);
    let catalog = hwmon.discover().unwrap();
    let told = told_by(&mut hwmon, &catalog);
    let volts = catalog.sources.iter().zip(told);
    let volts = volts.filter(|(source, _)| source.series.metric == Metric::BoardVoltage);
    let named = volts.map(|(source, (_, _, answer))| {
        assert_eq!(source.group, ReadGroup::Board);
        let mut entities = catalog.entities.iter();
        let entity = entities.find(|it| it.id == source.series.entity).unwrap();
        (entity.name.clone(), answer)
    });
    named.collect()
}

/// Only the maker of a board knows how it divides the rails of the power
/// supply; what is not known is told as the pin measures it.
#[test]
fn the_rails_of_the_power_supply_are_named_where_the_wiring_is_known() {
    let tree = Tree::new("hwmon-rails");
    let pins = [
        ("in0_input", "1144"),
        ("in1_input", "1000"),
        ("in1_alarm", "0"),
        ("in3_input", "3344"),
        ("in4_input", "1008"),
        ("in6_input", "640"),
    ];
    chip(&tree, 1, BOARD, "nct6798", &pins);
    let told = |name: &str, volts| (name.to_owned(), Ok(level(volts)));
    let unknown = [
        told("CPU core", 1.144),
        told("voltage pin 1", 1.0),
        told("+3.3 V", 3.344),
        told("voltage pin 4", 1.008),
        told("voltage pin 6", 0.64),
    ];
    assert_eq!(voltages(&tree), unknown);
    tree.write(board::MAKER, "ASUSTeK COMPUTER INC.\n");
    let rails = voltages(&tree);
    assert_eq!(rails[1], told("+5 V", 5.0));
    assert_eq!(rails[3], told("+12 V", 12.096));
}

#[test]
fn a_voltage_with_a_label_is_called_by_it() {
    let tree = Tree::new("hwmon-voltage-labels");
    let labelled = [("in7_input", "3312"), ("in7_label", "3VSB")];
    chip(&tree, 1, "platform/it87.2624", "it8689", &labelled);
    // A drive's or a network card's voltages are not the board's.
    chip(
        &tree,
        2,
        "pci0000:00/0000:01:00.0",
        "mlx5",
        &[("in0_input", "3300")],
    );
    assert_eq!(voltages(&tree), [("3VSB".to_owned(), Ok(level(3.312)))]);
}

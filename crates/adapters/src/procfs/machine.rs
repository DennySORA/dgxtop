//! What the machine is and how it is set up, in its own words: its maker and
//! its model, its firmware, its operating system, and how its CPUs choose
//! their clocks.

use dgxtop_core::entity::attributes;

use crate::files::{Root, label};

/// What the firmware says of the machine.
const DMI: &str = "/sys/class/dmi/id";
/// How the first CPU chooses its clock; the others do as it does.
const CPUFREQ: &str = "/sys/devices/system/cpu/cpu0/cpufreq";
/// What stands where nobody filled in a name.
const UNFILLED: [&str; 5] = [
    "System manufacturer",
    "System Product Name",
    "To Be Filled By O.E.M.",
    "Default string",
    "Not Specified",
];
/// A maker's name in the register, and the one on its machines.
const ASUS: (&str, &str) = ("ASUSTeK COMPUTER INC.", "ASUS");

/// Something told of the host, by the key of the attribute.
type Fact = (&'static str, Option<String>);

/// What stays as it is until the next boot.
pub(super) fn built(root: &Root) -> [Fact; 2] {
    [
        (attributes::PRODUCT, product(root)),
        (attributes::FIRMWARE, firmware(root)),
    ]
}

/// What an update or the owner may change meanwhile.
pub(super) fn set_up(root: &Root) -> [Fact; 5] {
    let system = root.text("/etc/os-release").unwrap_or_default();
    let release = root.text("/etc/dgx-release").unwrap_or_default();
    // Each update adds its version below those before it.
    let release = ["DGX_OTA_VERSION=", "DGX_SWBUILD_VERSION="]
        .iter()
        .find_map(|name| last_set(&release, name));
    let needs_restart = root.exists("/run/reboot-required");
    let of_the_clock = |file: &str| root.label(&format!("{CPUFREQ}/scaling_{file}"));
    [
        (
            attributes::OPERATING_SYSTEM,
            last_set(&system, "PRETTY_NAME="),
        ),
        (attributes::DGX_RELEASE, release),
        (
            attributes::RESTART_REQUIRED,
            needs_restart.then(|| "yes".to_owned()),
        ),
        (attributes::CPU_GOVERNOR, of_the_clock("governor")),
        (attributes::CPU_FREQUENCY_DRIVER, of_the_clock("driver")),
    ]
}

/// The machine's maker and name, or its board's where nobody gave it one.
fn product(root: &Root) -> Option<String> {
    let called = |maker: &str, name: &str| {
        let name = given(root, name)?;
        Some(match given(root, maker) {
            Some(maker) if !begins_with(&name, &maker) => format!("{maker} {name}"),
            _ => name,
        })
    };
    called("sys_vendor", "product_name").or_else(|| called("board_vendor", "board_name"))
}

/// A name the firmware tells, unless nobody filled it in.
fn given(root: &Root, file: &str) -> Option<String> {
    let name = root.label(&format!("{DMI}/{file}"))?;
    if name == ASUS.0 {
        return Some(ASUS.1.to_owned());
    }
    let mut unfilled = UNFILLED.iter();
    let is_given = !unfilled.any(|unfilled| name.eq_ignore_ascii_case(unfilled));
    is_given.then(|| name.replace('_', " "))
}

fn begins_with(name: &str, start: &str) -> bool {
    let begin = name.get(..start.len());
    begin.is_some_and(|begin| begin.eq_ignore_ascii_case(start))
}

/// Its version, and the day it is of.
fn firmware(root: &Root) -> Option<String> {
    let version = root.label(&format!("{DMI}/bios_version"))?;
    let date = root.label(&format!("{DMI}/bios_date")).unwrap_or_default();
    Some(match *date.split('/').collect::<Vec<_>>() {
        // `09/04/2026`, the fourth of September.
        [month, day, year] if year.len() == 4 => format!("{version} {year}-{month}-{day}"),
        _ => version,
    })
}

/// What the variable `name=` was set to last in a file of a shell's.
fn last_set(text: &str, name: &str) -> Option<String> {
    let value = text
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(name))?;
    label(value.trim().trim_matches(['"', '\'']))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    /// Writes what the firmware says of the machine and of its board: the
    /// maker's name and its own.
    fn name(tree: &Tree, [maker, product]: [&str; 2], [board_maker, board]: [&str; 2]) {
        for (file, text) in [
            ("sys_vendor", maker),
            ("product_name", product),
            ("board_vendor", board_maker),
            ("board_name", board),
        ] {
            let path = format!("/sys/class/dmi/id/{file}");
            tree.write(&path, &format!("{text}\n"));
        }
    }

    fn of<const N: usize>(facts: [Fact; N], key: &str) -> Option<String> {
        let mut facts = facts.into_iter();
        facts.find(|(told, _)| *told == key)?.1
    }

    #[test]
    fn a_machine_has_the_name_somebody_gave_it() {
        let tree = Tree::new("machine-name");
        let nobody = "To Be Filled By O.E.M.";
        let asus = ["ASUSTeK COMPUTER INC.", "ROG STRIX Z790-A"];
        for (machine, board, expected) in [
            // The maker is in the name already.
            (
                ["NVIDIA", "NVIDIA_DGX_Spark"],
                ["NVIDIA", "P4242"],
                Some("NVIDIA DGX Spark"),
            ),
            (["LENOVO", "30E0"], ["LENOVO", "1046"], Some("LENOVO 30E0")),
            (
                ["ASUS", "System Product Name"],
                asus,
                Some("ASUS ROG STRIX Z790-A"),
            ),
            (
                ["ASUSTeK COMPUTER INC.", "system product name"],
                asus,
                Some("ASUS ROG STRIX Z790-A"),
            ),
            ([nobody, nobody], ["ASRock", "X570"], Some("ASRock X570")),
            ([nobody, "Box 7"], ["", ""], Some("Box 7")),
            ([nobody, nobody], ["Default string", "Default string"], None),
            (["", ""], ["", ""], None),
        ] {
            name(&tree, machine, board);
            let product = of(built(&tree.root()), attributes::PRODUCT);
            assert_eq!(product.as_deref(), expected, "{machine:?} {board:?}");
        }
    }

    #[test]
    fn a_firmware_has_its_version_and_its_day() {
        let tree = Tree::new("machine-firmware");
        let firmware = |tree: &Tree| of(built(&tree.root()), attributes::FIRMWARE);
        assert_eq!(firmware(&tree), None);
        tree.write("/sys/class/dmi/id/bios_version", "5.36_0ACUM028\n");
        for (date, expected) in [
            ("09/04/2026\n", "5.36_0ACUM028 2026-09-04"),
            ("09/04/26\n", "5.36_0ACUM028"),
            ("\n", "5.36_0ACUM028"),
        ] {
            tree.write("/sys/class/dmi/id/bios_date", date);
            assert_eq!(firmware(&tree).as_deref(), Some(expected), "{date}");
        }
    }

    #[test]
    fn a_system_is_what_its_files_were_set_to_last() {
        let tree = Tree::new("machine-system");
        assert!(set_up(&tree.root()).iter().all(|(_, fact)| fact.is_none()));
        let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.5 LTS\"\nID=ubuntu\n";
        tree.write("/etc/os-release", release);
        tree.write("/etc/dgx-release", "DGX_SWBUILD_VERSION=\"7.5.0\"\n");
        tree.write("/run/reboot-required", "*** System restart required ***\n");
        for (file, text) in [("governor", "performance\n"), ("driver", "cppc_cpufreq\n")] {
            let path = format!("/sys/devices/system/cpu/cpu0/cpufreq/scaling_{file}");
            tree.write(&path, text);
        }
        let expected = [
            (attributes::OPERATING_SYSTEM, "Ubuntu 24.04.5 LTS"),
            (attributes::DGX_RELEASE, "7.5.0"),
            (attributes::RESTART_REQUIRED, "yes"),
            (attributes::CPU_GOVERNOR, "performance"),
            (attributes::CPU_FREQUENCY_DRIVER, "cppc_cpufreq"),
        ];
        assert_eq!(
            set_up(&tree.root()),
            expected.map(|(key, fact)| (key, Some(fact.to_owned())))
        );
        // It was updated twice.
        let updated = "DGX_SWBUILD_VERSION=\"7.5.0\"\n\nDGX_OTA_VERSION=\"7.5.1\"\n\
            DGX_OTA_DATE=\"May\"\n\nDGX_OTA_VERSION=\"7.6.0\"\n";
        tree.write("/etc/dgx-release", updated);
        let release = of(set_up(&tree.root()), attributes::DGX_RELEASE);
        assert_eq!(release.as_deref(), Some("7.6.0"));
        // Distributions quote what they need to.
        tree.write("/etc/os-release", "PRETTY_NAME='Arch Linux'\n");
        let system = of(set_up(&tree.root()), attributes::OPERATING_SYSTEM);
        assert_eq!(system.as_deref(), Some("Arch Linux"));
        tree.write("/etc/os-release", "PRETTY_NAME=\"\"\n");
        assert_eq!(of(set_up(&tree.root()), attributes::OPERATING_SYSTEM), None);
    }
}

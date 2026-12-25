//! Which whole disks a drive's sensor is of. The sysfs says it by where it
//! has them; the names of the two have nothing to do with each other.

use std::path::{Path, PathBuf};

use dgxtop_core::entity;
use dgxtop_core::identity::EntityId;

use crate::files::Root;

pub(super) const CLASS: &str = "/sys/class/block";

/// A whole disk.
#[derive(Debug)]
pub(super) struct Disk {
    pub(super) entity: EntityId,
    /// `259:0`.
    pub(super) number: String,
    /// Below the devices it is reached by.
    places: Vec<PathBuf>,
}

impl Disk {
    /// The disks of the machine, without their partitions.
    pub(super) fn all(root: &Root) -> Vec<Self> {
        let names = root.names(CLASS).unwrap_or_default();
        let disks = names.iter().filter_map(|name| Self::called(root, name));
        disks.collect()
    }

    fn called(root: &Root, name: &str) -> Option<Self> {
        let place = root.real_path(&format!("{CLASS}/{name}")).ok()?;
        let file = |name: &str| format!("{}/{name}", place.display());
        // A hidden one is one of the ways to a disk that is listed itself.
        let is_hidden = root.word(&file("hidden")).is_some_and(|flag| flag == "1");
        if is_hidden || root.exists(&file("partition")) {
            return None;
        }
        let number = root.word(&file("dev"))?;
        let (major, minor) = number.split_once(':')?;
        let entity = entity::block_device(major.parse().ok()?, minor.parse().ok()?);
        // A disk with several ways to it is below none of the controllers.
        let places = match root.names(&file("multipath")) {
            Ok(ways) => {
                let ways = ways.iter().map(|way| file(&format!("multipath/{way}")));
                ways.filter_map(|way| root.real_path(&way).ok()).collect()
            }
            Err(_only_one) => vec![place],
        };
        Some(Self {
            entity,
            number,
            places,
        })
    }

    /// Whether `device` is the drive it is on: every way to it leads there.
    pub(super) fn is_on(&self, device: &Path) -> bool {
        !self.places.is_empty() && self.places.iter().all(|place| place.starts_with(device))
    }
}

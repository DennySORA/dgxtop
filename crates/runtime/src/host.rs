//! Which machine this is, who uses it and as whom dgxtop runs on it.

use std::fs;
use std::path::{Path, PathBuf};

use dgxtop_core::digest::sha256_hex;
use dgxtop_core::errors::InfraError;
use dgxtop_core::identity::HostId;
use dgxtop_core::snapshot::Host;
use dgxtop_core::text::sanitize_display;
use dgxtop_core::users::UserNames;

/// What tells one machine from another, the best first.
const MACHINE_IDS: [&str; 3] = [
    "etc/machine-id",
    "var/lib/dbus/machine-id",
    "proc/sys/kernel/hostname",
];
/// Hex digits of the hash of it that name the host.
const HOST_ID_DIGITS: usize = 16;
/// The longest name of a host or a kernel shown.
const MAX_NAME_BYTES: usize = 256;

/// This machine and its boot.
///
/// # Errors
///
/// Returns an `InfraError` when the kernel does not tell which boot or PID
/// namespace this is, or when nothing names the machine.
pub fn this_host() -> Result<Host, InfraError> {
    host_at(Path::new("/"))
}

fn host_at(root: &Path) -> Result<Host, InfraError> {
    let word = |path: &str| {
        let text = fs::read_to_string(root.join(path)).ok()?;
        Some(text.trim().to_owned()).filter(|word| !word.is_empty())
    };
    let shown = |path| {
        let name = sanitize_display(&word(path)?, MAX_NAME_BYTES);
        Some(name).filter(|name| !name.is_empty())
    };
    let unknown = |what: &str| InfraError::Unavailable(format!("the kernel does not tell {what}"));
    let boot = word("proc/sys/kernel/random/boot_id").ok_or_else(|| unknown("its boot id"))?;
    let pid_namespace = fs::read_link(root.join("proc/self/ns/pid"))
        .map_err(|error| InfraError::from_io("host.pid_namespace", &error))?;
    let machine = MACHINE_IDS
        .into_iter()
        .find_map(word)
        .ok_or_else(|| unknown("the machine"))?;
    Ok(Host {
        id: host_id(&machine),
        boot: boot.into(),
        pid_namespace: pid_namespace.to_string_lossy().as_ref().into(),
        name: shown("proc/sys/kernel/hostname").unwrap_or_else(|| "unknown host".to_owned()),
        kernel: shown("proc/sys/kernel/osrelease"),
        is_replay: false,
    })
}

/// The files of the histories know the host by it. The machine's own id is
/// told to nobody.
fn host_id(machine: &str) -> HostId {
    let hash = sha256_hex(machine.as_bytes());
    let digits: String = hash.chars().take(HOST_ID_DIGITS).collect();
    format!("host-{digits}").into()
}

/// The names of the host's users (D-138): the ones its own file lists.
///
/// The name service may ask the network and is left alone. Without the file
/// a process shows the number of its owner.
#[must_use]
pub fn user_names() -> UserNames {
    let file = fs::read("/etc/passwd").unwrap_or_default();
    UserNames::from_passwd(&String::from_utf8_lossy(&file))
}

/// The user dgxtop acts as.
#[must_use]
pub fn effective_uid() -> u32 {
    nix::unistd::geteuid().as_raw()
}

/// The user who started dgxtop with sudo. Only root's word counts (D-127).
#[must_use]
pub fn sudo_uid() -> Option<u32> {
    std::env::var("SUDO_UID").ok()?.trim().parse().ok()
}

/// Who gets what dgxtop writes for its user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub home: PathBuf,
    /// The user and the group to write it as, where dgxtop itself runs as
    /// another one.
    pub becomes: Option<(u32, u32)>,
}

/// The user who sits in front of dgxtop: with sudo not root, but the one who
/// called it.
#[must_use]
pub fn recipient() -> Option<Recipient> {
    let caller = sudo_uid().filter(|uid| effective_uid() == 0 && *uid != 0);
    let accounts = fs::read("/etc/passwd").unwrap_or_default();
    let accounts = String::from_utf8_lossy(&accounts);
    let caller = caller.and_then(|uid| recipient_in(&accounts, uid));
    caller.or_else(|| {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let becomes = None;
        home.is_absolute().then_some(Recipient { home, becomes })
    })
}

/// The entry of `uid` in the system's list of accounts.
fn recipient_in(accounts: &str, uid: u32) -> Option<Recipient> {
    let mut accounts = accounts.lines().map(|line| line.split(':'));
    let mut account = accounts.find_map(|mut account| {
        let is_it = account.nth(2)?.parse() == Ok(uid);
        is_it.then_some(account)
    })?;
    let group = account.next()?.parse().ok()?;
    let home = PathBuf::from(account.nth(1)?);
    let becomes = Some((uid, group));
    home.is_absolute().then_some(Recipient { home, becomes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    #[test]
    fn a_caller_of_sudo_is_found_by_number() {
        let accounts = "root:x:0:0:root:/root:/bin/sh\n\
                        broken\n\
                        alice:x:1000:1001:Alice,,,:/home/alice:/bin/zsh\n\
                        nowhere:x:1002:1002:::/bin/false\n";
        let alice = Recipient {
            home: "/home/alice".into(),
            becomes: Some((1000, 1001)),
        };
        assert_eq!(recipient_in(accounts, 1000), Some(alice));
        assert_eq!(recipient_in(accounts, 1002), None, "without a home");
        assert_eq!(recipient_in(accounts, 7), None);
    }

    #[test]
    fn a_host_is_named_by_the_hash_of_its_machine_id() {
        let root = Scratch::new("host");
        let id = || host_at(root.path()).map(|host| host.id.as_str().to_owned());
        root.write("proc/sys/kernel/random/boot_id", "1234-boot\n");
        root.write("proc/self/ns/unused", "");
        std::os::unix::fs::symlink("pid:[42]", root.path().join("proc/self/ns/pid")).unwrap();
        assert!(id().is_err(), "nothing names it");
        root.write("proc/sys/kernel/hostname", "evil\u{1b}[31mhost\n");
        let by_name = id().unwrap();
        root.write("var/lib/dbus/machine-id", "dbus-id\n");
        let by_dbus = id().unwrap();
        assert_ne!(by_name, by_dbus);
        // An empty one says nothing.
        root.write("etc/machine-id", "\n");
        assert_eq!(id().unwrap(), by_dbus);
        root.write("etc/machine-id", "abc\n");
        root.write("proc/sys/kernel/osrelease", "6.12.0-test\n");
        let host = host_at(root.path()).unwrap();
        // sha256("abc") = ba7816bf8f01cfea…
        assert_eq!(host.id.as_str(), "host-ba7816bf8f01cfea");
        assert_eq!(host.boot.as_str(), "1234-boot");
        assert_eq!(host.pid_namespace.as_str(), "pid:[42]");
        assert_eq!(host.name, "evilhost");
        assert_eq!(host.kernel.as_deref(), Some("6.12.0-test"));
    }

    #[test]
    fn this_machine_has_everything() {
        use std::os::unix::fs::MetadataExt;
        let host = this_host().unwrap();
        assert!(host.pid_namespace.as_str().starts_with("pid:["));
        assert_eq!(host.id.as_str().len(), "host-".len() + HOST_ID_DIGITS);
        assert!(host.kernel.is_some());
        assert_eq!(effective_uid(), fs::metadata("/proc/self").unwrap().uid());
        assert_eq!(user_names().name_of(0), Some("root"));
    }
}

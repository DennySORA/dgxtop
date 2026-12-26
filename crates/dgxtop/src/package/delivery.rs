//! The way of a package into its user's home.

use std::fs::File;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use dgxtop_runtime::host::Recipient;

use crate::failure::Failure;

/// In the home of the user.
const REPORTS: &str = "dgxtop-reports";

/// Packs `folder` and unpacks it in the home of `recipient`, with the archive
/// beside it; where it is then.
pub fn deliver(folder: &Path, recipient: &Recipient) -> Result<PathBuf, Failure> {
    let (Some(workplace), Some(name)) = (folder.parent(), folder.file_name()) else {
        return Err("the package has no name".into());
    };
    let archive_name = format!("{}.tar.gz", name.display());
    let archive = workplace.join(&archive_name);
    let mut pack = Command::new("tar");
    pack.args(["--create", "--gzip", "--file"])
        .arg(&archive)
        .arg("--directory")
        .arg(workplace)
        .arg(name);
    done(&mut pack)?;
    let reports = recipient.home.join(REPORTS);
    // Nobody else may read what the logs tell.
    let mut make = as_the(recipient, "mkdir");
    done(make.args(["--parents", "--mode=700"]).arg(&reports))?;
    let mut unpack = as_the(recipient, "tar");
    unpack
        .args(["--extract", "--gzip", "--file=-", "--directory"])
        .arg(&reports)
        .stdin(File::open(&archive)?);
    done(&mut unpack)?;
    let mut copy = as_the(recipient, "tee");
    copy.arg(reports.join(&archive_name))
        .stdin(File::open(&archive)?);
    done(&mut copy)?;
    Ok(reports.join(name))
}

/// A program with the rights of the user it writes for.
fn as_the(recipient: &Recipient, program: &str) -> Command {
    let mut command = Command::new(program);
    command.current_dir("/");
    if let Some((user, group)) = recipient.becomes {
        command.uid(user).gid(group);
    }
    command
}

/// Runs it to its end; what it complains about is the failure.
fn done(command: &mut Command) -> Result<(), Failure> {
    let name = command.get_program().display().to_string();
    command.env("LC_ALL", "C").stdout(Stdio::null());
    command.stderr(Stdio::piped());
    let ended = command
        .spawn()
        .and_then(std::process::Child::wait_with_output)
        .map_err(|error: io::Error| format!("{name}: {error}"))?;
    if ended.status.success() {
        return Ok(());
    }
    let words = String::from_utf8_lossy(&ended.stderr);
    let words = words
        .lines()
        .next()
        .unwrap_or("it failed")
        .trim()
        .to_owned();
    Err(format!("{name}: {words}").into())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// The user finds the folder and the archive, for their eyes alone; a
    /// home that takes nothing says so.
    #[test]
    fn a_package_arrives_as_a_folder_and_as_an_archive() {
        use std::os::unix::fs::PermissionsExt as _;

        let place = std::env::temp_dir().join(format!("dgxtop-deliver-{}", std::process::id()));
        let (work, home) = (place.join("work"), place.join("home"));
        fs::create_dir_all(work.join("20261226-204512/incidents")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(work.join("20261226-204512/README.md"), "read me").unwrap();
        let recipient = Recipient {
            home: home.clone(),
            becomes: None,
        };
        let folder = deliver(&work.join("20261226-204512"), &recipient).unwrap();
        assert_eq!(folder, home.join("dgxtop-reports/20261226-204512"));
        assert_eq!(
            fs::read_to_string(folder.join("README.md")).unwrap(),
            "read me"
        );
        assert!(folder.with_extension("tar.gz").exists());
        let mode = fs::metadata(home.join(REPORTS)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o700);

        let nowhere = Recipient {
            home: home.join("no/such\0home"),
            becomes: None,
        };
        assert!(deliver(&work.join("20261226-204512"), &nowhere).is_err());
        fs::remove_dir_all(&place).unwrap();
    }
}

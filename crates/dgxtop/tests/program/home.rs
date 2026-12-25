//! A home for one test: whatever a run keeps is in it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub const PROGRAM: &str = env!("CARGO_BIN_EXE_dgxtop");
/// A minute of a made-up machine with one GPU.
pub const DEMO: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../adapters/fixtures/replay/demo.json"
);

/// What a run leaves behind that keeps nothing.
pub const NOTHING: [PathBuf; 0] = [];

pub struct Home(PathBuf);

impl Home {
    /// `name` is the test's own.
    pub fn new(name: &str) -> Self {
        let folder = format!("dgxtop-program-{}-{name}", std::process::id());
        let home = std::env::temp_dir().join(folder);
        fs::create_dir(&home).unwrap();
        Self(home)
    }

    /// `program` with this home and nothing else of the environment.
    pub fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.0)
            .env("TMPDIR", &self.0);
        command
    }

    pub fn run(&self, arguments: &[&str]) -> Output {
        self.command(PROGRAM).args(arguments).output().unwrap()
    }

    pub fn settings(&self) -> PathBuf {
        self.0.join(".config/dgxtop/v2/config.json")
    }

    pub fn configure(&self, settings: &str) {
        fs::create_dir_all(self.settings().parent().unwrap()).unwrap();
        fs::write(self.settings(), settings).unwrap();
    }

    /// Everything a run left here.
    pub fn files(&self) -> Vec<PathBuf> {
        fn collect(folder: &Path, files: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    collect(&path, files);
                } else {
                    files.push(path);
                }
            }
        }
        let mut files = Vec::new();
        collect(&self.0, &mut files);
        files
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap_or_default();
    }
}

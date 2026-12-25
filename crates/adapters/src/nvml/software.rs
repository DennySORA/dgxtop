//! The NVIDIA software beside the driver, out of its own files: the kernel
//! module and the CUDA toolkits. No program is started.

use std::cmp::Reverse;
use std::path::Path;

use dgxtop_core::entity::attributes;

use crate::files::Root;

const KERNEL_MODULE: &str = "/proc/driver/nvidia/version";
const TOOLKITS: &str = "/usr/local";
/// The toolkit that is used where none is named, or a link to it.
const DEFAULT_TOOLKIT: &str = "/usr/local/cuda";
const OTHER_TOOLKIT: &str = "/opt/cuda";
const MAX_TOOLKITS: usize = 8;

#[derive(Debug)]
struct Toolkit {
    path: String,
    is_default: bool,
    version: String,
    compiler: Option<String>,
}

/// What every GPU of the host has of it.
pub(super) fn attributes(root: &Root) -> Vec<(&'static str, String)> {
    let module = root.text(KERNEL_MODULE).ok();
    let mut told = Vec::new();
    if let Some(module) = module.and_then(|text| kernel_module(&text)) {
        told.push((attributes::KERNEL_MODULE, module));
    }
    let toolkits = toolkits(root);
    let versions: Vec<&str> = toolkits.iter().map(|it| it.version.as_str()).collect();
    if versions.len() > 1 {
        told.push((attributes::CUDA_TOOLKITS, versions.join(", ")));
    }
    if let Some(first) = toolkits.into_iter().next() {
        told.push((attributes::CUDA_TOOLKIT, first.version));
        told.push((attributes::CUDA_TOOLKIT_PATH, first.path));
        told.extend(first.compiler.map(|it| (attributes::NVCC_VERSION, it)));
    }
    told
}

/// `open · gcc 14.2.0`: which of the two modules it is and what built it.
fn kernel_module(text: &str) -> Option<String> {
    let mut lines = text.lines();
    let module = lines.find(|line| line.starts_with("NVRM version:"))?;
    let kind = if module.contains("Open Kernel Module") {
        "open"
    } else if module.contains("Kernel Module") {
        "proprietary"
    } else {
        return None;
    };
    let compiler = lines.find_map(|line| line.split_once("gcc version "));
    let version = compiler.and_then(|(_, rest)| rest.split_whitespace().next());
    Some(version.map_or_else(
        || kind.to_owned(),
        |version| format!("{kind} · gcc {version}"),
    ))
}

/// The toolkits that are installed, the default one first and then the
/// newest.
fn toolkits(root: &Root) -> Vec<Toolkit> {
    let default = root
        .real_path(DEFAULT_TOOLKIT)
        .map_or_else(|_none| DEFAULT_TOOLKIT.to_owned(), |it| text(&it));
    let names = root.names(TOOLKITS).unwrap_or_default().into_iter();
    let mut paths: Vec<String> = names
        .filter(|name| name.starts_with("cuda"))
        .filter_map(|name| root.real_path(&format!("{TOOLKITS}/{name}")).ok())
        .chain([OTHER_TOOLKIT.into()])
        .map(|path| text(&path))
        .collect();
    paths.sort_unstable();
    paths.dedup();
    let toolkits = paths.into_iter().filter_map(|path| {
        let (version, compiler) = versions(root, &path)?;
        let has_compiler = root.exists(&format!("{path}/bin/nvcc"));
        Some(Toolkit {
            is_default: path == default,
            path,
            version: version.split('.').take(2).collect::<Vec<_>>().join("."),
            compiler: compiler.filter(|_| has_compiler),
        })
    });
    let mut toolkits: Vec<Toolkit> = toolkits.collect();
    toolkits.sort_by_key(|it| Reverse((it.is_default, in_numbers(&it.version))));
    toolkits.truncate(MAX_TOOLKITS);
    toolkits
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

/// The versions of the toolkit at `path` and of its compiler.
fn versions(root: &Root, path: &str) -> Option<(String, Option<String>)> {
    if let Ok(text) = root.text(&format!("{path}/version.json"))
        && let Ok(parts) = serde_json::from_str::<serde_json::Value>(&text)
    {
        let version = |part: &str| Some(parts.get(part)?.get("version")?.as_str()?.to_owned());
        return Some((version("cuda")?, version("cuda_nvcc")));
    }
    // So it was before 11.1, when all parts had one version.
    let text = root.word(&format!("{path}/version.txt"))?;
    let version = text.lines().next()?.strip_prefix("CUDA Version ")?;
    Some((version.to_owned(), Some(version.to_owned())))
}

/// 13.10 comes after 13.4.
fn in_numbers(version: &str) -> Vec<u32> {
    let parts = version.split('.');
    parts.map(|part| part.parse().unwrap_or(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::Tree;

    fn json(cuda: &str, compiler: &str) -> String {
        format!(
            r#"{{"cuda": {{"name": "CUDA SDK", "version": "{cuda}"}},
                "cuda_nvcc": {{"name": "CUDA NVCC", "version": "{compiler}"}}}}"#
        )
    }

    #[test]
    fn the_kernel_module_says_which_it_is() {
        let open = "NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  595.104.02  Release\n\
                    GCC version:  gcc version 14.2.0 (Debian 14.2.0-19) \n";
        assert_eq!(kernel_module(open).as_deref(), Some("open · gcc 14.2.0"));
        let closed = "NVRM version: NVIDIA UNIX x86_64 Kernel Module  550.54.14  Release\n";
        assert_eq!(kernel_module(closed).as_deref(), Some("proprietary"));
        assert_eq!(kernel_module("no driver here"), None);
    }

    #[test]
    fn the_default_toolkit_comes_first_and_then_the_newest() {
        let tree = Tree::new("cuda");
        assert_eq!(attributes(&tree.root()), []);
        let version = |version: &str| format!("/usr/local/cuda-{version}/version.json");
        tree.write(&version("13.4"), &json("13.4.20260911", "13.4.92"));
        tree.write("/usr/local/cuda-13.4/bin/nvcc", "");
        tree.write(&version("13.10"), &json("13.10.1", "13.10.2"));
        tree.write(&version("12.0"), "{not json");
        tree.write(
            "/usr/local/cuda-11.0/version.txt",
            "CUDA Version 11.0.228\n",
        );
        tree.write("/opt/cuda/version.json", &json("13.5.0", "13.5.1"));
        tree.link(DEFAULT_TOOLKIT, "/usr/local/cuda-13.4");
        assert_eq!(
            attributes(&tree.root()),
            [
                (
                    attributes::CUDA_TOOLKITS,
                    "13.4, 13.10, 13.5, 11.0".to_owned()
                ),
                (attributes::CUDA_TOOLKIT, "13.4".to_owned()),
                (
                    attributes::CUDA_TOOLKIT_PATH,
                    "/usr/local/cuda-13.4".to_owned()
                ),
                (attributes::NVCC_VERSION, "13.4.92".to_owned()),
            ]
        );
    }

    #[test]
    fn a_toolkit_without_its_compiler_tells_none() {
        let tree = Tree::new("cuda-runtime");
        tree.write("/usr/local/cuda/version.json", &json("13.4.1", "13.4.92"));
        let told = attributes(&tree.root());
        let path = (attributes::CUDA_TOOLKIT_PATH, DEFAULT_TOOLKIT.to_owned());
        assert_eq!(told[1..], [path]);
    }
}

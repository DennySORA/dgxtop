//! A process's display name (D-65): what it runs, not only its executable.
//! The kernel's `comm` stops at 15 bytes, and an interpreter (`python`,
//! `node`, `java` ...) names every program it runs alike, so where `comm`
//! says too little the name comes from the command line:
//!
//! - an interpreter: the module it runs (`-m vllm.entrypoints.openai.api_server`
//!   → `vllm.api_server`, its first and last parts) or its script
//!   (`train_supervisor.py` → `train_supervisor`);
//! - a `comm` cut at 15 bytes: the executable's full name when it extends
//!   it (`rust-analyzer-p` → `rust-analyzer-proc-macro-srv`);
//! - a generic name (`main`, `server`, `train` ...): with the folder it
//!   belongs to, the nearest that is not generic itself (`ComfyUI/main`);
//! - a program the command line does not name (`python -c ...`): its
//!   parent's name, else the interpreter in its folder.
//!
//! A name is taken only from where the interpreter's grammar puts its
//! program, so an option's value or code never becomes one: Python's and
//! Java's options are known in full; for the other interpreters an argument
//! right after an option may be its value, so it names the program only when
//! it is a script file.

use std::fmt::Display;
use std::path::Path;

use dgxtop_core::text::{sanitize_command_name, sanitize_display, truncate_utf8};

use crate::files::Root;

/// Longest display name, in characters.
const MAX_NAME_CHARS: usize = 24;
/// Shortest the folder of a long name is cut to.
const MIN_FOLDER_CHARS: usize = 6;
/// `comm` is cut to this many bytes (`TASK_COMM_LEN` − 1).
const COMM_LIMIT: usize = 15;

/// Names runtimes give a program's main thread, which `comm` shows instead
/// of the program (`PyTorch`, Python, Node).
const THREAD_NAMES: &str = "pt_main_thread MainThread node-MainThread";
/// Program names that say nothing without their folder.
const GENERIC_NAMES: &str = "__main__ api app asgi bot cli demo entry entrypoint eval finetune \
    index infer inference jupyter launch launcher main manage predict run runner script serve \
    server service start test train training web webui worker wsgi";
/// Folders a name never takes: a system's, a project's layout, no project.
const COMMON_FOLDERS: &str = "app apps backend bin cli client cmd code dist-packages example \
    examples frontend home jobs lib lib64 mnt node_modules notebook notebooks opt py python root \
    sbin script scripts server site-packages src srv tasks test tests tmp tool tools usr var venv \
    workspace";
/// Extensions a script's name drops.
const SCRIPT_EXTENSIONS: &str =
    "bash cjs dll fish jar java jl js jsx lua mjs mts php pl py pyw r rb sh ts tsx zsh";

/// What a command line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Named {
    Name(String),
    /// No program named (`python -c ...`): the parent's name when it has
    /// one, else `fallback`.
    Inherit {
        fallback: String,
    },
}

/// The arguments of process `pid`'s command line; `None` when it cannot
/// be read (the process is gone or another user's).
pub(super) fn read_argv(root: &Root, pid: impl Display) -> Option<Vec<String>> {
    let mut buffer = Vec::new();
    let line = root
        .bytes(&format!("/proc/{pid}/cmdline"), &mut buffer)
        .ok()?;
    let words = line
        .split(|byte| *byte == 0)
        .filter(|word| !word.is_empty());
    let text = |word| String::from_utf8_lossy(word).into_owned();
    Some(words.map(text).collect())
}

/// The command line as shown (D-73): the arguments joined by spaces, cleaned
/// of control characters, cut with `…` to `max_bytes`; empty when there is
/// none (kernel threads).
pub(super) fn command_text(argv: &[String], max_bytes: usize) -> String {
    let line = sanitize_display(&argv.join(" "), usize::MAX);
    if line.len() <= max_bytes {
        return line;
    }
    let room = max_bytes.saturating_sub('…'.len_utf8());
    format!("{}…", truncate_utf8(&line, room))
}

/// The display name of a process (module docs). `argv` is its command
/// line, empty when unreadable (kernel threads have none); `cwd` gives its
/// working folder, asked only when a generic name needs a folder.
pub(super) fn name_process(
    comm: &str,
    argv: &[String],
    cwd: impl FnOnce() -> Option<String>,
) -> Named {
    let command_line = argv.split_first().filter(|_| says_too_little(comm));
    let comm = sanitize_command_name(comm);
    let Some((first, arguments)) = command_line else {
        return Named::Name(comm);
    };
    let executable = executable_name(first);
    let Some(family) = family(&comm).or_else(|| family(&executable)) else {
        return Named::Name(shorten(full_comm(&comm, &executable), MAX_NAME_CHARS));
    };
    let (name, script) = match family.program(arguments) {
        Some(Program::Called(name)) => (sanitize_command_name(&name), None),
        Some(Program::Script(path)) => (sanitize_command_name(script_name(path)), Some(path)),
        None => {
            let interpreter = interpreter_name(&executable, &comm);
            let fallback = in_folder(project_folder(None, cwd), interpreter);
            return Named::Inherit { fallback };
        }
    };
    let is_generic = is_one_of(GENERIC_NAMES, &name);
    let folder = is_generic.then(|| project_folder(script, cwd)).flatten();
    Named::Name(match folder {
        // A package that is run as a script is called like its folder.
        Some(package) if name == "__main__" => shorten(&package, MAX_NAME_CHARS),
        folder => in_folder(folder, &name),
    })
}

/// Whether `comm` is an interpreter, a runtime's thread or a name the kernel
/// cut.
fn says_too_little(comm: &str) -> bool {
    family(comm).is_some() || is_one_of(THREAD_NAMES, comm) || comm.len() >= COMM_LIMIT
}

fn is_one_of(words: &str, word: &str) -> bool {
    words.split_whitespace().any(|known| known == word)
}

/// Interpreters whose argument grammar names their program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Python,
    /// Node, Deno and Bun.
    Node,
    Java,
    Shell,
    /// Other script interpreters.
    Script,
}

fn family(name: &str) -> Option<Family> {
    let name = name.trim_start_matches('-');
    let version = name
        .strip_prefix("python")
        .or_else(|| name.strip_prefix("pypy"));
    let is_version = |rest: &str| rest.chars().all(|it| it.is_ascii_digit() || it == '.');
    match name {
        _ if version.is_some_and(|rest| rest == "w" || is_version(rest)) => Some(Family::Python),
        "node" | "nodejs" | "deno" | "bun" => Some(Family::Node),
        "java" => Some(Family::Java),
        "bash" | "sh" | "dash" | "zsh" | "ksh" | "fish" | "ash" => Some(Family::Shell),
        "ruby" | "perl" | "php" | "Rscript" | "julia" | "lua" | "luajit" | "dotnet" | "mono" => {
            Some(Family::Script)
        }
        _ => None,
    }
}

/// What an interpreter runs.
enum Program<'a> {
    /// A module or a class.
    Called(String),
    /// A file.
    Script(&'a str),
}

/// What an argument is to an interpreter whose options are not all known.
enum Argument {
    /// The program is given as code, or needs what follows.
    Code,
    /// An option, and the next argument is its value.
    WithValue,
    /// An option, and the next argument may be its value.
    Option,
    Operand,
}

impl Family {
    fn program(self, args: &[String]) -> Option<Program<'_>> {
        match self {
            Self::Python => python_program(args),
            Self::Java => java_program(args),
            Self::Node if args.first().is_some_and(|first| first == "run") => {
                self.script(args.get(1..)?)
            }
            Self::Node | Self::Shell | Self::Script => self.script(args),
        }
    }

    /// The first argument that is no option: a path or a script file, but
    /// only a script file right after an option, whose value it may be.
    fn script(self, args: &[String]) -> Option<Program<'_>> {
        let mut rest = args.iter();
        let mut after_option = false;
        while let Some(argument) = rest.next() {
            match self.argument(argument) {
                Argument::Code => return None,
                Argument::WithValue => {
                    rest.next();
                    after_option = false;
                }
                Argument::Option => after_option = !argument.contains('='),
                Argument::Operand => {
                    let is_path = argument.contains('/') && !after_option;
                    let is_script = is_path || script_stem(argument).is_some();
                    return is_script.then_some(Program::Script(argument));
                }
            }
        }
        None
    }

    fn argument(self, argument: &str) -> Argument {
        const NODE_WITH_VALUE: &str = "-r --require --loader --experimental-loader --import \
            --input-type --env-file -C --conditions --run --title --disable-warning --watch-path \
            --redirect-warnings --report-dir";
        let is = |options| is_one_of(options, argument);
        let letters = argument.strip_prefix(['-', '+']);
        match (self, letters) {
            (_, None) => Argument::Operand,
            (Self::Node, _) if is("-e --eval -p --print") => Argument::Code,
            (Self::Node, _) if is(NODE_WITH_VALUE) => Argument::WithValue,
            (Self::Script, _) if is("-c -e -E -r") => Argument::Code,
            (Self::Shell, _) if is("--rcfile --init-file") => Argument::WithValue,
            // A shell's letters can stand together: `c` runs code, `s` reads
            // it from standard input, `o` as the last one takes a value.
            (Self::Shell, Some(letters)) if !letters.starts_with('-') => {
                if letters.contains(['c', 's']) {
                    Argument::Code
                } else if letters.ends_with(['o', 'O']) {
                    Argument::WithValue
                } else {
                    Argument::Option
                }
            }
            _ => Argument::Option,
        }
    }
}

/// Python's options are fixed: single-letter flags (combinable, `-uB`),
/// `-X`/`-W`/`--check-hash-based-pycs` take a value, `-c` runs code and
/// `-m` a module; the first other argument is the script.
fn python_program(args: &[String]) -> Option<Program<'_>> {
    let mut rest = args.iter();
    while let Some(argument) = rest.next() {
        if argument.starts_with("--") {
            if argument == "--check-hash-based-pycs" {
                rest.next();
            }
            continue;
        }
        let Some(flags) = argument.strip_prefix('-') else {
            return Some(Program::Script(argument));
        };
        let Some((at, flag)) = flags
            .char_indices()
            .find(|(_, flag)| "cmXW".contains(*flag))
        else {
            if flags.is_empty() {
                // The program comes from standard input.
                return None;
            }
            continue;
        };
        let value = flags.get(at + 1..).filter(|value| !value.is_empty());
        let value = value.or_else(|| rest.next().map(String::as_str));
        match flag {
            'c' => return None,
            'm' => return value.map(module_name).map(Program::Called),
            _ => {}
        }
    }
    None
}

/// Java: the launcher's options are known in full. Those listed take a
/// value, `@file` reads options from a file, `-jar` names the archive and
/// `-m` the module; otherwise the first other argument is the main class
/// or a source file.
fn java_program(args: &[String]) -> Option<Program<'_>> {
    const WITH_VALUE: &str = "-cp -classpath --class-path -p --module-path --upgrade-module-path \
        --add-modules --enable-native-access --limit-modules --add-reads --add-exports \
        --add-opens --patch-module --source -d --describe-module";
    let class = |path: &str| {
        let name = path.rsplit(['.', '/']).next().unwrap_or(path);
        Some(Program::Called(name.to_owned()))
    };
    let mut rest = args.iter();
    while let Some(argument) = rest.next() {
        let extension = Path::new(argument).extension();
        match argument.as_str() {
            "-jar" => return rest.next().map(String::as_str).map(Program::Script),
            "-m" | "--module" => return class(rest.next()?),
            option if is_one_of(WITH_VALUE, option) => {
                rest.next();
            }
            option if option.starts_with(['-', '@']) => {}
            source if extension.is_some_and(|it| it.eq_ignore_ascii_case("java")) => {
                return Some(Program::Script(source));
            }
            name => return class(name),
        }
    }
    None
}

/// `vllm.entrypoints.openai.api_server` → `vllm.api_server`: the package
/// and the entry, without a trailing `__main__`; a notebook's kernel by its
/// better known name.
fn module_name(module: &str) -> String {
    let mut parts: Vec<&str> = module.split('.').filter(|part| !part.is_empty()).collect();
    if parts.len() > 1 {
        parts.pop_if(|last| *last == "__main__");
    }
    match *parts.as_slice() {
        [] => module.to_owned(),
        ["ipykernel" | "ipykernel_launcher"] => "jupyter".to_owned(),
        [package, _, .., entry] => format!("{package}.{entry}"),
        _ => parts.join("."),
    }
}

/// The script's file name without its directory and script extension.
fn script_name(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    script_stem(file).unwrap_or(file)
}

/// `name` without its extension when that is a script's.
fn script_stem(name: &str) -> Option<&str> {
    let (stem, extension) = name.rsplit_once('.')?;
    is_one_of(SCRIPT_EXTENSIONS, &extension.to_ascii_lowercase()).then_some(stem)
}

/// The executable's name: the first word of `argv[0]` without its
/// directory (a title set by the program may hold spaces).
fn executable_name(first: &str) -> String {
    let word = first.split(' ').next().unwrap_or(first);
    sanitize_command_name(word.rsplit('/').next().unwrap_or(word))
}

/// `comm`, or the executable's name when the kernel cut that to `comm`.
fn full_comm<'a>(comm: &'a str, executable: &'a str) -> &'a str {
    let is_cut = comm.len() >= COMM_LIMIT && executable.starts_with(comm);
    if is_cut { executable } else { comm }
}

/// `python`, not `python3.12` or the thread name `pt_main_thread`.
fn interpreter_name<'a>(executable: &'a str, comm: &'a str) -> &'a str {
    let known = [executable, comm]
        .into_iter()
        .find(|name| family(name).is_some());
    let name = known.unwrap_or(comm).trim_start_matches('-');
    if family(name) == Some(Family::Python) {
        "python"
    } else {
        name
    }
}

/// The nearest folder of the script, or of the working folder for a script
/// given without one, that may be a project's: no common folder, no hidden
/// one and nobody's home.
fn project_folder(script: Option<&str>, cwd: impl FnOnce() -> Option<String>) -> Option<String> {
    let folder = script.and_then(|path| path.rsplit_once('/'));
    let path = match folder {
        Some((folder, _)) if folder.starts_with('/') => folder.to_owned(),
        Some((folder, _)) => format!("{}/{folder}", cwd()?),
        None => cwd()?,
    };
    let is_name = |part: &&str| !matches!(*part, "" | "." | "..");
    let parts: Vec<&str> = path.split('/').filter(is_name).collect();
    let mut nearest = parts.iter().enumerate().rev();
    let (_, project) = nearest.find(|(depth, part)| {
        let is_home = *depth == 1 && parts.first() == Some(&"home");
        !is_home && !part.starts_with('.') && !is_one_of(COMMON_FOLDERS, part)
    })?;
    Some(sanitize_command_name(project))
}

/// `folder/name` within [`MAX_NAME_CHARS`]: the folder gives way first, to
/// [`MIN_FOLDER_CHARS`], then the name.
fn in_folder(folder: Option<String>, name: &str) -> String {
    let Some(folder) = folder else {
        return shorten(name, MAX_NAME_CHARS);
    };
    let room_beside = |text: &str| MAX_NAME_CHARS.saturating_sub(text.chars().count() + 1);
    let folder = shorten(&folder, room_beside(name).max(MIN_FOLDER_CHARS));
    let name = shorten(name, room_beside(&folder));
    format!("{folder}/{name}")
}

/// `text` within `limit` characters, cut with `…`.
fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let kept = text.chars().take(limit.saturating_sub(1));
    kept.chain(['…']).collect()
}

#[cfg(test)]
mod tests;

//! Optional OS-level write confinement for shell commands.
//!
//! When `[runtime] shell_sandbox = "repo"` is enabled, `bash` commands run
//! with writes restricted to the repository root (plus the system temp
//! directory and `/dev/null`). Reads remain allowed so ordinary toolchains
//! still work. macOS uses `sandbox-exec`; Linux prefers `bubblewrap` when it
//! is installed and otherwise falls back to Landlock.

use std::path::{Path, PathBuf};

use crate::config::ShellSandboxMode;

/// Portability wrapper for sandboxes enforced inside the child process rather
/// than by rewriting its command line.
#[derive(Debug, Clone, Default)]
pub struct ProcessSandbox {
    #[cfg(target_os = "linux")]
    pub(crate) landlock: Option<LandlockSandbox>,
}

/// A shell invocation ready to be passed to the process runner.
#[derive(Debug, Clone)]
pub struct SandboxedCommand {
    pub program: String,
    pub args: Vec<String>,
    pub sandbox: Option<ProcessSandbox>,
}

/// Prepare a shell command according to the configured sandbox mode.
pub fn prepare_shell(
    working_dir: &Path,
    command: &str,
    mode: ShellSandboxMode,
) -> Result<SandboxedCommand, String> {
    let plain = || SandboxedCommand {
        program: "sh".to_string(),
        args: vec!["-c".to_string(), command.to_string()],
        sandbox: None,
    };
    match mode {
        ShellSandboxMode::Off => Ok(plain()),
        ShellSandboxMode::Repo => prepare_repo_sandbox(working_dir, command),
    }
}

#[cfg(target_os = "macos")]
fn prepare_repo_sandbox(working_dir: &Path, command: &str) -> Result<SandboxedCommand, String> {
    const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
    if !Path::new(SANDBOX_EXEC).is_file() {
        return Err(
            "shell sandbox unavailable: /usr/bin/sandbox-exec was not found (set runtime.shell_sandbox = \"off\" to disable)"
                .to_string(),
        );
    }
    let root = working_dir
        .canonicalize()
        .unwrap_or_else(|_| working_dir.to_path_buf());
    let profile = macos_repo_profile(&root)?;
    Ok(SandboxedCommand {
        program: SANDBOX_EXEC.to_string(),
        args: vec![
            "-p".to_string(),
            profile,
            "sh".to_string(),
            "-c".to_string(),
            command.to_string(),
        ],
        sandbox: None,
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_repo_profile(root: &Path) -> Result<String, String> {
    let mut writable: Vec<PathBuf> = vec![root.to_path_buf()];
    let temp = std::env::temp_dir();
    if let Ok(canonical) = temp.canonicalize() {
        writable.push(canonical);
    }
    writable.push(temp);
    writable.push(PathBuf::from("/private/tmp"));
    writable.push(PathBuf::from("/tmp"));
    writable.sort();
    writable.dedup();

    let mut profile = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    profile.push_str("(allow file-write*\n");
    for path in &writable {
        profile.push_str("  (subpath ");
        profile.push_str(&profile_quote(path)?);
        profile.push_str(")\n");
    }
    for literal in ["/dev/null", "/dev/tty"] {
        profile.push_str("  (literal ");
        profile.push_str(&profile_quote(Path::new(literal))?);
        profile.push_str(")\n");
    }
    profile.push_str(")\n");
    Ok(profile)
}

#[cfg(target_os = "macos")]
fn profile_quote(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| "shell sandbox cannot represent a non-UTF-8 repository path".to_string())?;
    if text.contains('\n') || text.contains('\r') {
        return Err("shell sandbox cannot represent a path with control characters".to_string());
    }
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{escaped}\""))
}

#[cfg(target_os = "linux")]
fn prepare_repo_sandbox(working_dir: &Path, command: &str) -> Result<SandboxedCommand, String> {
    let root = working_dir
        .canonicalize()
        .unwrap_or_else(|_| working_dir.to_path_buf());
    if let Some(bwrap) = find_in_path("bwrap") {
        return Ok(bwrap_command(&bwrap, &root, command));
    }
    let mut roots = vec![root, std::env::temp_dir(), PathBuf::from("/dev/null")];
    if let Ok(canonical) = std::env::temp_dir().canonicalize() {
        roots.push(canonical);
    }
    let landlock = prepare_landlock(&roots)?;
    Ok(SandboxedCommand {
        program: "sh".to_string(),
        args: vec!["-c".to_string(), command.to_string()],
        sandbox: Some(ProcessSandbox {
            landlock: Some(landlock),
        }),
    })
}

#[cfg(target_os = "linux")]
fn bwrap_command(bwrap: &Path, root: &Path, command: &str) -> SandboxedCommand {
    let root = root.to_string_lossy().to_string();
    let args = vec![
        "--die-with-parent".to_string(),
        "--ro-bind".to_string(),
        "/".to_string(),
        "/".to_string(),
        "--dev".to_string(),
        "/dev".to_string(),
        "--proc".to_string(),
        "/proc".to_string(),
        "--tmpfs".to_string(),
        "/tmp".to_string(),
        "--bind".to_string(),
        root.clone(),
        root.clone(),
        "--chdir".to_string(),
        root,
        "--setenv".to_string(),
        "TMPDIR".to_string(),
        "/tmp".to_string(),
        "sh".to_string(),
        "-c".to_string(),
        command.to_string(),
    ];
    SandboxedCommand {
        program: bwrap.to_string_lossy().to_string(),
        args,
        sandbox: None,
    }
}

#[cfg(target_os = "linux")]
fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

#[cfg(target_os = "linux")]
const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
#[cfg(target_os = "linux")]
const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
#[cfg(target_os = "linux")]
const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
#[cfg(target_os = "linux")]
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
#[cfg(target_os = "linux")]
const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

#[cfg(target_os = "linux")]
const ACCESS_WRITE_FILE: u64 = 1 << 1;
#[cfg(target_os = "linux")]
const ACCESS_REMOVE_DIR: u64 = 1 << 4;
#[cfg(target_os = "linux")]
const ACCESS_REMOVE_FILE: u64 = 1 << 5;
#[cfg(target_os = "linux")]
const ACCESS_MAKE_CHAR: u64 = 1 << 6;
#[cfg(target_os = "linux")]
const ACCESS_MAKE_DIR: u64 = 1 << 7;
#[cfg(target_os = "linux")]
const ACCESS_MAKE_REG: u64 = 1 << 8;
#[cfg(target_os = "linux")]
const ACCESS_MAKE_SOCK: u64 = 1 << 9;
#[cfg(target_os = "linux")]
const ACCESS_MAKE_FIFO: u64 = 1 << 10;
#[cfg(target_os = "linux")]
const ACCESS_MAKE_BLOCK: u64 = 1 << 11;
#[cfg(target_os = "linux")]
const ACCESS_MAKE_SYM: u64 = 1 << 12;
#[cfg(target_os = "linux")]
const ACCESS_REFER: u64 = 1 << 13;
#[cfg(target_os = "linux")]
const ACCESS_TRUNCATE: u64 = 1 << 14;

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
pub(crate) struct LandlockSandbox {
    paths: Vec<(std::ffi::CString, bool)>,
    handled_access: u64,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct LandlockRulesetAttr {
    handled_access_fs: u64,
}

#[cfg(target_os = "linux")]
#[repr(C, packed)]
struct LandlockPathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

#[cfg(target_os = "linux")]
fn prepare_landlock(roots: &[PathBuf]) -> Result<LandlockSandbox, String> {
    use std::os::unix::ffi::OsStrExt;

    let abi = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            std::ptr::null::<libc::c_void>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if abi < 1 {
        return Err(
            "shell sandbox unavailable: bubblewrap is not installed and Linux Landlock is not supported by this kernel (set runtime.shell_sandbox = \"off\" to disable)"
                .to_string(),
        );
    }
    let mut handled_access = ACCESS_WRITE_FILE
        | ACCESS_REMOVE_DIR
        | ACCESS_REMOVE_FILE
        | ACCESS_MAKE_CHAR
        | ACCESS_MAKE_DIR
        | ACCESS_MAKE_REG
        | ACCESS_MAKE_SOCK
        | ACCESS_MAKE_FIFO
        | ACCESS_MAKE_BLOCK
        | ACCESS_MAKE_SYM;
    if abi >= 2 {
        handled_access |= ACCESS_REFER;
    }
    if abi >= 3 {
        handled_access |= ACCESS_TRUNCATE;
    }

    let mut paths = Vec::new();
    for root in roots {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let Ok(metadata) = std::fs::metadata(&root) else {
            continue;
        };
        let path = std::ffi::CString::new(root.as_os_str().as_bytes())
            .map_err(|_| "shell sandbox cannot represent a path containing NUL".to_string())?;
        paths.push((path, metadata.is_file()));
    }
    Ok(LandlockSandbox {
        paths,
        handled_access,
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn apply_landlock(config: &LandlockSandbox) -> std::io::Result<()> {
    let attr = LandlockRulesetAttr {
        handled_access_fs: config.handled_access,
    };
    let ruleset_fd = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const LandlockRulesetAttr,
            std::mem::size_of::<LandlockRulesetAttr>(),
            0u32,
        )
    };
    if ruleset_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let ruleset_fd = ruleset_fd as i32;

    for (path, is_file) in &config.paths {
        let path_fd = unsafe { libc::open(path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if path_fd < 0 {
            let error = std::io::Error::last_os_error();
            unsafe { libc::close(ruleset_fd) };
            return Err(error);
        }
        let allowed = if *is_file {
            config.handled_access & (ACCESS_WRITE_FILE | ACCESS_TRUNCATE)
        } else {
            config.handled_access
        };
        let rule = LandlockPathBeneathAttr {
            allowed_access: allowed,
            parent_fd: path_fd,
        };
        let result = unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd,
                LANDLOCK_RULE_PATH_BENEATH,
                &rule as *const LandlockPathBeneathAttr,
                0u32,
            )
        };
        let error = (result < 0).then(std::io::Error::last_os_error);
        unsafe { libc::close(path_fd) };
        if let Some(error) = error {
            unsafe { libc::close(ruleset_fd) };
            return Err(error);
        }
    }

    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } < 0 {
        let error = std::io::Error::last_os_error();
        unsafe { libc::close(ruleset_fd) };
        return Err(error);
    }
    let result = unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd, 0u32) };
    let error = (result < 0).then(std::io::Error::last_os_error);
    unsafe { libc::close(ruleset_fd) };
    match error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn prepare_repo_sandbox(_working_dir: &Path, _command: &str) -> Result<SandboxedCommand, String> {
    Err(
        "shell sandbox unavailable: repo-only sandboxing is currently supported on macOS and Linux"
            .to_string(),
    )
}

#[cfg(not(unix))]
fn prepare_repo_sandbox(_working_dir: &Path, _command: &str) -> Result<SandboxedCommand, String> {
    Err(
        "shell sandbox unavailable: repo-only sandboxing is currently supported on macOS and Linux"
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_mode_runs_plain_sh() {
        let plan = prepare_shell(Path::new("/repo"), "echo hi", ShellSandboxMode::Off).unwrap();
        assert_eq!(plan.program, "sh");
        assert_eq!(plan.args, vec!["-c".to_string(), "echo hi".to_string()]);
        assert!(plan.sandbox.is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_profile_scopes_writes_to_repo_and_temp() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let profile = macos_repo_profile(&root).unwrap();
        assert!(profile.contains("(deny file-write*)"));
        assert!(profile.contains(&format!("(subpath \"{}\")", root.display())));
        assert!(profile.contains("(literal \"/dev/null\")"));
        let plan = prepare_shell(&root, "echo hi", ShellSandboxMode::Repo).unwrap();
        assert_eq!(plan.program, "/usr/bin/sandbox-exec");
        assert!(plan.args.contains(&"-p".to_string()));
        assert!(
            plan.args
                .ends_with(&["sh".into(), "-c".into(), "echo hi".into()])
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_repo_sandbox_uses_bwrap_or_landlock() {
        let root = tempfile::tempdir().unwrap();
        let plan = prepare_shell(root.path(), "echo hi", ShellSandboxMode::Repo).unwrap();
        if plan.program.ends_with("bwrap") {
            assert!(plan.args.iter().any(|arg| arg == "--ro-bind"));
            assert!(plan.args.iter().any(|arg| arg == "--bind"));
        } else {
            assert_eq!(plan.program, "sh");
            assert!(plan.sandbox.and_then(|s| s.landlock).is_some());
        }
    }
}

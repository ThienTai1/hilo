//! Self-update from the local Hilo source checkout.
//!
//! The TUI exposes this as `/update`. It refuses to touch a checkout with
//! uncommitted tracked changes, fast-forwards with `git pull --ff-only`,
//! rebuilds the release binary, and replaces the currently running executable.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

use crate::error::{HiloError, Result};

/// Environment variable overriding the source checkout used by `/update`.
pub const REPO_ENV: &str = "HILO_REPO_DIR";
/// Set to `1` to skip the GitHub release download and always rebuild from
/// the local source checkout.
pub const SOURCE_ENV: &str = "HILO_UPDATE_SOURCE";

const RELEASE_API: &str = "https://api.github.com/repos/ThienTai1/hilo/releases/latest";
const RELEASE_TIMEOUT: Duration = Duration::from_secs(180);
const GIT_TIMEOUT: Duration = Duration::from_secs(120);
const BUILD_TIMEOUT: Duration = Duration::from_secs(900);

/// Result of a successful self-update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOutcome {
    pub repo_root: PathBuf,
    pub binary: PathBuf,
    pub previous_commit: Option<String>,
    pub commit: Option<String>,
    /// Whether the update moved to a new commit or release.
    pub changed: bool,
    /// Set when the binary came from a published GitHub release.
    pub release_tag: Option<String>,
}

impl UpdateOutcome {
    /// Short human-readable commit for status lines.
    pub fn short_commit(&self) -> Option<String> {
        short_commit(self.commit.as_deref())
    }
}

/// Resolve the Hilo source checkout. `HILO_REPO_DIR` wins; otherwise the
/// compile-time workspace root (`../..` from `crates/core`) is used when it
/// still contains a Git checkout.
pub fn repo_root() -> Result<PathBuf> {
    let override_dir = std::env::var_os(REPO_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    resolve_repo_root(override_dir)
}

fn resolve_repo_root(override_dir: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(dir) = override_dir {
        let root = dir.canonicalize().map_err(|error| {
            HiloError::Update(format!(
                "cannot open source checkout '{}' from {REPO_ENV}: {error}",
                dir.display()
            ))
        })?;
        if !root.join(".git").exists() {
            return Err(HiloError::Update(format!(
                "source checkout '{}' is not a Git repository",
                root.display()
            )));
        }
        return Ok(root);
    }

    let manifest_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_root.parent().and_then(Path::parent)
        && root.join(".git").exists()
    {
        return Ok(root.to_path_buf());
    }

    Err(HiloError::Update(format!(
        "cannot locate the Hilo source checkout; set {REPO_ENV} to a clone of the repository"
    )))
}

/// Update the running binary.
///
/// By default this downloads the latest GitHub release for the current
/// platform and verifies its SHA-256 checksum. If no release is available
/// (or `HILO_UPDATE_SOURCE=1` is set), it falls back to pulling and rebuilding
/// the local source checkout.
///
/// `progress` receives human-readable lines from each step so a presentation
/// client can show live progress without buffering the full command output.
pub async fn self_update<F>(mut progress: F) -> Result<UpdateOutcome>
where
    F: FnMut(String) + Send,
{
    if std::env::var_os(SOURCE_ENV).is_none() {
        match release_update(&mut progress).await {
            Ok(outcome) => return Ok(outcome),
            Err(error) => progress(format!(
                "Release update unavailable ({error}); falling back to the source checkout…"
            )),
        }
    }
    self_update_source(progress).await
}

async fn release_update<F>(progress: &mut F) -> Result<UpdateOutcome>
where
    F: FnMut(String) + Send,
{
    let target = release_target().ok_or_else(|| {
        HiloError::Update(format!(
            "no published release binary for {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    })?;
    let client = reqwest::Client::builder()
        .user_agent(concat!("hilo/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| HiloError::Update(format!("could not build HTTP client: {error}")))?;

    progress("Checking GitHub releases for the latest Hilo build…".into());
    let release: Value =
        with_timeout(
            RELEASE_TIMEOUT,
            async {
                let response =
                    client.get(RELEASE_API).send().await.map_err(|error| {
                        HiloError::Update(format!("release check failed: {error}"))
                    })?;
                if !response.status().is_success() {
                    return Err(HiloError::Update(format!(
                        "release check returned HTTP {}",
                        response.status()
                    )));
                }
                response.json::<Value>().await.map_err(|error| {
                    HiloError::Update(format!("invalid release metadata: {error}"))
                })
            },
            "release check",
        )
        .await?;
    let plan = parse_release(&release, target)?;

    progress(format!("Downloading Hilo {} for {target}…", plan.tag));
    let bytes = download(&client, &plan.url).await?;
    if let Some(url) = &plan.checksum_url {
        let checksum = download_text(&client, url).await?;
        verify_checksum(&bytes, &checksum)?;
        progress("Verified SHA-256 checksum".into());
    }
    let temp = write_temp_binary(&bytes)?;
    let current = current_exe()?;
    let binary = replace_executable(&temp, &current);
    let _ = std::fs::remove_file(&temp);
    let binary = binary?;
    progress(format!(
        "Installed Hilo {} at {}",
        plan.tag,
        binary.display()
    ));

    Ok(UpdateOutcome {
        repo_root: PathBuf::new(),
        binary,
        previous_commit: None,
        commit: None,
        changed: true,
        release_tag: Some(plan.tag),
    })
}

#[derive(Debug, PartialEq, Eq)]
struct ReleasePlan {
    tag: String,
    url: String,
    checksum_url: Option<String>,
}

/// Pick the raw binary asset and optional `.sha256` checksum for `target`.
fn parse_release(release: &Value, target: &str) -> Result<ReleasePlan> {
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .ok_or_else(|| HiloError::Update("release metadata has no tag_name".into()))?;
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| HiloError::Update("release metadata has no assets".into()))?;
    let asset_name = format!("hilo-{target}");
    let checksum_name = format!("{asset_name}.sha256");
    let mut url = None;
    let mut checksum_url = None;
    for asset in assets {
        let Some(name) = asset.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(download) = asset.get("browser_download_url").and_then(Value::as_str) else {
            continue;
        };
        if name == asset_name {
            url = Some(download.to_string());
        } else if name == checksum_name {
            checksum_url = Some(download.to_string());
        }
    }
    let url = url.ok_or_else(|| {
        HiloError::Update(format!(
            "release {tag} has no '{asset_name}' asset for this platform"
        ))
    })?;
    Ok(ReleasePlan {
        tag: tag.to_string(),
        url,
        checksum_url,
    })
}

fn release_target() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("x86_64-apple-darwin")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("x86_64-unknown-linux-gnu")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("aarch64-unknown-linux-gnu")
    } else {
        None
    }
}

async fn download(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    with_timeout(
        RELEASE_TIMEOUT,
        async {
            let response = client
                .get(url)
                .send()
                .await
                .map_err(|error| HiloError::Update(format!("download failed: {error}")))?;
            if !response.status().is_success() {
                return Err(HiloError::Update(format!(
                    "download returned HTTP {}",
                    response.status()
                )));
            }
            response
                .bytes()
                .await
                .map(|bytes| bytes.to_vec())
                .map_err(|error| HiloError::Update(format!("download failed: {error}")))
        },
        "binary download",
    )
    .await
}

async fn download_text(client: &reqwest::Client, url: &str) -> Result<String> {
    with_timeout(
        RELEASE_TIMEOUT,
        async {
            let response =
                client.get(url).send().await.map_err(|error| {
                    HiloError::Update(format!("checksum download failed: {error}"))
                })?;
            if !response.status().is_success() {
                return Err(HiloError::Update(format!(
                    "checksum download returned HTTP {}",
                    response.status()
                )));
            }
            response
                .text()
                .await
                .map_err(|error| HiloError::Update(format!("checksum download failed: {error}")))
        },
        "checksum download",
    )
    .await
}

fn verify_checksum(bytes: &[u8], checksum: &str) -> Result<()> {
    let expected = checksum
        .split_whitespace()
        .next()
        .map(str::trim)
        .filter(|value| value.len() == 64)
        .ok_or_else(|| HiloError::Update("release checksum file is malformed".into()))?;
    let actual = format!("{:x}", Sha256::digest(bytes));
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(HiloError::Update(
            "downloaded binary failed SHA-256 checksum verification".into(),
        ));
    }
    Ok(())
}

fn write_temp_binary(bytes: &[u8]) -> Result<PathBuf> {
    let path = std::env::temp_dir().join(format!(
        "hilo-release-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::write(&path, bytes).map_err(|error| {
        HiloError::Update(format!("could not stage downloaded binary: {error}"))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(
            |error| {
                let _ = std::fs::remove_file(&path);
                HiloError::Update(format!(
                    "could not make downloaded binary executable: {error}"
                ))
            },
        )?;
    }
    Ok(path)
}

fn current_exe() -> Result<PathBuf> {
    std::env::current_exe().map_err(|error| {
        HiloError::Update(format!(
            "cannot locate the running Hilo executable: {error}"
        ))
    })
}

/// Pull, rebuild, and replace the running binary from the local checkout.
///
/// `progress` receives human-readable lines from each step so a presentation
/// client can show live progress without buffering the full command output.
pub async fn self_update_source<F>(mut progress: F) -> Result<UpdateOutcome>
where
    F: FnMut(String) + Send,
{
    let repo = repo_root()?;
    progress(format!("Hilo source: {}", repo.display()));

    let previous_commit = git_commit(&repo).await;
    let status = capture(
        "git",
        &["status", "--porcelain", "--untracked-files=no"],
        &repo,
    )
    .await?;
    if !status.trim().is_empty() {
        return Err(HiloError::Update(
            "source checkout has uncommitted changes; commit or stash them before /update".into(),
        ));
    }

    progress("Pulling latest Hilo source…".into());
    with_timeout(
        GIT_TIMEOUT,
        run_streaming("git", &["pull", "--ff-only"], &repo, &mut progress),
        "git pull",
    )
    .await?;
    let commit = git_commit(&repo).await;
    let changed = previous_commit.is_some() && previous_commit != commit;

    progress("Building release binary (cargo build --release)…".into());
    with_timeout(
        BUILD_TIMEOUT,
        run_streaming("cargo", &["build", "--release"], &repo, &mut progress),
        "cargo build",
    )
    .await?;

    let built = repo
        .join("target")
        .join("release")
        .join(format!("hilo{}", std::env::consts::EXE_SUFFIX));
    if !built.is_file() {
        return Err(HiloError::Update(format!(
            "build completed without producing {}",
            built.display()
        )));
    }
    let current = current_exe()?;
    let binary = replace_executable(&built, &current)?;
    progress(format!("Installed updated binary at {}", binary.display()));

    Ok(UpdateOutcome {
        repo_root: repo,
        binary,
        previous_commit,
        commit,
        changed,
        release_tag: None,
    })
}

async fn with_timeout<F, T>(limit: Duration, future: F, label: &str) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    match tokio::time::timeout(limit, future).await {
        Ok(result) => result,
        Err(_) => Err(HiloError::Update(format!(
            "{label} timed out after {}s",
            limit.as_secs()
        ))),
    }
}

async fn git_commit(repo: &Path) -> Option<String> {
    let output = capture("git", &["rev-parse", "HEAD"], repo).await.ok()?;
    let commit = output.trim();
    (!commit.is_empty()).then(|| commit.to_string())
}

async fn capture(program: &str, args: &[&str], cwd: &Path) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| HiloError::Update(format!("could not run {program}: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("command failed");
        return Err(HiloError::Update(format!(
            "{program} {} failed: {detail}",
            args.join(" ")
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn run_streaming<F>(program: &str, args: &[&str], cwd: &Path, progress: &mut F) -> Result<()>
where
    F: FnMut(String) + Send,
{
    let label = format!("{program} {}", args.join(" "));
    let mut child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("CARGO_TERM_COLOR", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| HiloError::Update(format!("could not run `{label}`: {error}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| HiloError::Update(format!("`{label}` did not expose stdout")))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| HiloError::Update(format!("`{label}` did not expose stderr")))?;
    let mut stdout_lines = BufReader::new(stdout).lines();
    let mut stderr_lines = BufReader::new(stderr).lines();
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut tail = Vec::new();

    while !(stdout_done && stderr_done) {
        tokio::select! {
            line = stdout_lines.next_line(), if !stdout_done => match line {
                Ok(Some(line)) => emit_line(&line, progress, &mut tail),
                Ok(None) => stdout_done = true,
                Err(_) => stdout_done = true,
            },
            line = stderr_lines.next_line(), if !stderr_done => match line {
                Ok(Some(line)) => emit_line(&line, progress, &mut tail),
                Ok(None) => stderr_done = true,
                Err(_) => stderr_done = true,
            },
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|error| HiloError::Update(format!("could not wait for `{label}`: {error}")))?;
    if !status.success() {
        let code = status
            .code()
            .map(|code| code.to_string())
            .unwrap_or_else(|| "signal".into());
        let detail = if tail.is_empty() {
            String::new()
        } else {
            format!(": {}", tail.join(" | "))
        };
        return Err(HiloError::Update(format!(
            "`{label}` failed (exit {code}){detail}"
        )));
    }
    Ok(())
}

fn emit_line<F>(line: &str, progress: &mut F, tail: &mut Vec<String>)
where
    F: FnMut(String) + Send,
{
    let line = line.trim_end_matches('\r').trim_end();
    if line.is_empty() {
        return;
    }
    tail.push(line.to_string());
    if tail.len() > 4 {
        tail.remove(0);
    }
    progress(line.to_string());
}

/// Atomically swap `destination` with a copy of `source`. On Unix this works
/// while `destination` is the currently running executable.
fn replace_executable(source: &Path, destination: &Path) -> Result<PathBuf> {
    let source = source.canonicalize().map_err(|error| {
        HiloError::Update(format!(
            "cannot resolve built binary '{}': {error}",
            source.display()
        ))
    })?;
    let destination = destination
        .canonicalize()
        .unwrap_or_else(|_| destination.to_path_buf());
    if source == destination {
        return Ok(destination);
    }

    let parent = destination.parent().ok_or_else(|| {
        HiloError::Update(format!(
            "cannot determine the directory of '{}'",
            destination.display()
        ))
    })?;
    let name = destination
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "hilo".into());
    let temp = parent.join(format!(".{name}.update-{}", std::process::id()));
    let copy_result = std::fs::copy(&source, &temp).and_then(|_| {
        if let Ok(metadata) = std::fs::metadata(&source) {
            std::fs::set_permissions(&temp, metadata.permissions())?;
        }
        std::fs::rename(&temp, &destination)
    });
    if let Err(error) = copy_result {
        let _ = std::fs::remove_file(&temp);
        return Err(HiloError::Update(format!(
            "built the new binary at {}, but could not replace {}: {error}",
            source.display(),
            destination.display()
        )));
    }
    Ok(destination)
}

fn short_commit(commit: Option<&str>) -> Option<String> {
    let commit = commit?.trim();
    (!commit.is_empty()).then(|| commit.chars().take(7).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_an_explicit_git_checkout() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let root = resolve_repo_root(Some(dir.path().to_path_buf())).unwrap();
        assert_eq!(root, dir.path().canonicalize().unwrap());
    }

    #[test]
    fn rejects_an_explicit_checkout_without_git_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let error = resolve_repo_root(Some(dir.path().to_path_buf())).unwrap_err();
        assert!(error.to_string().contains("not a Git repository"));
    }

    #[test]
    fn replace_executable_swaps_the_binary_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("new-hilo");
        let destination = dir.path().join("hilo");
        std::fs::write(&source, b"new binary").unwrap();
        std::fs::write(&destination, b"old binary").unwrap();

        let installed = replace_executable(&source, &destination).unwrap();
        assert_eq!(installed, destination.canonicalize().unwrap());
        assert_eq!(std::fs::read(&destination).unwrap(), b"new binary");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".update-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn replace_executable_is_a_noop_for_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("hilo");
        std::fs::write(&binary, b"same").unwrap();
        let installed = replace_executable(&binary, &binary).unwrap();
        assert_eq!(installed, binary.canonicalize().unwrap());
        assert_eq!(std::fs::read(&binary).unwrap(), b"same");
    }

    #[test]
    fn parses_the_matching_release_binary_and_checksum() {
        let release = serde_json::json!({
            "tag_name": "v0.3.0",
            "assets": [
                { "name": "hilo-x86_64-apple-darwin", "browser_download_url": "https://example.test/other" },
                { "name": "hilo-aarch64-apple-darwin", "browser_download_url": "https://example.test/hilo" },
                { "name": "hilo-aarch64-apple-darwin.sha256", "browser_download_url": "https://example.test/hilo.sha256" }
            ]
        });
        let plan = parse_release(&release, "aarch64-apple-darwin").unwrap();
        assert_eq!(plan.tag, "v0.3.0");
        assert_eq!(plan.url, "https://example.test/hilo");
        assert_eq!(
            plan.checksum_url.as_deref(),
            Some("https://example.test/hilo.sha256")
        );
    }

    #[test]
    fn rejects_release_metadata_without_the_platform_asset() {
        let release = serde_json::json!({
            "tag_name": "v0.3.0",
            "assets": [
                { "name": "hilo-x86_64-apple-darwin", "browser_download_url": "https://example.test/hilo" }
            ]
        });
        let error = parse_release(&release, "aarch64-apple-darwin").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no 'hilo-aarch64-apple-darwin' asset")
        );
    }

    #[test]
    fn verifies_sha256_checksums() {
        let bytes = b"hilo binary";
        let digest = format!("{:x}", Sha256::digest(bytes));
        verify_checksum(bytes, &format!("{digest}  hilo-target\n")).unwrap();
        verify_checksum(bytes, &digest.to_uppercase()).unwrap();
        assert!(verify_checksum(b"tampered", &digest).is_err());
        assert!(verify_checksum(bytes, "not-a-checksum").is_err());
    }

    #[test]
    fn reports_a_release_target_for_supported_platforms() {
        let target = release_target();
        assert!(target.is_some());
    }

    #[test]
    fn shortens_commit_hashes_for_status_lines() {
        assert_eq!(
            short_commit(Some("0123456789abcdef")),
            Some("0123456".into())
        );
        assert_eq!(short_commit(Some("  ")), None);
        assert_eq!(short_commit(None), None);
    }
}

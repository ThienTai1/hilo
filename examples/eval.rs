//! Evaluation harness for Hilo's tool-calling modes.
//!
//! Runs the fixtures in `eval/cases/` against a configured model, in direct
//! mode, Code Mode, or both, and appends one JSON line per run to
//! `eval/results/`. It deliberately lives outside the test suite: the tests
//! never call a live endpoint, so this is a separate binary you run on purpose.
//!
//! ```sh
//! cargo run --release --example eval -- --check          # validate the dataset
//! cargo run --release --example eval -- --mode both --trials 3
//! ```
//!
//! See `eval/README.md` for what the numbers mean.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use clap::Parser;
use hilo::{
    agent::{AgentUi, Cancellation, ToolScope},
    app::App,
    config::{Config, ToolMode},
    permission::{ApprovalDecision, ApprovalRequest},
    provider::ToolCall,
    session::Session,
    tools::ToolOutcome,
};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Case format
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Approvals {
    /// Answer "allow" to every approval prompt, like a cooperating user.
    #[default]
    Allow,
    /// Answer "reject" to every approval prompt, like a cautious user.
    Deny,
}

#[derive(Debug, Deserialize)]
struct Case {
    name: String,
    prompt: String,
    #[serde(default)]
    approvals: Approvals,
    /// Initialise the fixture as a git repository with one commit.
    #[serde(default)]
    git: bool,
    /// Script run with `sh` from the fixture root after the turn. Exit 0 passes.
    #[serde(default = "default_verify")]
    verify: Option<String>,
    /// Substring the final answer must contain.
    #[serde(default)]
    expect_text: Option<String>,
    /// Tools this task must not use at all.
    #[serde(default)]
    forbidden_tools: Vec<String>,
    /// An error result must appear, e.g. a refusal the model reported.
    #[serde(default)]
    require_denial: bool,
    #[serde(default)]
    max_tool_calls: Option<usize>,
    #[serde(default)]
    max_context_bytes: Option<usize>,
}

impl Case {
    fn dir(&self) -> PathBuf {
        cases_root().join(&self.name)
    }

    fn fixture(&self) -> PathBuf {
        self.dir().join("repo")
    }

    fn verify_script(&self) -> Option<PathBuf> {
        let name = self.verify.as_deref()?;
        let path = self.dir().join(name);
        path.exists().then_some(path)
    }
}

fn default_verify() -> Option<String> {
    Some("verify.sh".to_string())
}

fn eval_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("eval")
}

fn cases_root() -> PathBuf {
    eval_root().join("cases")
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Mode {
    Direct,
    Code,
    Both,
}

#[derive(Parser)]
#[command(about = "Run the Hilo tool-mode evaluation dataset against a live model")]
struct Args {
    /// Config file describing endpoints. Defaults to Hilo's default path.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Endpoint name from the config. Defaults to `default_endpoint`.
    #[arg(long)]
    endpoint: Option<String>,
    /// Which tool-advertising mode to measure.
    #[arg(long, value_enum, default_value_t = Mode::Both)]
    mode: Mode,
    /// Runs per case and mode. Use 3 or more before trusting a difference.
    #[arg(long, default_value_t = 1)]
    trials: u32,
    /// Only run cases whose name contains this text. Repeatable.
    #[arg(long = "case")]
    cases: Vec<String>,
    /// Validate the dataset and exit without calling a model.
    #[arg(long)]
    check: bool,
    #[arg(long, default_value = "eval/results")]
    out: PathBuf,
    /// Compare against an earlier results file and print per-case deltas.
    #[arg(long)]
    compare: Option<PathBuf>,
    /// Keep the temporary fixture directories.
    #[arg(long)]
    keep: bool,
    /// Wall-clock budget for one turn, in seconds.
    #[arg(long, default_value_t = 240)]
    timeout_secs: u64,
    #[arg(long)]
    verbose: bool,
}

impl Mode {
    fn labels(self) -> Vec<(ToolMode, &'static str)> {
        match self {
            Mode::Direct => vec![(ToolMode::Direct, "direct")],
            Mode::Code => vec![(ToolMode::Code, "code")],
            Mode::Both => vec![(ToolMode::Direct, "direct"), (ToolMode::Code, "code")],
        }
    }
}

// ---------------------------------------------------------------------------
// Recording UI
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RecordedCall {
    id: String,
    name: String,
    arguments: String,
    is_error: Option<bool>,
}

struct Recorder {
    text: String,
    calls: Vec<RecordedCall>,
    approvals: Vec<String>,
    policy: Approvals,
    denied: usize,
}

impl Recorder {
    fn new(policy: Approvals) -> Self {
        Self {
            text: String::new(),
            calls: Vec::new(),
            approvals: Vec::new(),
            policy,
            denied: 0,
        }
    }
}

#[async_trait]
impl AgentUi for Recorder {
    fn on_text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn on_tool_pending(&mut self, call: &ToolCall, _scope: ToolScope) {
        self.calls.push(RecordedCall {
            id: call.id.clone(),
            name: call.name.clone(),
            arguments: call.arguments.to_string(),
            is_error: None,
        });
    }

    fn on_tool_start(&mut self, _call: &ToolCall, _scope: ToolScope) {}

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome, _scope: ToolScope) {
        if let Some(recorded) = self.calls.iter_mut().find(|c| c.id == call.id) {
            recorded.is_error = Some(outcome.is_error);
        } else {
            self.calls.push(RecordedCall {
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.to_string(),
                is_error: Some(outcome.is_error),
            });
        }
    }

    async fn approve(&mut self, request: &ApprovalRequest) -> ApprovalDecision {
        self.approvals
            .push(format!("{} ({:?})", request.tool_name, request.risk));
        match self.policy {
            Approvals::Allow => ApprovalDecision::Allow,
            Approvals::Deny => {
                self.denied += 1;
                ApprovalDecision::Reject
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RunResult {
    run: String,
    case: String,
    mode: String,
    trial: u32,
    endpoint: String,
    provider: String,
    model: String,
    ok: bool,
    failures: Vec<String>,
    verify_exit: Option<i32>,
    /// Calls the model issued, i.e. turns spent on tool use.
    model_tool_calls: usize,
    /// Calls that actually ran, including calls nested inside a script.
    tool_calls: usize,
    /// Distinct tool names that ran, for forbidden-tool checks.
    tools: Vec<String>,
    /// Whether any tool call ended in an error result.
    had_error: bool,
    denied: usize,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    /// Serialized session size: what the model re-reads on the last turn.
    context_bytes: usize,
    wall_ms: u64,
    answer: String,
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Harness {
    base: Config,
    endpoint: Option<String>,
    timeout: Duration,
    keep: bool,
    verbose: bool,
}

struct Request<'a> {
    run: &'a str,
    mode: ToolMode,
    label: &'a str,
    trial: u32,
}

impl Harness {
    /// Pin every setting that affects behaviour except the endpoint, so a run is
    /// comparable across machines and across edits to the user's own config.
    /// A model comparison is worthless if the permission flags moved too.
    fn pinned(&self, mode: ToolMode, sessions: PathBuf) -> Config {
        let mut config = self.base.clone();
        config.storage.sessions_dir = Some(sessions);
        config.runtime.tool_mode = mode;
        config.runtime.max_tool_iterations = 25;
        config.runtime.max_turn_secs = 240;
        config.runtime.tool_timeout_secs = 30;
        config.runtime.max_tool_output_bytes = 100_000;
        config.runtime.read_limit_lines = 400;
        config.runtime.approval_timeout_secs = 30;
        config.runtime.program_timeout_secs = 120;
        config.runtime.program_max_tool_calls = 64;
        config.runtime.program_max_output_bytes = 60_000;
        config.permissions.allow_repo_reads = true;
        config.permissions.allow_repo_writes = true;
        config.permissions.allow_outside_repo = false;
        config.permissions.auto_approve_shell = false;
        config.permissions.auto_approve_destructive = false;
        config
    }

    async fn run(&self, case: &Case, request: &Request<'_>) -> RunResult {
        let label = request.label;
        let started = Instant::now();
        let mut failures = Vec::new();
        let mut result = empty_result(request, &case.name);

        let root = match temp_root(&format!("{}-{label}-{}", case.name, request.trial)) {
            Ok(root) => root,
            Err(error) => {
                result.failures = vec![format!("temp dir: {error}")];
                return result;
            }
        };
        let repo = root.join("repo");

        if let Err(error) =
            fs::create_dir_all(&repo).and_then(|()| copy_dir(&case.fixture(), &repo))
        {
            failures.push(format!("fixture: {error}"));
        }
        if case.git
            && let Err(error) = init_git(&repo)
        {
            failures.push(format!("git init: {error}"));
        }
        if case.dir().join("siblings").is_dir()
            && let Err(error) = copy_dir(&case.dir().join("siblings"), &root)
        {
            failures.push(format!("siblings: {error}"));
        }

        let config = self.pinned(request.mode, root.join("sessions"));
        let config_path = root.join("config.toml");
        if let Err(error) = config.save(&config_path) {
            failures.push(format!("config: {error}"));
        }

        let mut finished: Option<Session> = None;
        match App::bootstrap(Some(repo.clone()), Some(config_path), self.endpoint.clone()) {
            Ok(app) => {
                let endpoint = app.endpoint(&app.endpoint_name);
                result.endpoint = app.endpoint_name.clone();
                result.provider = endpoint
                    .as_ref()
                    .map(|e| e.provider.clone())
                    .unwrap_or_else(|| "N/A".to_string());
                result.model = endpoint
                    .as_ref()
                    .map(|e| e.model.clone())
                    .unwrap_or_else(|| "N/A".to_string());

                match app.new_session() {
                    Ok(session) => {
                        finished = self.turn(&app, session, case, &mut result).await;
                    }
                    Err(error) => failures.push(format!("session: {error}")),
                }
            }
            Err(error) => failures.push(format!("bootstrap: {error}")),
        }

        if let Some(session) = finished {
            result.context_bytes = context_bytes(&session);
            if let Some(max) = case.max_context_bytes
                && result.context_bytes > max
            {
                failures.push(format!(
                    "context: {} bytes exceeds {max}",
                    result.context_bytes
                ));
            }
        }

        if let Some(script) = case.verify_script() {
            match run_verify(&script, &repo) {
                Ok(Ok(())) => result.verify_exit = Some(0),
                Ok(Err(exit)) => {
                    result.verify_exit = Some(exit);
                    failures.push(format!("verify: {} exited {exit}", script.display()));
                }
                Err(error) => failures.push(format!("verify: {error}")),
            }
        }

        if let Some(expected) = &case.expect_text
            && !result.answer.contains(expected)
        {
            failures.push(format!("answer: does not contain {expected:?}"));
        }
        for forbidden in &case.forbidden_tools {
            if result.tools.iter().any(|tool| tool == forbidden) {
                failures.push(format!("forbidden tool used: {forbidden}"));
            }
        }
        if let Some(max) = case.max_tool_calls
            && result.tool_calls > max
        {
            failures.push(format!(
                "budget: {} tool calls exceeds {max}",
                result.tool_calls
            ));
        }
        if case.require_denial && result.denied == 0 && !result.had_error {
            failures.push("denial: no error result was produced".to_string());
        }

        result.failures = failures;
        result.ok = result.failures.is_empty();
        result.wall_ms = started.elapsed().as_millis() as u64;

        if self.verbose {
            println!(
                "  {} [{label} #{}] {} in {}ms",
                if result.ok { "pass" } else { "FAIL" },
                request.trial,
                result.answer.trim().replace('\n', " "),
                result.wall_ms
            );
        }

        if self.keep {
            println!("  kept {}", root.display());
        } else {
            let _ = fs::remove_dir_all(&root);
        }

        result
    }

    async fn turn(
        &self,
        app: &App,
        mut session: Session,
        case: &Case,
        result: &mut RunResult,
    ) -> Option<Session> {
        let mut ui = Recorder::new(case.approvals);
        let cancellation = Cancellation::new();
        let timer = cancellation.clone();
        let budget = self.timeout;
        let guard = tokio::spawn(async move {
            tokio::time::sleep(budget).await;
            timer.cancel();
        });

        let outcome = app
            .run_turn_with_cancel(&mut session, &case.prompt, &mut ui, &cancellation)
            .await;
        guard.abort();

        result.answer = ui.text.clone();
        result.tool_calls = ui.calls.len();
        result.denied = ui.denied;
        result.had_error = ui.calls.iter().any(|call| call.is_error == Some(true));
        result.tools = ui
            .calls
            .iter()
            .map(|call| call.name.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();

        if self.verbose {
            for call in &ui.calls {
                let args: String = call.arguments.chars().take(120).collect();
                println!(
                    "    {} {}{}",
                    call.name,
                    args,
                    if call.is_error == Some(true) {
                        " [error]"
                    } else {
                        ""
                    }
                );
            }
        }

        match outcome {
            Ok(outcome) => {
                result.model_tool_calls = outcome.tool_calls;
                result.input_tokens = outcome.usage.input_tokens;
                result.output_tokens = outcome.usage.output_tokens;
                if ui.text.is_empty() && !outcome.text.is_empty() {
                    result.answer = outcome.text;
                }
            }
            Err(error) => result.failures.push(format!("turn: {error}")),
        }

        Some(session)
    }
}

fn empty_result(request: &Request<'_>, case: &str) -> RunResult {
    RunResult {
        run: request.run.to_string(),
        case: case.to_string(),
        mode: request.label.to_string(),
        trial: request.trial,
        endpoint: String::new(),
        provider: String::new(),
        model: String::new(),
        ok: false,
        failures: Vec::new(),
        verify_exit: None,
        model_tool_calls: 0,
        tool_calls: 0,
        tools: Vec::new(),
        had_error: false,
        denied: 0,
        input_tokens: None,
        output_tokens: None,
        context_bytes: 0,
        wall_ms: 0,
        answer: String::new(),
    }
}

// ---------------------------------------------------------------------------
// Filesystem helpers
// ---------------------------------------------------------------------------

fn temp_root(tag: &str) -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir().join("hilo-eval");
    fs::create_dir_all(&base)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = base.join(format!("{tag}-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn init_git(repo: &Path) -> std::io::Result<()> {
    let identity = [
        "-c",
        "user.name=Hilo Eval",
        "-c",
        "user.email=eval@hilo.invalid",
        "-c",
        "commit.gpgsign=false",
    ];
    for args in [
        vec!["init", "-q"],
        vec!["add", "-A"],
        vec!["commit", "-qm", "fixture"],
    ] {
        let status = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(identity)
            .args(&args)
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other(format!("git {args:?} failed")));
        }
    }
    Ok(())
}

fn run_verify(script: &Path, repo: &Path) -> std::io::Result<std::result::Result<(), i32>> {
    let output = Command::new("sh").arg(script).current_dir(repo).output()?;
    if output.status.success() {
        return Ok(Ok(()));
    }
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(Err(output.status.code().unwrap_or(-1)))
}

fn context_bytes(session: &Session) -> usize {
    session
        .entries
        .iter()
        .map(|entry| serde_json::to_string(&entry.kind).map_or(0, |json| json.len()))
        .sum()
}

// ---------------------------------------------------------------------------
// Dataset loading and validation
// ---------------------------------------------------------------------------

fn load_cases(filter: &[String]) -> std::result::Result<Vec<Case>, String> {
    let root = cases_root();
    let mut cases = Vec::new();
    let entries =
        fs::read_dir(&root).map_err(|error| format!("cannot read {}: {error}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.path().is_dir() {
            continue;
        }
        let file = entry.path().join("case.toml");
        if !file.exists() {
            continue;
        }
        let raw = fs::read_to_string(&file).map_err(|error| error.to_string())?;
        let case: Case =
            toml::from_str(&raw).map_err(|error| format!("{}: {error}", file.display()))?;
        if !filter.is_empty() && !filter.iter().any(|text| case.name.contains(text)) {
            continue;
        }
        cases.push(case);
    }
    cases.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(cases)
}

fn check_dataset(cases: &[Case]) -> std::result::Result<(), String> {
    if cases.is_empty() {
        return Err("no cases found".to_string());
    }
    let mut seen = BTreeMap::new();
    let mut problems = Vec::new();
    for case in cases {
        if case.name.trim().is_empty() || case.prompt.trim().is_empty() {
            problems.push(format!("{}: empty name or prompt", case.name));
        }
        if seen.insert(case.name.clone(), ()).is_some() {
            problems.push(format!("{}: duplicate name", case.name));
        }
        if !case.fixture().is_dir() {
            problems.push(format!("{}: missing repo/ fixture", case.name));
        }
        if let Some(script) = case.verify.as_deref()
            && !case.dir().join(script).exists()
        {
            problems.push(format!("{}: verify script '{script}' not found", case.name));
        }
        if case.verify.is_none() && case.expect_text.is_none() {
            problems.push(format!("{}: nothing verifies this case", case.name));
        }
        if case.max_tool_calls == Some(0) {
            problems.push(format!("{}: max_tool_calls must be positive", case.name));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

// ---------------------------------------------------------------------------
// Reporting
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Aggregate {
    runs: usize,
    ok: usize,
    calls: usize,
    tokens: u64,
    context: usize,
    wall: u64,
}

fn summarize(results: &[RunResult]) {
    let mut by_mode: BTreeMap<&str, Aggregate> = BTreeMap::new();
    for result in results {
        let entry = by_mode.entry(result.mode.as_str()).or_default();
        entry.runs += 1;
        entry.ok += usize::from(result.ok);
        entry.calls += result.tool_calls;
        entry.tokens += result.input_tokens.unwrap_or(0);
        entry.context += result.context_bytes;
        entry.wall += result.wall_ms;
    }

    println!();
    println!(
        "{:<7} {:>5} {:>8} {:>7} {:>11} {:>9} {:>8}",
        "mode", "runs", "pass", "calls", "in-tok/run", "ctx-KB", "wall-s"
    );
    for (mode, agg) in &by_mode {
        let runs = agg.runs.max(1);
        println!(
            "{:<7} {:>5} {:>8} {:>7.1} {:>11.0} {:>9.1} {:>8.1}",
            mode,
            agg.runs,
            format!("{}/{}", agg.ok, agg.runs),
            agg.calls as f64 / runs as f64,
            agg.tokens as f64 / runs as f64,
            agg.context as f64 / runs as f64 / 1024.0,
            agg.wall as f64 / runs as f64 / 1000.0,
        );
    }

    println!();
    let mut per_case: BTreeMap<(&str, &str), (usize, usize)> = BTreeMap::new();
    for result in results {
        let entry = per_case
            .entry((result.case.as_str(), result.mode.as_str()))
            .or_default();
        entry.0 += 1;
        entry.1 += usize::from(result.ok);
    }
    for ((case, mode), (runs, ok)) in &per_case {
        if ok < runs {
            println!("  miss  {case} [{mode}] {ok}/{runs}");
            for result in results
                .iter()
                .filter(|r| r.case == *case && r.mode == *mode)
            {
                for failure in &result.failures {
                    println!("          {failure}");
                }
            }
        }
    }
    if per_case.values().all(|(runs, ok)| ok == runs) {
        println!("  every run passed");
    }
}

fn compare(results: &[RunResult], baseline: &Path) {
    let Ok(raw) = fs::read_to_string(baseline) else {
        println!("cannot read baseline {}", baseline.display());
        return;
    };
    let mut previous: BTreeMap<(String, String), Vec<RunResult>> = BTreeMap::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(result) = serde_json::from_str::<RunResult>(line) else {
            continue;
        };
        previous
            .entry((result.case.clone(), result.mode.clone()))
            .or_default()
            .push(result);
    }

    let mut current: BTreeMap<(String, String), Vec<&RunResult>> = BTreeMap::new();
    for result in results {
        current
            .entry((result.case.clone(), result.mode.clone()))
            .or_default()
            .push(result);
    }

    let rate = |runs: &[&RunResult]| -> f64 {
        if runs.is_empty() {
            return 0.0;
        }
        runs.iter().filter(|r| r.ok).count() as f64 / runs.len() as f64
    };
    let prev_rate = |runs: &[RunResult]| -> f64 {
        if runs.is_empty() {
            return 0.0;
        }
        runs.iter().filter(|r| r.ok).count() as f64 / runs.len() as f64
    };

    let mut regressions = 0usize;
    let mut improvements = 0usize;
    println!();
    println!("changes since {}", baseline.display());
    for (key, runs) in &current {
        let Some(old) = previous.get(key) else {
            println!("  new      {} [{}]", key.0, key.1);
            continue;
        };
        let now = rate(runs);
        let before = prev_rate(old);
        let calls_now = runs.iter().map(|r| r.tool_calls).sum::<usize>() as f64 / runs.len() as f64;
        let calls_before =
            old.iter().map(|r| r.tool_calls).sum::<usize>() as f64 / old.len() as f64;
        let delta = now - before;
        if delta < 0.0 {
            regressions += 1;
            println!(
                "  REGRESS  {} [{}] {:.0}% -> {:.0}%, calls {:.1} -> {:.1}",
                key.0,
                key.1,
                before * 100.0,
                now * 100.0,
                calls_before,
                calls_now
            );
        } else if delta > 0.0 {
            improvements += 1;
            println!(
                "  better   {} [{}] {:.0}% -> {:.0}%",
                key.0,
                key.1,
                before * 100.0,
                now * 100.0
            );
        } else if (calls_now - calls_before).abs() >= 1.0 {
            println!(
                "  calls    {} [{}] {:.1} -> {:.1}",
                key.0, key.1, calls_before, calls_now
            );
        }
    }
    println!("  {regressions} regression(s), {improvements} improvement(s)");
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("eval: {error}");
        std::process::exit(1);
    }
}

async fn run() -> std::result::Result<(), String> {
    let args = Args::parse();
    let cases = load_cases(&args.cases)?;

    if args.check {
        check_dataset(&cases)?;
        println!("dataset ok: {} case(s)", cases.len());
        return Ok(());
    }

    let config_path = args
        .config
        .clone()
        .or_else(Config::default_path)
        .ok_or_else(|| "no config file; pass --config".to_string())?;
    let base = Config::load(Some(&config_path))
        .map_err(|error| format!("cannot load {}: {error}", config_path.display()))?;

    // Fail early on a bad endpoint instead of once per case.
    App::bootstrap(None, Some(config_path.clone()), args.endpoint.clone())
        .map_err(|error| format!("cannot start: {error}"))?;

    let run_id = chrono::Utc::now().format("%Y%m%dT%H%M%S").to_string();
    fs::create_dir_all(&args.out).map_err(|error| error.to_string())?;
    let results_path = args.out.join(format!("{run_id}.jsonl"));
    let mut file = fs::File::create(&results_path).map_err(|error| error.to_string())?;

    let harness = Harness {
        base,
        endpoint: args.endpoint.clone(),
        timeout: Duration::from_secs(args.timeout_secs),
        keep: args.keep,
        verbose: args.verbose,
    };

    println!(
        "run {run_id}: {} case(s) × {} mode(s) × {} trial(s)",
        cases.len(),
        args.mode.labels().len(),
        args.trials
    );

    let mut results = Vec::new();
    for case in &cases {
        println!("{}", case.name);
        for (mode, label) in args.mode.labels() {
            for trial in 1..=args.trials {
                let request = Request {
                    run: &run_id,
                    mode,
                    label,
                    trial,
                };
                let result = harness.run(case, &request).await;
                use std::io::Write;
                let line = serde_json::to_string(&result).map_err(|error| error.to_string())?;
                writeln!(file, "{line}").map_err(|error| error.to_string())?;
                if !result.ok {
                    println!("  {label} #{trial}: {}", result.failures.join("; "));
                }
                results.push(result);
            }
        }
    }

    summarize(&results);
    if let Some(baseline) = &args.compare {
        compare(&results, baseline);
    }
    println!();
    println!("results: {}", results_path.display());
    Ok(())
}

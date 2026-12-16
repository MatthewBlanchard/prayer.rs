use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::{
    env, fs::{self, File}, io::{self, Read, Write}, net::TcpStream,
    path::{Path, PathBuf}, process::{Child, Command, Stdio},
    sync::{Arc, Mutex}, thread, time::{Duration, SystemTime, UNIX_EPOCH},
};

const NPM: &str = if cfg!(windows) { "npm.cmd" } else { "npm" };
const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

#[derive(Parser)]
#[command(about = "Cross-platform Prayer workspace orchestration")]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Install pinned Node dependencies and build the local TypeScript SDK.
    Bootstrap,
    /// Regenerate the OpenAPI contract and TypeScript SDK.
    Generate,
    /// Fail when generated files are stale, then compile and test contracts.
    Check,
    /// Refresh SpaceMolt, generate, compile, and test the complete workspace.
    Build {
        #[arg(long)]
        offline: bool,
        #[arg(long, default_value = "https://game.spacemolt.com")]
        base_url: String,
    },
    /// Run the Prayer API with supervised shutdown.
    Run,
    /// Run the public API audit.
    AuditPublicApi,
    /// Show Prayer logs.
    ShowLogs { #[arg(default_value_t = 80)] lines: usize },
    /// Prune Prayer logs.
    PruneLogs,
    /// Refresh the checked-in SpaceMolt specification.
    RefreshSpacemolt {
        #[arg(long, default_value = "https://game.spacemolt.com")]
        base_url: String,
        #[arg(long, default_value_t = 2)]
        delay: u64,
        #[arg(long)]
        guides_only: bool,
        #[arg(long)]
        openapi_only: bool,
    },
}

fn main() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_owned();
    env::set_current_dir(&root)?;
    for tool in ["cargo", "node", NPM, PYTHON] {
        let ok = Command::new(tool).arg("--version").status()
            .with_context(|| format!("required tool `{tool}` was not found on PATH"))?.success();
        if !ok { bail!("required tool `{tool}` could not be executed"); }
    }
    match Cli::parse().command {
        Task::Bootstrap => bootstrap(&root),
        Task::Generate => generate(&root),
        Task::Check => check(&root),
        Task::Build { offline, base_url } => build(&root, &base_url, offline),
        Task::Run => run_services(&root),
        Task::AuditPublicApi => audit_public_api(&root),
        Task::ShowLogs { lines } => show_logs(&root, lines),
        Task::PruneLogs => prune_logs(&root),
        Task::RefreshSpacemolt { base_url, delay, guides_only, openapi_only } => {
            refresh_spacemolt(&root, &base_url, delay, guides_only, openapi_only)
        }
    }
}

fn bootstrap(root: &Path) -> Result<()> {
    validate_version("cargo", 1, 88, None)?;
    validate_version("node", 22, 0, None)?;
    validate_version(NPM, 10, 0, Some(12))?;
    let sdk = root.join("prayer-sdk-ts");
    run_in(&sdk, NPM, &["ci"])?;
    run_in(&sdk, NPM, &["run", "build"])?;
    if env::var("SPACEMOLT_CLERK_API_KEY").is_ok_and(|v| !v.trim().is_empty()) {
        println!("SpaceMolt credentials detected; live services may be started.");
    } else {
        println!("SPACEMOLT_CLERK_API_KEY is not set. Compilation and tests work without it; live SpaceMolt connections do not.");
    }
    println!("Bootstrap complete. Run `cargo xtask check`.");
    Ok(())
}

fn validate_version(program: &str, min_major: u64, min_minor: u64, max_major: Option<u64>) -> Result<()> {
    let output = Command::new(program).arg("--version").output()
        .with_context(|| format!("required tool `{program}` was not found on PATH"))?;
    if !output.status.success() { bail!("{program} version check failed with {}", output.status); }
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text.split_whitespace()
        .find(|p| p.trim_start_matches('v').chars().next().is_some_and(|c| c.is_ascii_digit()))
        .context("could not parse version output")?
        .trim_start_matches('v');
    let mut nums = version.split('.').filter_map(|p| {
        p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<u64>().ok()
    });
    let (major, minor) = (nums.next().context("missing major version")?, nums.next().unwrap_or(0));
    if (major, minor) < (min_major, min_minor) || max_major.is_some_and(|max| major >= max) {
        let upper = max_major.map(|v| format!(" and <{v}")).unwrap_or_default();
        bail!("unsupported {program} {version}; expected >={min_major}.{min_minor}{upper}");
    }
    println!("{program} {version} is supported");
    Ok(())
}

fn require_node_dependencies(root: &Path) -> Result<()> {
    if !root.join("prayer-sdk-ts/node_modules").is_dir() {
        bail!("Node dependencies are missing for prayer-sdk-ts. Run exactly: `cargo xtask bootstrap`");
    }
    Ok(())
}

fn generate(root: &Path) -> Result<()> {
    run("cargo", &["check", "-p", "spacemolt-lib-rs"])?;
    let openapi = root.join("prayer-api/openapi/prayer-v1.json");
    run("cargo", &["run", "-p", "prayer-api", "--bin", "generate-openapi", "--", openapi.to_str().unwrap()])?;
    run_in(&root.join("prayer-sdk-ts"), NPM, &["run", "generate"])?;
    run_in(&root.join("prayer-sdk-py"), PYTHON, &["scripts/generate.py"])
}

fn check(root: &Path) -> Result<()> {
    require_node_dependencies(root)?;
    let temp = env::temp_dir().join(format!(
        "prayer-generated-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir_all(&temp)?;
    generate_to(root, &temp)?;
    let artifacts = [
        ("prayer-api/openapi/prayer-v1.json", "prayer-v1.json"),
        ("prayer-sdk-ts/src/generated/types.ts", "types.ts"),
        ("prayer-sdk-ts/src/generated/api.ts", "api.ts"),
        ("prayer-sdk-py/src/prayer_sdk/generated/models.py", "models.py"),
        ("prayer-sdk-py/src/prayer_sdk/generated/api.py", "python-api.py"),
    ];
    let mut stale = Vec::new();
    for (rel, gen_name) in artifacts {
        let path = root.join(rel);
        let actual = fs::read(&path).with_context(|| format!("missing generated artifact {}; run `cargo xtask generate`", path.display()))?;
        if actual != fs::read(temp.join(gen_name))? { stale.push(path.display().to_string()); }
    }
    fs::remove_dir_all(&temp)?;
    if !stale.is_empty() {
        bail!("generated artifacts are stale: {}; run `cargo xtask generate` and commit the result", stale.join(", "));
    }
    compile_and_test(root)
}

fn generate_to(root: &Path, dst: &Path) -> Result<()> {
    run("cargo", &["check", "-p", "spacemolt-lib-rs"])?;
    let (openapi, types, api, py_models, py_api) = (
        dst.join("prayer-v1.json"), dst.join("types.ts"), dst.join("api.ts"),
        dst.join("models.py"), dst.join("python-api.py"),
    );
    let oa = openapi.to_str().unwrap();
    run("cargo", &["run", "-p", "prayer-api", "--bin", "generate-openapi", "--", oa])?;
    let ts = root.join("prayer-sdk-ts");
    run_in(&ts, "node", &["scripts/generate-types.mjs", oa, types.to_str().unwrap()])?;
    run_in(&ts, "node", &["scripts/generate-api.mjs", oa, api.to_str().unwrap()])?;
    run_in(&root.join("prayer-sdk-py"), PYTHON, &["scripts/generate.py", oa, dst.to_str().unwrap()])?;
    fs::rename(dst.join("api.py"), py_api)?;
    if !py_models.exists() { bail!("Python model generation did not produce {}", py_models.display()); }
    Ok(())
}

fn build(root: &Path, base_url: &str, offline: bool) -> Result<()> {
    require_node_dependencies(root)?;
    if offline {
        println!("Offline build: using checked-in spacemolt-openapi.json");
    } else {
        refresh_spacemolt(root, base_url, 0, false, true)?;
    }
    generate(root)?;
    compile_and_test(root)
}

fn compile_and_test(root: &Path) -> Result<()> {
    run("cargo", &["build", "--workspace", "--exclude", "xtask"])?;
    run("cargo", &["test", "--workspace", "--exclude", "xtask"])?;
    run("cargo", &["doc", "-p", "prayer-sdk", "--no-deps"])?;
    run("cargo", &["check", "--offline", "--manifest-path", "fixtures/rust-sdk-consumer/Cargo.toml"])?;
    let (ts, py) = (root.join("prayer-sdk-ts"), root.join("prayer-sdk-py"));
    for args in [&["run", "check"][..], &["test"], &["run", "test:package"]] {
        run_in(&ts, NPM, args)?;
    }
    run_in(&py, PYTHON, &["scripts/check_generated.py"])?;
    run_in(&py, PYTHON, &["-m", "pytest", "-q"])
}

fn run(program: &str, args: &[&str]) -> Result<()> { status(Command::new(program).args(args), program) }
fn run_in(dir: &Path, program: &str, args: &[&str]) -> Result<()> { status(Command::new(program).current_dir(dir).args(args), program) }
fn status(command: &mut Command, label: &str) -> Result<()> {
    let res = command.status().with_context(|| format!("failed to start {label}"))?;
    if !res.success() { bail!("{label} failed with {res}"); }
    Ok(())
}

fn run_services(root: &Path) -> Result<()> {
    if TcpStream::connect("127.0.0.1:7777").is_ok() {
        bail!("Prayer API cannot bind 127.0.0.1:7777: the port is already in use");
    }
    run("cargo", &["build", "-p", "prayer-api", "--bin", "prayer-api"])?;
    let run_logs = prepare_run_logs(root)?;
    println!("Writing service logs to {}", run_logs.display());
    let mut cmd = Command::new("cargo");
    cmd.args(["run", "-p", "prayer-api", "--bin", "prayer-api"]);
    let mut api = spawn_logged(&mut cmd, "cargo", &run_logs.join("api.log"))?;
    let result = (|| {
        wait_for_port("127.0.0.1:7777", "Prayer API")?;
        let s = api.wait().context("failed waiting for Prayer API")?;
        if s.success() { Ok(()) } else { bail!("Prayer API exited with {s}") }
    })();
    let _ = api.kill();
    let _ = api.wait();
    result
}

fn prepare_run_logs(root: &Path) -> Result<PathBuf> {
    let logs = log_root(root);
    let run_id = format!("run-{}-{}", SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(), std::process::id());
    let (run_dir, latest) = (logs.join("runs").join(run_id), logs.join("latest"));
    fs::create_dir_all(&run_dir)?;
    fs::create_dir_all(&latest)?;
    let (run_file, latest_file) = (run_dir.join("api.log"), latest.join("api.log"));
    if latest_file.symlink_metadata().is_ok() {
        fs::remove_file(&latest_file).with_context(|| format!("removing stale log link {}", latest_file.display()))?;
    }
    File::create(&run_file)?;
    fs::hard_link(&run_file, &latest_file)
        .with_context(|| format!("linking latest log {} to {}", latest_file.display(), run_file.display()))?;
    prune_logs(root)?;
    Ok(run_dir)
}

fn spawn_logged(command: &mut Command, label: &str, log_path: &Path) -> Result<Child> {
    let log = Arc::new(Mutex::new(
        File::options().append(true).open(log_path).with_context(|| format!("opening log {}", log_path.display()))?,
    ));
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .with_context(|| format!("failed to start {label}"))?;
    if let Some(out) = child.stdout.take() { pump_output(out, io::stdout(), Arc::clone(&log)); }
    if let Some(err) = child.stderr.take() { pump_output(err, io::stderr(), log); }
    Ok(child)
}

fn pump_output(mut src: impl Read + Send + 'static, mut term: impl Write + Send + 'static, log: Arc<Mutex<File>>) {
    thread::spawn(move || {
        let mut buf = [0_u8; 8192];
        while let Ok(n @ 1..) = src.read(&mut buf) {
            let bytes = &buf[..n];
            let _ = term.write_all(bytes).and_then(|()| term.flush());
            if let Ok(mut f) = log.lock() { let _ = f.write_all(bytes).and_then(|()| f.flush()); }
        }
    });
}

fn wait_for_port(address: &str, service: &str) -> Result<()> {
    let deadline = SystemTime::now() + Duration::from_secs(30);
    while SystemTime::now() < deadline {
        if TcpStream::connect(address).is_ok() { return Ok(()); }
        thread::sleep(Duration::from_millis(100));
    }
    bail!("timed out waiting for {service} readiness at {address}")
}

fn audit_public_api(root: &Path) -> Result<()> {
    let pattern = regex::Regex::new(
        r"pub (?:[A-Za-z_][A-Za-z0-9_]*:|type [A-Za-z_][A-Za-z0-9_]*\s*=|fn [A-Za-z_][A-Za-z0-9_]*[^\n]*->)[^\n]*(?:serde_json::Value|\bValue\b)",
    )?;
    println!("Public serde_json::Value API audit\n==================================");
    let mut found = false;
    for dir in ["spacemolt-lib-rs/src", "prayer-runtime/src", "prayer-sdk/src"] {
        visit_files(&root.join(dir), &mut |path| {
            if path.extension().and_then(|v| v.to_str()) == Some("rs") {
                if let Ok(text) = fs::read_to_string(path) {
                    for (idx, line) in text.lines().enumerate() {
                        if pattern.is_match(line) {
                            println!("{}:{}:{}", path.display(), idx + 1, line);
                            found = true;
                        }
                    }
                }
            }
        })?;
    }
    if !found { println!("No public serde_json::Value occurrences found."); }
    Ok(())
}

fn visit_files(dir: &Path, cb: &mut impl FnMut(&Path)) -> Result<()> {
    if !dir.exists() { return Ok(()); }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() { visit_files(&path, cb)?; } else { cb(&path); }
    }
    Ok(())
}

fn log_root(root: &Path) -> PathBuf {
    env::var_os("PRAYER_LOG_DIR").map(PathBuf::from).unwrap_or_else(|| root.join("logs"))
}

fn show_logs(root: &Path, lines: usize) -> Result<()> {
    let logs = log_root(root);
    println!("Log root: {}", logs.display());
    if let Ok(text) = fs::read_to_string(logs.join("latest/api.log")) {
        println!("\n== api: last {lines} lines ==");
        let tail: Vec<_> = text.lines().rev().take(lines).collect();
        for line in tail.into_iter().rev() { println!("{line}"); }
    }
    let mut files = Vec::new();
    visit_files(&logs.join("runs"), &mut |p| {
        if let Ok(m) = fs::metadata(p) { files.push((m.len(), p.to_owned())); }
    })?;
    files.sort_by_key(|item| std::cmp::Reverse(item.0));
    println!("\nLargest run logs:");
    for (size, path) in files.into_iter().take(20) {
        println!("{:.1} MB  {}", size as f64 / 1_048_576.0, path.display());
    }
    Ok(())
}

fn prune_logs(root: &Path) -> Result<()> {
    let runs = log_root(root).join("runs");
    fs::create_dir_all(&runs)?;
    let env_u64 = |k, def| env::var(k).ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(def);
    let cutoff = SystemTime::now() - Duration::from_secs(env_u64("PRAYER_LOG_RETENTION_DAYS", 14) * 86_400);
    let maximum = env_u64("PRAYER_LOG_TOTAL_MB", 500) * 1_048_576;
    let mut dirs = Vec::new();
    for entry in fs::read_dir(&runs)? {
        let path = entry?.path();
        if path.is_dir() {
            let modified = fs::metadata(&path)?.modified()?;
            if modified < cutoff { fs::remove_dir_all(&path)?; } else { dirs.push((modified, path)); }
        }
    }
    dirs.sort_by_key(|item| item.0);
    let dir_size = |p: &Path| -> Result<u64> {
        let mut size = 0;
        visit_files(p, &mut |f| size += fs::metadata(f).map(|m| m.len()).unwrap_or(0))?;
        Ok(size)
    };
    while dir_size(&runs)? > maximum && !dirs.is_empty() {
        fs::remove_dir_all(dirs.remove(0).1)?;
    }
    Ok(())
}

fn refresh_spacemolt(root: &Path, base: &str, delay: u64, guides_only: bool, openapi_only: bool) -> Result<()> {
    if guides_only && openapi_only { bail!("--guides-only and --openapi-only are mutually exclusive"); }
    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(60)).build()?;
    let base = base.trim_end_matches('/');
    let mut targets = Vec::new();
    if !openapi_only {
        for entry in fs::read_dir(root.join("docs/v2")).context("no docs/v2 guide directory")? {
            let path = entry?.path();
            if path.extension().and_then(|v| v.to_str()) == Some("json") {
                let name = path.file_stem().unwrap().to_string_lossy();
                targets.push((format!("{base}/api/v2/{name}/help"), path));
            }
        }
        targets.sort_by(|a, b| a.1.cmp(&b.1));
    }
    if !guides_only { targets.push((format!("{base}/api/v2/openapi.json"), root.join("spacemolt-openapi.json"))); }
    for (idx, (url, path)) in targets.iter().enumerate() {
        println!("Fetching {url}");
        let bytes = client.get(url).send()?.error_for_status()?.bytes()?;
        let doc: serde_json::Value = serde_json::from_slice(&bytes).with_context(|| format!("{url} returned invalid JSON"))?;
        if path.file_name().and_then(|n| n.to_str()) == Some("spacemolt-openapi.json") {
            let req_str = |ptr, label| doc.pointer(ptr).and_then(serde_json::Value::as_str).with_context(|| format!("SpaceMolt OpenAPI download omitted {label}"));
            let req_len = |ptr, label| doc.pointer(ptr).and_then(serde_json::Value::as_object).map(serde_json::Map::len).with_context(|| format!("SpaceMolt OpenAPI download omitted {label}"));
            println!(
                "Fetched SpaceMolt {} (API {}, OpenAPI {}, {} paths, {} schemas)",
                req_str("/info/x-gameserver-version", "info.x-gameserver-version")?,
                req_str("/info/version", "info.version")?,
                req_str("/openapi", "the openapi version")?,
                req_len("/paths", "paths")?,
                req_len("/components/schemas", "components.schemas")?,
            );
        }
        replace_file(path, &bytes)?;
        if idx + 1 < targets.len() { thread::sleep(Duration::from_secs(delay)); }
    }
    Ok(())
}

fn replace_file(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().with_context(|| format!("{} has no parent directory", path.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).with_context(|| format!("{} has no UTF-8 file name", path.display()))?;
    let tmp = parent.join(format!(".{name}.download-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()));
    fs::write(&tmp, contents).with_context(|| format!("writing temporary download {}", tmp.display()))?;
    #[cfg(windows)]
    if path.exists() { fs::remove_file(path).with_context(|| format!("removing previous {}", path.display()))?; }
    fs::rename(&tmp, path).with_context(|| format!("replacing {} with validated download {}", path.display(), tmp.display()))
}

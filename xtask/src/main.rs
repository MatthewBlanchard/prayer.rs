use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use std::{
    env, fs,
    fs::File,
    io::{self, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
    time::{SystemTime, UNIX_EPOCH},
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
        /// Use the checked-in SpaceMolt specification without network access.
        #[arg(long)]
        offline: bool,
        /// SpaceMolt server from which to fetch the current OpenAPI specification.
        #[arg(long, default_value = "https://game.spacemolt.com")]
        base_url: String,
    },
    /// Run the Prayer API and a selected client with supervised shutdown.
    Run {
        /// Optional interactive client. Omit to run services only.
        #[arg(long, value_enum)]
        client: Option<Client>,
    },
    /// Run the public API audit.
    AuditPublicApi,
    /// Show Prayer logs.
    ShowLogs {
        #[arg(default_value_t = 80)]
        lines: usize,
    },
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

#[derive(Clone, ValueEnum)]
enum Client {
    Web,
}

fn main() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned();
    env::set_current_dir(&root)?;
    prerequisites()?;
    match Cli::parse().command {
        Task::Bootstrap => bootstrap(&root),
        Task::Generate => generate(&root),
        Task::Check => check(&root),
        Task::Build { offline, base_url } => build(&root, &base_url, offline),
        Task::Run { client } => run_services(&root, client),
        Task::AuditPublicApi => audit_public_api(&root),
        Task::ShowLogs { lines } => show_logs(&root, lines),
        Task::PruneLogs => prune_logs(&root),
        Task::RefreshSpacemolt {
            base_url,
            delay,
            guides_only,
            openapi_only,
        } => refresh_spacemolt(&root, &base_url, delay, guides_only, openapi_only),
    }
}

fn prerequisites() -> Result<()> {
    for tool in ["cargo", "node", NPM, PYTHON] {
        let status = Command::new(tool)
            .arg("--version")
            .status()
            .with_context(|| format!("required tool `{tool}` was not found on PATH"))?;
        if !status.success() {
            bail!("required tool `{tool}` could not be executed");
        }
    }
    Ok(())
}

fn bootstrap(root: &Path) -> Result<()> {
    validate_version("cargo", &["--version"], 1, 88, None)?;
    validate_version("node", &["--version"], 22, 13, None)?;
    run(
        "node",
        &[
            "--input-type=module",
            "-e",
            "import { DatabaseSync } from 'node:sqlite'",
        ],
    )
    .context("the reference server requires Node with built-in SQLite enabled")?;
    validate_version(NPM, &["--version"], 10, 0, Some(12))?;
    let sdk = root.join("prayer-sdk-ts");
    run_in(sdk.clone(), NPM, &["ci"])?;
    run_in(sdk, NPM, &["run", "build"])?;
    run_in(root.join("reference-client-ts"), NPM, &["ci"])?;
    match env::var("SPACEMOLT_CLERK_API_KEY") {
        Ok(value) if !value.trim().is_empty() => {
            println!("SpaceMolt credentials detected; live services may be started.")
        }
        _ => println!(
            "SPACEMOLT_CLERK_API_KEY is not set. Compilation and tests work without it; live SpaceMolt connections do not."
        ),
    }
    println!("Bootstrap complete. Run `cargo xtask check`.");
    Ok(())
}

fn validate_version(
    program: &str,
    args: &[&str],
    minimum_major: u64,
    minimum_minor: u64,
    maximum_major: Option<u64>,
) -> Result<()> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("required tool `{program}` was not found on PATH"))?;
    if !output.status.success() {
        bail!("{program} version check failed with {}", output.status);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text
        .split_whitespace()
        .find(|part| {
            part.trim_start_matches('v')
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        })
        .context("could not parse version output")?
        .trim_start_matches('v');
    let mut numbers = version.split('.').filter_map(|part| {
        part.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u64>()
            .ok()
    });
    let major = numbers.next().context("missing major version")?;
    let minor = numbers.next().unwrap_or(0);
    if (major, minor) < (minimum_major, minimum_minor)
        || maximum_major.is_some_and(|maximum| major >= maximum)
    {
        let upper = maximum_major
            .map(|value| format!(" and <{value}"))
            .unwrap_or_default();
        bail!("unsupported {program} {version}; expected >={minimum_major}.{minimum_minor}{upper}");
    }
    println!("{program} {version} is supported");
    Ok(())
}

fn require_node_dependencies(root: &Path) -> Result<()> {
    let missing = ["prayer-sdk-ts", "reference-client-ts"]
        .into_iter()
        .filter(|directory| !root.join(directory).join("node_modules").is_dir())
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        bail!(
            "Node dependencies are missing for {}. Run exactly: `cargo xtask bootstrap`",
            missing.join(", ")
        );
    }
    Ok(())
}

fn generate(root: &Path) -> Result<()> {
    run("cargo", &["check", "-p", "spacemolt-lib-rs"])?;
    run(
        "cargo",
        &[
            "run",
            "-p",
            "prayer-api",
            "--bin",
            "generate-openapi",
            "--",
            root.join("prayer-api/openapi/prayer-v1.json")
                .to_str()
                .unwrap(),
        ],
    )?;
    run_in(root.join("prayer-sdk-ts"), NPM, &["run", "generate"])?;
    run_in(root.join("prayer-sdk-py"), PYTHON, &["scripts/generate.py"])
}

fn generated(root: &Path) -> Vec<(PathBuf, &'static str)> {
    vec![
        (
            root.join("prayer-api/openapi/prayer-v1.json"),
            "prayer-v1.json",
        ),
        (
            root.join("prayer-sdk-ts/src/generated/types.ts"),
            "types.ts",
        ),
        (root.join("prayer-sdk-ts/src/generated/api.ts"), "api.ts"),
        (
            root.join("prayer-sdk-py/src/prayer_sdk/generated/models.py"),
            "models.py",
        ),
        (
            root.join("prayer-sdk-py/src/prayer_sdk/generated/api.py"),
            "python-api.py",
        ),
    ]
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
    let mut stale = Vec::new();
    for (path, generated_name) in generated(root) {
        let actual = fs::read(&path).with_context(|| {
            format!(
                "missing generated artifact {}; run `cargo xtask generate`",
                path.display()
            )
        })?;
        let expected = fs::read(temp.join(generated_name))?;
        if actual != expected {
            stale.push(path.display().to_string());
        }
    }
    fs::remove_dir_all(&temp)?;
    if !stale.is_empty() {
        bail!(
            "generated artifacts are stale: {}; run `cargo xtask generate` and commit the result",
            stale.join(", ")
        );
    }
    compile_and_test(root)
}

fn generate_to(root: &Path, destination: &Path) -> Result<()> {
    run("cargo", &["check", "-p", "spacemolt-lib-rs"])?;
    let openapi = destination.join("prayer-v1.json");
    let types = destination.join("types.ts");
    let api = destination.join("api.ts");
    let python_models = destination.join("models.py");
    let python_api = destination.join("python-api.py");
    run(
        "cargo",
        &[
            "run",
            "-p",
            "prayer-api",
            "--bin",
            "generate-openapi",
            "--",
            openapi.to_str().unwrap(),
        ],
    )?;
    run_in(
        root.join("prayer-sdk-ts"),
        "node",
        &[
            "scripts/generate-types.mjs",
            openapi.to_str().unwrap(),
            types.to_str().unwrap(),
        ],
    )?;
    run_in(
        root.join("prayer-sdk-ts"),
        "node",
        &[
            "scripts/generate-api.mjs",
            openapi.to_str().unwrap(),
            api.to_str().unwrap(),
        ],
    )?;
    run_in(
        root.join("prayer-sdk-py"),
        PYTHON,
        &[
            "scripts/generate.py",
            openapi.to_str().unwrap(),
            destination.to_str().unwrap(),
        ],
    )?;
    fs::rename(destination.join("api.py"), python_api)?;
    if !python_models.exists() {
        bail!(
            "Python model generation did not produce {}",
            python_models.display()
        );
    }
    Ok(())
}

fn build(root: &Path, spacemolt_base_url: &str, offline: bool) -> Result<()> {
    require_node_dependencies(root)?;
    if offline {
        println!("Offline build: using checked-in spacemolt-openapi.json");
    } else {
        refresh_spacemolt(root, spacemolt_base_url, 0, false, true)?;
    }
    generate(root)?;
    compile_and_test(root)
}

fn compile_and_test(root: &Path) -> Result<()> {
    run("cargo", &["build", "--workspace", "--exclude", "xtask"])?;
    run("cargo", &["test", "--workspace", "--exclude", "xtask"])?;
    run("cargo", &["doc", "-p", "prayer-sdk", "--no-deps"])?;
    run(
        "cargo",
        &[
            "check",
            "--offline",
            "--manifest-path",
            "fixtures/rust-sdk-consumer/Cargo.toml",
        ],
    )?;
    run_in(root.join("prayer-sdk-ts"), NPM, &["run", "check"])?;
    run_in(root.join("prayer-sdk-ts"), NPM, &["test"])?;
    run_in(root.join("prayer-sdk-ts"), NPM, &["run", "test:package"])?;
    run_in(
        root.join("prayer-sdk-py"),
        PYTHON,
        &["scripts/check_generated.py"],
    )?;
    run_in(root.join("prayer-sdk-py"), PYTHON, &["-m", "pytest", "-q"])?;
    run_in(root.join("reference-client-ts"), NPM, &["run", "build"])?;
    run_in(root.join("reference-client-ts"), NPM, &["test"])
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    status(Command::new(program).args(args), program)
}
fn run_in(dir: PathBuf, program: &str, args: &[&str]) -> Result<()> {
    status(Command::new(program).current_dir(dir).args(args), program)
}
fn status(command: &mut Command, label: &str) -> Result<()> {
    let result = command
        .status()
        .with_context(|| format!("failed to start {label}"))?;
    if !result.success() {
        bail!("{label} failed with {result}");
    }
    Ok(())
}

fn run_services(root: &Path, client: Option<Client>) -> Result<()> {
    ensure_port_free("127.0.0.1:7777", "Prayer API")?;
    // Keep compilation outside the readiness window. A clean API build can take
    // longer than the startup timeout, but that does not mean startup failed.
    run(
        "cargo",
        &["build", "-p", "prayer-api", "--bin", "prayer-api"],
    )?;
    let run_logs = prepare_run_logs(root, client.is_some())?;
    println!("Writing service logs to {}", run_logs.display());
    let mut api_command = Command::new("cargo");
    api_command.args(["run", "-p", "prayer-api", "--bin", "prayer-api"]);
    let mut api = spawn_logged(&mut api_command, "cargo", &run_logs.join("api.log"))?;
    let result = (|| {
        wait_for_port("127.0.0.1:7777", "Prayer API")?;
        match client {
            Some(Client::Web) => {
                let mut client_command = Command::new(NPM);
                client_command
                    .current_dir("reference-client-ts")
                    .args(["run", "dev"]);
                wait_logged(&mut client_command, NPM, &run_logs.join("client.log"))
            }
            None => api
                .wait()
                .context("failed waiting for Prayer API")
                .and_then(|status| {
                    if status.success() {
                        Ok(())
                    } else {
                        bail!("Prayer API exited with {status}")
                    }
                }),
        }
    })();
    let _ = api.kill();
    let _ = api.wait();
    result
}

fn prepare_run_logs(root: &Path, include_client: bool) -> Result<PathBuf> {
    let logs = log_root(root);
    let run_id = format!(
        "run-{}-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        std::process::id()
    );
    let run = logs.join("runs").join(run_id);
    let latest = logs.join("latest");
    fs::create_dir_all(&run)?;
    fs::create_dir_all(&latest)?;
    for service in ["api", "client"] {
        let latest_file = latest.join(format!("{service}.log"));
        if latest_file.symlink_metadata().is_ok() {
            fs::remove_file(&latest_file)
                .with_context(|| format!("removing stale log link {}", latest_file.display()))?;
        }
        if service == "api" || include_client {
            let run_file = run.join(format!("{service}.log"));
            File::create(&run_file)?;
            fs::hard_link(&run_file, &latest_file).with_context(|| {
                format!(
                    "linking latest log {} to {}",
                    latest_file.display(),
                    run_file.display()
                )
            })?;
        }
    }
    prune_logs(root)?;
    Ok(run)
}

fn wait_logged(command: &mut Command, label: &str, log_path: &Path) -> Result<()> {
    let mut child = spawn_logged(command, label, log_path)?;
    let status = child
        .wait()
        .with_context(|| format!("failed waiting for {label}"))?;
    if !status.success() {
        bail!("{label} failed with {status}");
    }
    Ok(())
}

fn spawn_logged(command: &mut Command, label: &str, log_path: &Path) -> Result<Child> {
    let log = Arc::new(Mutex::new(
        File::options()
            .append(true)
            .open(log_path)
            .with_context(|| format!("opening log {}", log_path.display()))?,
    ));
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to start {label}"))?;
    if let Some(stdout) = child.stdout.take() {
        pump_output(stdout, io::stdout(), Arc::clone(&log));
    }
    if let Some(stderr) = child.stderr.take() {
        pump_output(stderr, io::stderr(), log);
    }
    Ok(child)
}

fn pump_output(
    mut source: impl Read + Send + 'static,
    mut terminal: impl Write + Send + 'static,
    log: Arc<Mutex<File>>,
) {
    thread::spawn(move || {
        let mut buffer = [0_u8; 8192];
        while let Ok(count) = source.read(&mut buffer) {
            if count == 0 {
                break;
            }
            let bytes = &buffer[..count];
            let _ = terminal.write_all(bytes);
            let _ = terminal.flush();
            if let Ok(mut file) = log.lock() {
                let _ = file.write_all(bytes);
                let _ = file.flush();
            }
        }
    });
}

fn ensure_port_free(address: &str, service: &str) -> Result<()> {
    if TcpStream::connect(address).is_ok() {
        bail!("{service} cannot bind {address}: the port is already in use");
    }
    Ok(())
}

fn wait_for_port(address: &str, service: &str) -> Result<()> {
    let deadline = SystemTime::now() + Duration::from_secs(30);
    while SystemTime::now() < deadline {
        if TcpStream::connect(address).is_ok() {
            return Ok(());
        }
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
    for directory in [
        "spacemolt-lib-rs/src",
        "prayer-runtime/src",
        "prayer-sdk/src",
    ] {
        visit_files(&root.join(directory), &mut |path| {
            if path.extension().and_then(|v| v.to_str()) == Some("rs") {
                if let Ok(text) = fs::read_to_string(path) {
                    for (index, line) in text.lines().enumerate() {
                        if pattern.is_match(line) {
                            println!("{}:{}:{}", path.display(), index + 1, line);
                            found = true;
                        }
                    }
                }
            }
        })?;
    }
    if !found {
        println!("No public serde_json::Value occurrences found.");
    }
    Ok(())
}

fn visit_files(directory: &Path, callback: &mut impl FnMut(&Path)) -> Result<()> {
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            visit_files(&path, callback)?;
        } else {
            callback(&path);
        }
    }
    Ok(())
}

fn log_root(root: &Path) -> PathBuf {
    env::var_os("PRAYER_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("logs"))
}

fn show_logs(root: &Path, lines: usize) -> Result<()> {
    let logs = log_root(root);
    let latest = logs.join("latest");
    println!("Log root: {}", logs.display());
    for service in ["api", "client"] {
        let path = latest.join(format!("{service}.log"));
        if let Ok(text) = fs::read_to_string(&path) {
            println!("\n== {service}: last {lines} lines ==");
            for line in text
                .lines()
                .rev()
                .take(lines)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                println!("{line}");
            }
        }
    }
    let mut files = Vec::new();
    visit_files(&logs.join("runs"), &mut |path| {
        if let Ok(meta) = fs::metadata(path) {
            files.push((meta.len(), path.to_owned()));
        }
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
    let retention: u64 = env::var("PRAYER_LOG_RETENTION_DAYS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(14);
    let maximum: u64 = env::var("PRAYER_LOG_TOTAL_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500)
        * 1_048_576;
    let cutoff = SystemTime::now() - Duration::from_secs(retention * 86_400);
    let mut directories = Vec::new();
    for entry in fs::read_dir(&runs)? {
        let path = entry?.path();
        if path.is_dir() {
            let modified = fs::metadata(&path)?.modified()?;
            if modified < cutoff {
                fs::remove_dir_all(&path)?;
            } else {
                directories.push((modified, path));
            }
        }
    }
    directories.sort_by_key(|item| item.0);
    while directory_size(&runs)? > maximum {
        if directories.is_empty() {
            break;
        }
        let (_, path) = directories.remove(0);
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

fn directory_size(path: &Path) -> Result<u64> {
    let mut size = 0;
    visit_files(path, &mut |file| {
        size += fs::metadata(file).map(|m| m.len()).unwrap_or(0)
    })?;
    Ok(size)
}

fn refresh_spacemolt(
    root: &Path,
    base: &str,
    delay: u64,
    guides_only: bool,
    openapi_only: bool,
) -> Result<()> {
    if guides_only && openapi_only {
        bail!("--guides-only and --openapi-only are mutually exclusive");
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;
    let mut targets = Vec::new();
    if !openapi_only {
        for entry in fs::read_dir(root.join("docs/v2")).context("no docs/v2 guide directory")? {
            let path = entry?.path();
            if path.extension().and_then(|v| v.to_str()) == Some("json") {
                let name = path.file_stem().unwrap().to_string_lossy();
                targets.push((
                    format!("{}/api/v2/{name}/help", base.trim_end_matches('/')),
                    path,
                ));
            }
        }
        targets.sort_by(|a, b| a.1.cmp(&b.1));
    }
    if !guides_only {
        targets.push((
            format!("{}/api/v2/openapi.json", base.trim_end_matches('/')),
            root.join("spacemolt-openapi.json"),
        ));
    }
    for (index, (url, path)) in targets.iter().enumerate() {
        println!("Fetching {url}");
        let bytes = client.get(url).send()?.error_for_status()?.bytes()?;
        let document = serde_json::from_slice::<serde_json::Value>(&bytes)
            .with_context(|| format!("{url} returned invalid JSON"))?;
        if path.file_name().and_then(|name| name.to_str()) == Some("spacemolt-openapi.json") {
            let openapi = document
                .get("openapi")
                .and_then(serde_json::Value::as_str)
                .context("SpaceMolt OpenAPI download omitted the openapi version")?;
            let game_version = document
                .pointer("/info/x-gameserver-version")
                .and_then(serde_json::Value::as_str)
                .context("SpaceMolt OpenAPI download omitted info.x-gameserver-version")?;
            let api_version = document
                .pointer("/info/version")
                .and_then(serde_json::Value::as_str)
                .context("SpaceMolt OpenAPI download omitted info.version")?;
            let paths = document
                .get("paths")
                .and_then(serde_json::Value::as_object)
                .context("SpaceMolt OpenAPI download omitted paths")?
                .len();
            let schemas = document
                .pointer("/components/schemas")
                .and_then(serde_json::Value::as_object)
                .context("SpaceMolt OpenAPI download omitted components.schemas")?
                .len();
            println!(
                "Fetched SpaceMolt {game_version} (API {api_version}, OpenAPI {openapi}, {paths} paths, {schemas} schemas)"
            );
        }
        replace_file(path, &bytes)?;
        if index + 1 < targets.len() {
            thread::sleep(Duration::from_secs(delay));
        }
    }
    Ok(())
}

fn replace_file(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("{} has no parent directory", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("{} has no UTF-8 file name", path.display()))?;
    let temporary = parent.join(format!(
        ".{file_name}.download-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::write(&temporary, contents)
        .with_context(|| format!("writing temporary download {}", temporary.display()))?;
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path).with_context(|| format!("removing previous {}", path.display()))?;
    }
    fs::rename(&temporary, path).with_context(|| {
        format!(
            "replacing {} with validated download {}",
            path.display(),
            temporary.display()
        )
    })
}

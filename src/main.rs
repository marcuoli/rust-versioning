use anyhow::{Context, ensure};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use rust_versioning::{
    Bump, Control, Info, Result, Version,
    buildcounter::{Request, Seed, Store},
    gitversion::{PlanOptions, Repository, TagFailure},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    error::Error,
    fmt, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

#[derive(Parser)]
#[command(
    name = "rust-versioning",
    about = "Explicit application version and build-counter tools"
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true, default_value = "30s", value_parser = timeout)]
    timeout: Duration,
    #[command(subcommand)]
    command: Command,
}
fn timeout(value: &str) -> std::result::Result<Duration, String> {
    let duration = humantime::parse_duration(value).map_err(|_| "invalid timeout".to_owned())?;
    if duration.is_zero() {
        return Err("timeout must be positive".into());
    }
    Ok(duration)
}
fn positive_number(value: &str) -> std::result::Result<u64, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == value)
        .ok_or_else(|| "PR must be canonical positive unsigned decimal".to_owned())
}
fn full_commit(value: &str) -> std::result::Result<String, String> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(value.to_owned())
    } else {
        Err("commit must be a full hexadecimal identity".into())
    }
}
fn core_value(value: &str) -> std::result::Result<String, String> {
    if value.is_empty() || value.parse::<rust_versioning::Core>().is_ok() {
        Ok(value.to_owned())
    } else {
        Err("initial core must be canonical major.minor.patch".into())
    }
}
#[derive(Subcommand)]
enum Command {
    /// Inspect explicit source metadata without allocating.
    Inspect(RepoArgs),
    /// Plan the next immutable release identity without writing.
    Next(PlanArgs),
    /// Create an immutable tag; publication requires --push --remote.
    Tag(TagArgs),
    /// Explicitly initialize a counter bound to permanent primary main.
    CounterInit(SeedCounterArgs),
    /// Read the complete counter history without allocating.
    CounterStatus(CounterArgs),
    /// Verify history, ownership and the canonical main VERSION.
    CounterCheck(CounterArgs),
    /// Apply one investigated baseline while preserving reservations.
    CounterMigrate(SeedCounterArgs),
    /// Relocate VERSION without allocating or reseeding.
    CounterRelocate(CounterArgs),
    /// Transfer an existing binding from --repo to --main-repo without allocating.
    CounterRebind {
        #[command(flatten)]
        args: CounterArgs,
        #[arg(long)]
        expected_id: String,
        #[arg(long)]
        expected_number: u64,
        #[arg(long)]
        expected_head: String,
    },
    /// Reserve one logical build attempt and emit validated metadata.
    Build(BuildArgs),
}
#[derive(Args)]
struct RepoArgs {
    #[arg(long)]
    repo: PathBuf,
}
#[derive(Args)]
struct PlanArgs {
    #[arg(long)]
    repo: PathBuf,
    #[arg(long)]
    branch: String,
    #[arg(long, value_parser = full_commit)]
    commit: String,
    #[arg(long, value_parser = positive_number)]
    pr: u64,
    #[arg(long, default_value = "inherit")]
    bump: Bump,
    #[arg(long, default_value = "", value_parser = core_value)]
    initial_core: String,
}
impl PlanArgs {
    fn options(&self) -> PlanOptions {
        PlanOptions {
            commit: self.commit.clone(),
            branch: self.branch.clone(),
            pr: self.pr,
            bump: self.bump,
            initial_core: self.initial_core.clone(),
        }
    }
}
#[derive(Args)]
struct TagArgs {
    #[command(flatten)]
    plan: PlanArgs,
    #[arg(long, requires = "remote")]
    push: bool,
    #[arg(long, requires = "push")]
    remote: Option<String>,
}
#[derive(Args)]
struct CounterArgs {
    #[arg(long)]
    repo: PathBuf,
    #[arg(long)]
    store: PathBuf,
    #[arg(long)]
    app: String,
    #[arg(long)]
    main_repo: Option<PathBuf>,
    #[arg(long, default_value = "main")]
    main_branch: String,
}
#[derive(Args)]
struct SeedOptions {
    #[arg(long, conflicts_with = "seed_commits")]
    seed_file: Option<PathBuf>,
    #[arg(long)]
    seed_commits: bool,
    #[arg(long, default_value = "main")]
    branch: String,
    #[arg(long)]
    evidence: Option<String>,
}
#[derive(Args)]
struct SeedCounterArgs {
    #[command(flatten)]
    counter: CounterArgs,
    #[command(flatten)]
    seed: SeedOptions,
}
#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
    Cargo,
}
#[derive(Args)]
struct BuildArgs {
    #[command(flatten)]
    counter: CounterArgs,
    #[arg(long)]
    request_id: String,
    #[arg(long)]
    version: Option<String>,
    #[arg(long, value_parser = full_commit)]
    commit: Option<String>,
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
    #[arg(long)]
    release: bool,
    #[arg(long, default_value = "main")]
    branch: String,
    #[arg(long, default_value = "inherit")]
    bump: Bump,
    #[arg(long, default_value = "", value_parser = core_value)]
    initial_core: String,
}
#[derive(Debug)]
struct Usage(&'static str);
impl fmt::Display for Usage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl Error for Usage {}
enum Payload {
    Json(Value),
    Text(String),
}
struct Output {
    payload: Payload,
    tag: Option<rust_versioning::gitversion::TagResult>,
    reservation: Option<rust_versioning::buildcounter::Reservation>,
}
impl Output {
    fn text(text: String) -> Self {
        Self {
            payload: Payload::Text(text),
            tag: None,
            reservation: None,
        }
    }
}
fn encoded(value: impl Serialize, machine: bool) -> Result<Output> {
    let payload = if machine {
        Payload::Json(serde_json::to_value(value)?)
    } else {
        Payload::Text(serde_json::to_string_pretty(&value)? + "\n")
    };
    Ok(Output {
        payload,
        tag: None,
        reservation: None,
    })
}
fn canonical_target(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        return fs::canonicalize(path).context("resolve counter path");
    }
    let parent = path.parent().context("counter parent required")?;
    let parent = fs::canonicalize(parent).context("counter parent must already exist")?;
    Ok(parent.join(path.file_name().context("counter name required")?))
}
fn contained(base: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        let base = base.to_string_lossy().to_lowercase();
        let target = target.to_string_lossy().to_lowercase();
        let base = base.trim_end_matches(['\\', '/']);
        target == base || target.starts_with(&(base.to_owned() + "\\"))
    }
    #[cfg(not(windows))]
    {
        target.starts_with(base)
    }
}
fn external_store(source: &Path, store: &Path) -> Result<()> {
    if !store.is_absolute() {
        return Err(Usage("--store must be an explicit absolute external path").into());
    }
    let source = fs::canonicalize(source)?;
    let target = canonical_target(store)?;
    if contained(&source, &target) || contained(&target, &source) {
        return Err(Usage("counter store must be outside source").into());
    }
    Ok(())
}
fn counter_main(repository: &Repository, args: &CounterArgs, control: &Control) -> Result<PathBuf> {
    let selected = match &args.main_repo {
        Some(path) => Repository::new(path, control)?,
        None => repository.clone(),
    };
    let root = selected.primary_main(control, &args.main_branch)?;
    if let Some(explicit) = &args.main_repo {
        ensure!(
            fs::canonicalize(explicit)? == root,
            "--main-repo must designate primary permanent main, not a linked checkout"
        );
    }
    Repository::new(&root, control)?.check_counter_files(control)?;
    external_store(&root, &args.store)?;
    Ok(root)
}
fn seed(
    repository: &Repository,
    args: &SeedCounterArgs,
    control: &Control,
) -> Result<Option<Seed>> {
    if let Some(path) = &args.seed.seed_file {
        let meta = fs::metadata(path)?;
        ensure!(
            meta.is_file() && meta.len() <= 16 * 1024,
            "seed must be a bounded regular JSON file"
        );
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(16 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 16 * 1024, "seed exceeds maximum size");
        let value: Seed = serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!("invalid seed evidence: duplicate, unknown or invalid fields")
        })?;
        ensure!(
            value.method == "legacy",
            "seed files require legacy method; use --seed-commits for Git fallback"
        );
        ensure!(
            args.seed.evidence.is_none(),
            "legacy investigation belongs in the seed file"
        );
        return Ok(Some(value));
    }
    if args.seed.seed_commits {
        let evidence = args
            .seed
            .evidence
            .as_deref()
            .filter(|v| !v.is_empty())
            .ok_or(Usage("--seed-commits requires investigation --evidence"))?;
        let root = counter_main(repository, &args.counter, control)?;
        let count = Repository::new(&root, control)?.commit_count(control, &args.seed.branch)?;
        return Ok(Some(Seed {
            number: count.count,
            method: "git-commits".into(),
            commit: count.commit,
            command: count.command,
            evidence: evidence.into(),
            checked_time: count.checked_time,
        }));
    }
    if args.seed.evidence.is_some() {
        return Err(Usage("--evidence requires --seed-commits").into());
    }
    Ok(None)
}
fn source(args: &CounterArgs, control: &Control) -> Result<Repository> {
    let repository = Repository::new(&args.repo, control)?;
    external_store(repository.path(), &args.store)?;
    Ok(repository)
}
fn run(cli: Cli, control: &Control) -> Result<Output> {
    let machine = cli.json;
    match cli.command {
        Command::Inspect(args) => encoded(
            Repository::new(&args.repo, control)?.inspect(control)?,
            machine,
        ),
        Command::Next(args) => encoded(
            Repository::new(&args.repo, control)?.next(control, &args.options())?,
            machine,
        ),
        Command::Tag(args) => {
            let repository = Repository::new(&args.plan.repo, control)?;
            let result = repository
                .tag(
                    control,
                    &args.plan.options(),
                    args.remote.as_deref().unwrap_or(""),
                )
                .map_err(|error| anyhow::Error::new(*error))?;
            let mut output = encoded(&result, machine)?;
            output.tag = Some(result);
            Ok(output)
        }
        Command::CounterInit(args) => {
            if args.counter.main_repo.is_none() {
                return Err(Usage("--main-repo is required before initialization").into());
            }
            let repo = source(&args.counter, control)?;
            let root = counter_main(&repo, &args.counter, control)?;
            let seed = seed(&repo, &args, control)?;
            let store = Store::initialize(
                &args.counter.store,
                &args.counter.app,
                Some(&root.join("VERSION")),
                seed,
                control,
            )?;
            encoded(store.status(control)?, machine)
        }
        Command::CounterMigrate(args) => {
            let repo = source(&args.counter, control)?;
            let seed = seed(&repo, &args, control)?.ok_or(Usage(
                "counter-migrate requires --seed-file or --seed-commits",
            ))?;
            encoded(
                Store::open(&args.counter.store, &args.counter.app)?.migrate(control, seed)?,
                machine,
            )
        }
        Command::CounterStatus(args) => {
            source(&args, control)?;
            encoded(
                Store::open(&args.store, &args.app)?.status(control)?,
                machine,
            )
        }
        Command::CounterCheck(args) => {
            let repo = source(&args, control)?;
            let root = counter_main(&repo, &args, control)?;
            encoded(
                Store::open(&args.store, &args.app)?
                    .check_location(control, &root.join("VERSION"))?,
                machine,
            )
        }
        Command::CounterRebind {
            args,
            expected_id,
            expected_number,
            expected_head,
        } => {
            let new = args
                .main_repo
                .as_ref()
                .ok_or(Usage("--main-repo is required for rebind"))?;
            source(&args, control)?;
            external_store(new, &args.store)?;
            encoded(
                Store::open(&args.store, &args.app)?.rebind_checkout(
                    control,
                    &args.repo,
                    new,
                    &args.main_branch,
                    (&expected_id, expected_number, &expected_head),
                )?,
                machine,
            )
        }
        Command::CounterRelocate(args) => {
            if args.main_repo.is_none() {
                return Err(Usage("--main-repo is required before relocation").into());
            }
            let repo = source(&args, control)?;
            let root = counter_main(&repo, &args, control)?;
            encoded(
                Store::open(&args.store, &args.app)?
                    .relocate_version(control, &root.join("VERSION"))?,
                machine,
            )
        }
        Command::Build(args) => {
            if !args.release && (args.bump != Bump::Inherit || !args.initial_core.is_empty()) {
                return Err(Usage("release policy flags require --release").into());
            }
            let repo = source(&args.counter, control)?;
            let mut info = repo.inspect(control)?;
            if let Some(expected) = &args.commit {
                ensure!(
                    expected.eq_ignore_ascii_case(&info.commit),
                    "--commit must match repository HEAD"
                );
            }
            if let Some(version) = args.version {
                info.version = version;
            }
            // Inspection's timestamp belongs to the commit. Reservation supplies
            // the actual original build-start time, including on exact retries.
            info.build_time.clear();
            info = rust_versioning::resolve(info, Info::default())?;
            if args.release {
                let version: Version = info
                    .version
                    .parse()
                    .context("--release requires a full release identity")?;
                ensure!(!version.snapshot, "--release cannot use a snapshot");
                repo.verify_release(
                    control,
                    &info.version,
                    &PlanOptions {
                        commit: info.commit.clone(),
                        branch: args.branch,
                        initial_core: args.initial_core,
                        pr: version.pr,
                        bump: args.bump,
                    },
                )?;
            } else if info.version != rust_versioning::UNKNOWN_VERSION {
                ensure!(
                    info.version.parse::<Version>()?.snapshot,
                    "source builds require snapshot/unknown metadata; use --release for a verified tag"
                );
            }
            let store = Store::open(&args.counter.store, &args.counter.app)?;
            let root = counter_main(&repo, &args.counter, control)?;
            store.check_location(control, &root.join("VERSION"))?;
            let reservation = store.reserve(control, Request { id: args.request_id, version: info.version, commit: info.commit })
                .context("reservation failed; preserve the authority and retry the same request ID after investigation")?;
            let mut output = match args.format {
                Format::Cargo => Output::text(reservation.info.cargo_env()?),
                Format::Json => encoded(&reservation.info, true)?,
                Format::Text => encoded(&reservation.info, machine)?,
            };
            output.reservation = Some(reservation);
            Ok(output)
        }
    }
}
fn report(error: &anyhow::Error, machine: bool) {
    report_with_state(error, machine, None, None);
}
fn report_with_state(
    error: &anyhow::Error,
    machine: bool,
    tag: Option<&rust_versioning::gitversion::TagResult>,
    reservation: Option<&rust_versioning::buildcounter::Reservation>,
) {
    let tag = tag.or_else(|| error.downcast_ref::<TagFailure>().map(|e| &e.result));
    let reservation = reservation.or_else(|| {
        error
            .downcast_ref::<rust_versioning::buildcounter::ReservationFailure>()
            .map(|e| &e.reservation)
    });
    if machine {
        let mut value = json!({"error": format!("{error:#}")});
        if let Some(tag) = tag {
            value["state"] = json!(tag);
        }
        if let Some(reservation) = reservation {
            value["reservation"] = json!(reservation);
        }
        let _ = writeln!(io::stderr().lock(), "{value}");
    } else {
        eprintln!("rust-versioning: {error:#}");
        if let Some(tag) = tag {
            eprintln!(
                "Local tag: {} (present: {}; created: {})",
                tag.plan.tag, tag.local, tag.created
            );
            eprintln!("Remote published: {}", tag.remote);
        }
        if let Some(reservation) = reservation {
            eprintln!(
                "Reservation: {} (counter {}; request {})",
                reservation.info.overall_build_number,
                reservation.info.build_counter_id,
                reservation.request_id
            );
        }
    }
}
fn main() -> ExitCode {
    let machine = std::env::args_os().any(|a| a == "--json");
    let identity = match rust_versioning::current_build!() {
        Ok(info) => info,
        Err(error) => {
            report(&error, machine);
            return ExitCode::FAILURE;
        }
    };
    let matches = match Cli::command().version(identity.version).try_get_matches() {
        Ok(matches) => matches,
        Err(error)
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) =>
        {
            return if error.print().is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        Err(_) => {
            report(&anyhow::anyhow!("invalid arguments; use --help"), machine);
            return ExitCode::from(2);
        }
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(_) => {
            report(&anyhow::anyhow!("invalid arguments; use --help"), machine);
            return ExitCode::from(2);
        }
    };
    let control = Control::new(cli.timeout);
    let cancellation = control.clone();
    if let Err(error) = ctrlc::set_handler(move || cancellation.cancel()) {
        report(
            &anyhow::anyhow!("cannot install interrupt handler: {error}"),
            cli.json,
        );
        return ExitCode::FAILURE;
    }
    let json_error = cli.json;
    match run(cli, &control) {
        Ok(output) => {
            let result = match &output.payload {
                Payload::Json(value) => writeln!(io::stdout().lock(), "{value}"),
                Payload::Text(text) => io::stdout().lock().write_all(text.as_bytes()),
            };
            if result.is_err() {
                report_with_state(
                    &anyhow::anyhow!(
                        "output failed; inspect state and retry the same allocation request ID if a reservation was attempted"
                    ),
                    json_error,
                    output.tag.as_ref(),
                    output.reservation.as_ref(),
                );
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            report(&error, json_error);
            if error.downcast_ref::<Usage>().is_some() {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(windows)]
    fn drive_and_share_roots_contain_descendants() {
        assert!(contained(
            Path::new(r"\\?\V:\"),
            Path::new(r"\\?\V:\Development\fixture")
        ));
        assert!(contained(
            Path::new(r"\\?\UNC\host\share\"),
            Path::new(r"\\?\UNC\host\share\fixture")
        ));
        assert!(!contained(
            Path::new(r"\\?\V:\fixture"),
            Path::new(r"\\?\V:\fixture-other")
        ));
    }
    #[test]
    fn cancellation_and_unrepresentable_deadlines_fail_closed() {
        assert!(Control::new(Duration::MAX).check().is_err());
        let control = Control::default();
        control.cancel();
        assert!(control.remaining().is_err());
    }
}

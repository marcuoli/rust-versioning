#![cfg(feature = "build-tools")]
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::TempDir;

fn git(path: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(path).args(args);
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_AUTHOR_NAME", "Example")
        .env("GIT_AUTHOR_EMAIL", "dev@example.com")
        .env("GIT_COMMITTER_NAME", "Example")
        .env("GIT_COMMITTER_EMAIL", "dev@example.com")
        .env("GIT_AUTHOR_DATE", "2026-11-07T12:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-11-07T12:00:00Z")
        .env("GIT_TERMINAL_PROMPT", "0");
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
struct Fixture {
    dir: TempDir,
    repo: std::path::PathBuf,
    store: std::path::PathBuf,
    head: String,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("main");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        fs::write(
            repo.join(".gitignore"),
            "/VERSION\n/VERSION.authority.json\n",
        )
        .unwrap();
        git(&repo, &["add", ".gitignore"]);
        git(&repo, &["commit", "-m", "fixture"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let store = dir.path().join("journal");
        Self {
            dir,
            repo,
            store,
            head,
        }
    }
    fn command(&self, operation: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rust-versioning"));
        command
            .current_dir(self.dir.path())
            .args(["--json", operation, "--repo"])
            .arg(&self.repo)
            .arg("--store")
            .arg(&self.store)
            .args(["--app", "fixture-app"]);
        command
    }
    fn initialize(&self) {
        let output = self
            .command("counter-init")
            .arg("--main-repo")
            .arg(&self.repo)
            .args([
                "--seed-commits",
                "--evidence",
                "synthetic fixture has no legacy counter",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["last_number"],
            1
        );
    }
    fn tag(&self, json: bool) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rust-versioning"));
        if json {
            command.arg("--json");
        }
        command
            .args(["tag", "--repo"])
            .arg(&self.repo)
            .args(["--branch", "main", "--commit"])
            .arg(&self.head)
            .args(["--pr", "2", "--initial-core", "0.1.0"]);
        command
    }
}
#[test]
fn canonical_positive_pr_is_a_usage_requirement() {
    let fixture = Fixture::new();
    for pr in ["0", "01", "+1", "18446744073709551616"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rust-versioning"))
            .args(["--json", "next", "--repo"])
            .arg(&fixture.repo)
            .args(["--branch", "main", "--commit"])
            .arg(&fixture.head)
            .args(["--pr", pr, "--initial-core", "0.1.0"])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(2),
            "{pr}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
#[test]
fn missing_explicit_main_and_source_local_store_cannot_create_state() {
    let fixture = Fixture::new();
    let missing = fixture.command("counter-init").output().unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(!fixture.store.exists());
    assert!(!fixture.repo.join("VERSION").exists());
    let local = fixture.repo.join("state");
    let output = Command::new(env!("CARGO_BIN_EXE_rust-versioning"))
        .args(["--json", "counter-init", "--repo"])
        .arg(&fixture.repo)
        .arg("--store")
        .arg(&local)
        .args(["--app", "fixture-app", "--main-repo"])
        .arg(&fixture.repo)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!local.exists());
    assert!(!fixture.repo.join("VERSION").exists());
}
#[test]
fn malformed_seed_does_not_echo_values_or_create_an_authority() {
    let fixture = Fixture::new();
    let seed = fixture.dir.path().join("seed.json");
    fs::write(&seed,r#"{"number":"SecretSentinel123","method":"legacy","commit":"","command":"","evidence":"","checked_time":""}"#).unwrap();
    let output = fixture
        .command("counter-init")
        .arg("--main-repo")
        .arg(&fixture.repo)
        .arg("--seed-file")
        .arg(seed)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("SecretSentinel123"));
    assert!(!fixture.store.exists());
    assert!(!fixture.repo.join("VERSION").exists());
}
#[test]
fn allocation_retry_and_cargo_directives_preserve_identity() {
    let fixture = Fixture::new();
    fixture.initialize();
    let first = fixture
        .command("build")
        .args(["--request-id", "request-one"])
        .output()
        .unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let info: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(info["version"], "0.0.0+unknown");
    assert_eq!(info["commit"], fixture.head);
    assert_eq!(info["overall_build_number"], 2);
    let retry = fixture
        .command("build")
        .args(["--request-id", "request-one"])
        .output()
        .unwrap();
    assert!(retry.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&retry.stdout).unwrap(),
        info
    );
    let cargo = fixture
        .command("build")
        .args(["--request-id", "request-two", "--format", "cargo"])
        .output()
        .unwrap();
    assert!(cargo.status.success());
    let output = String::from_utf8(cargo.stdout).unwrap();
    assert!(output.contains("cargo:rustc-env=APP_VERSION=0.0.0+unknown\n"));
    assert!(output.contains("cargo:rustc-env=APP_BUILD_NUMBER=3\n"));
    assert_eq!(output.lines().count(), 5);
}
#[test]
fn separate_clone_must_reach_the_real_main_authority() {
    let fixture = Fixture::new();
    fixture.initialize();
    let clone = fixture.dir.path().join("clone");
    git(
        fixture.dir.path(),
        &[
            "clone",
            fixture.repo.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rust-versioning"))
        .args(["--json", "build", "--repo"])
        .arg(&clone)
        .arg("--store")
        .arg(&fixture.store)
        .args(["--app", "fixture-app", "--request-id", "from-clone"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(fixture.repo.join("VERSION")).unwrap(),
        "1\n"
    );
    let accepted = Command::new(env!("CARGO_BIN_EXE_rust-versioning"))
        .args(["--json", "build", "--repo"])
        .arg(&clone)
        .arg("--store")
        .arg(&fixture.store)
        .args([
            "--app",
            "fixture-app",
            "--request-id",
            "from-clone",
            "--main-repo",
        ])
        .arg(&fixture.repo)
        .output()
        .unwrap();
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert_eq!(
        fs::read_to_string(fixture.repo.join("VERSION")).unwrap(),
        "2\n"
    );
    assert!(!clone.join("VERSION").exists());
}
#[test]
fn failed_stdout_preserves_known_reservation_and_tag_state() {
    let fixture = Fixture::new();
    fixture.initialize();
    let sink = fixture.dir.path().join("read-only-output");
    fs::write(&sink, "").unwrap();
    let failed = fixture
        .command("build")
        .args(["--request-id", "output-failed"])
        .stdout(Stdio::from(fs::File::open(&sink).unwrap()))
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&failed.stderr).unwrap();
    assert_eq!(error["reservation"]["info"]["overall_build_number"], 2);
    let failed = fixture
        .tag(true)
        .stdout(Stdio::from(fs::File::open(&sink).unwrap()))
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&failed.stderr).unwrap();
    assert_eq!(error["state"]["local"], true);
    assert_eq!(error["state"]["plan"]["tag"], "v0.1.0+20261107.2");
}
#[test]
fn failed_push_human_error_preserves_local_tag_state() {
    let fixture = Fixture::new();
    let remote = fixture.dir.path().join("remote.git");
    git(
        fixture.dir.path(),
        &["init", "--bare", remote.to_str().unwrap()],
    );
    git(
        &fixture.repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let hook = remote.join("hooks/pre-receive");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = fixture
        .tag(false)
        .args(["--push", "--remote", "origin"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("Local tag:"), "{error}");
    assert!(error.contains("v0.1.0+20261107.2"), "{error}");
    assert!(error.contains("Remote published: false"), "{error}");
}
#[test]
fn parser_errors_are_json_and_do_not_echo_rejected_tokens() {
    let output = Command::new(env!("CARGO_BIN_EXE_rust-versioning"))
        .args(["--json", "SecretSentinel123"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(serde_json::from_slice::<Value>(&output.stderr).is_ok());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("SecretSentinel123"));
}

#[test]
fn missing_migration_seed_is_a_usage_error_without_state() {
    let fixture = Fixture::new();
    let output = fixture.command("counter-migrate").output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!fixture.store.exists());
    assert!(!fixture.repo.join("VERSION").exists());
}

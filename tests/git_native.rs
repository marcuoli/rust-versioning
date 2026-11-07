#![cfg(feature = "build-tools")]
use rust_versioning::{
    Bump, Control,
    gitversion::{PlanOptions, Repository},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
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
        .env("GIT_AUTHOR_DATE", "2026-10-25T01:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-10-25T01:00:00Z")
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = cmd.output().expect("fixture Git");
    assert!(
        out.status.success(),
        "fixture {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
struct Fixture {
    dir: TempDir,
    repository: Repository,
    head: String,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        git(dir.path(), &["config", "tag.gpgSign", "false"]);
        let head = commit(dir.path());
        let repository = Repository::new(dir.path(), &Control::default()).unwrap();
        Self {
            dir,
            repository,
            head,
        }
    }
    fn run(&self, args: &[&str]) -> String {
        git(self.dir.path(), args)
    }
    fn remote(&self) -> TempDir {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "--bare"]);
        self.run(&["remote", "add", "origin", remote.path().to_str().unwrap()]);
        self.run(&["push", "origin", "main"]);
        remote
    }
}
fn commit(dir: &Path) -> String {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let message = format!(
        "Example change {}",
        SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    git(dir, &["commit", "--allow-empty", "-m", &message]);
    git(dir, &["rev-parse", "HEAD"])
}
fn options(commit: &str) -> PlanOptions {
    PlanOptions {
        commit: commit.into(),
        branch: "main".into(),
        initial_core: "1.2.3".into(),
        pr: 9,
        bump: Bump::Inherit,
    }
}
#[test]
fn bootstrap_snapshot_lightweight_tag_and_immutable_rerun() {
    let f = Fixture::new();
    let control = Control::default();
    let o = options(&f.head);
    let plan = f.repository.next(&control, &o).unwrap();
    assert_eq!(plan.tag, "v1.2.3+20261024.9");
    assert_eq!(plan.commit, f.head);
    assert!(plan.previous_tag.is_empty());
    assert!(f.run(&["tag", "--list"]).is_empty());
    assert_eq!(
        f.repository.inspect(&control).unwrap().version,
        rust_versioning::UNKNOWN_VERSION
    );
    f.run(&["config", "tag.gpgSign", "true"]);
    let first = f.repository.tag(&control, &o, "").unwrap();
    assert!(first.local && first.created && !first.remote);
    assert_eq!(f.run(&["cat-file", "-t", &first.plan.tag]), "commit");
    let again = f.repository.tag(&control, &o, "").unwrap();
    assert!(again.local && !again.created);
    let info = f.repository.inspect(&control).unwrap();
    assert_eq!(info.version, "1.2.3-snapshot+20261024.9");
    assert_eq!(info.commit, f.head);
    assert_eq!(info.build_time, "2026-10-25T01:00:00Z");
}
#[test]
fn canonical_priority_excludes_target_from_bump_rerun() {
    let f = Fixture::new();
    let c = Control::default();
    f.run(&["tag", "v1.2.3+20261024.1", &f.head]);
    let middle = commit(f.dir.path());
    f.run(&["tag", "build/7.8.9+20261024.2", &middle]);
    let target = commit(f.dir.path());
    let mut o = options(&target);
    o.initial_core.clear();
    o.bump = Bump::Minor;
    let plan = f.repository.next(&c, &o).unwrap();
    assert_eq!(plan.previous_tag, "v1.2.3+20261024.1");
    assert_eq!(plan.tag, "v1.3.0+20261024.9");
    f.repository.tag(&c, &o, "").unwrap();
    f.repository.tag(&c, &o, "").unwrap();
}
#[test]
fn legacy_annotated_tag_fallback() {
    let f = Fixture::new();
    let c = Control::default();
    f.run(&[
        "tag",
        "-a",
        "build/2.3.4+20261024.1",
        "-m",
        "Example release",
        &f.head,
    ]);
    let mut o = options(&commit(f.dir.path()));
    o.initial_core.clear();
    let plan = f.repository.next(&c, &o).unwrap();
    assert_eq!(plan.tag, "v2.3.4+20261024.9");
    assert_eq!(plan.previous_tag, "build/2.3.4+20261024.1");
    assert_eq!(
        f.repository.inspect(&c).unwrap().version,
        "2.3.4-snapshot+20261024.1"
    );
}
#[test]
fn reject_allocation_identity_and_policy_errors() {
    let f = Fixture::new();
    let c = Control::default();
    let mut cases = vec![
        options(&f.head[..12]),
        options("HEAD"),
        options(&"f".repeat(40)),
    ];
    let mut o = options(&f.head);
    o.pr = 0;
    cases.push(o);
    let mut o = options(&f.head);
    o.initial_core.clear();
    cases.push(o);
    let mut o = options(&f.head);
    o.bump = Bump::Patch;
    cases.push(o);
    let mut o = options(&f.head);
    o.branch = "missing".into();
    cases.push(o);
    let mut o = options(&f.head);
    o.branch = "refs/tags/main".into();
    cases.push(o);
    for o in cases {
        assert!(f.repository.next(&c, &o).is_err(), "{o:?}");
    }
    f.run(&["switch", "-c", "side"]);
    let side = commit(f.dir.path());
    f.run(&["switch", "main"]);
    assert!(f.repository.next(&c, &options(&side)).is_err());
    assert!(Repository::new("", &c).is_err());
    assert!(Repository::new(".", &c).is_err());
    let sub = f.dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    assert!(Repository::new(sub, &c).is_err());
}
#[test]
fn reject_conflicting_malformed_and_ambiguous_tags() {
    for mode in ["malformed", "ambiguous", "target", "elsewhere"] {
        let f = Fixture::new();
        match mode {
            "malformed" => {
                f.run(&["tag", "v1.2.3+20260230.1", &f.head]);
            }
            "ambiguous" => {
                f.run(&["tag", "v1.2.3+20261024.1", &f.head]);
                f.run(&["tag", "v2.0.0+20261024.2", &f.head]);
            }
            "target" => {
                f.run(&["tag", "build/8.0.0+20261024.2", &f.head]);
            }
            _ => {
                f.run(&["tag", "v1.2.3+20261024.9", &f.head]);
            }
        }
        let target = if mode == "target" {
            f.head.clone()
        } else {
            commit(f.dir.path())
        };
        assert!(
            f.repository
                .next(&Control::default(), &options(&target))
                .is_err(),
            "{mode}"
        );
    }
}
#[test]
fn second_parent_tags_and_annotated_object_identity_are_rejected() {
    let f = Fixture::new();
    let c = Control::default();
    f.run(&["tag", "v1.2.3+20261024.1", &f.head]);
    f.run(&["switch", "-c", "side"]);
    let side = commit(f.dir.path());
    f.run(&["tag", "v8.0.0+20261024.2", &side]);
    f.run(&["switch", "main"]);
    commit(f.dir.path());
    f.run(&["merge", "--no-ff", "side", "-m", "Example merge"]);
    let mut o = options(&side);
    o.initial_core.clear();
    assert!(f.repository.next(&c, &o).is_err());
    o.commit = f.run(&["rev-parse", "HEAD"]);
    assert_eq!(
        f.repository.next(&c, &o).unwrap().previous_tag,
        "v1.2.3+20261024.1"
    );
    f.run(&["tag", "-a", "example", "-m", "Example annotated tag"]);
    o.commit = f.run(&["rev-parse", "refs/tags/example"]);
    assert!(f.repository.next(&c, &o).is_err());
}
#[test]
fn explicit_initial_core_is_bootstrap_only() {
    let f = Fixture::new();
    let c = Control::default();
    f.run(&["tag", "v1.2.3+20261024.1", &f.head]);
    let mut o = options(&commit(f.dir.path()));
    assert!(f.repository.next(&c, &o).is_err());
    o.initial_core = "not-a-version".into();
    assert!(f.repository.next(&c, &o).is_err());
}
#[test]
fn remote_publication_idempotence_and_failed_push_preserves_local_tag() {
    let f = Fixture::new();
    let remote = f.remote();
    let c = Control::default();
    let mut o = options(&f.head);
    let first = f.repository.tag(&c, &o, "origin").unwrap();
    assert!(first.created && first.local && first.remote);
    let again = f.repository.tag(&c, &o, "origin").unwrap();
    assert!(!again.created && again.remote);
    o.commit = commit(f.dir.path());
    o.initial_core.clear();
    o.pr = 10;
    let hook = remote.path().join("hooks").join("pre-receive");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let error = f.repository.tag(&c, &o, "origin").unwrap_err();
    assert!(error.result.created && error.result.local && !error.result.remote);
    assert!(!error.to_string().contains(f.dir.path().to_str().unwrap()));
    assert!(!error.to_string().contains(remote.path().to_str().unwrap()));
    fs::remove_file(hook).unwrap();
    let retry = f.repository.tag(&c, &o, "origin").unwrap();
    assert!(!retry.created && retry.remote);
}
#[test]
fn remote_preflight_rejects_divergent_history_before_creating_tag() {
    for mode in [
        "missing-local",
        "moved",
        "missing-predecessor",
        "malformed",
        "target",
    ] {
        let f = Fixture::new();
        let remote = f.remote();
        f.run(&["tag", "v1.2.3+20261024.1", &f.head]);
        let target = commit(f.dir.path());
        let mut o = options(&target);
        o.initial_core.clear();
        match mode {
            "missing-local" => {
                git(remote.path(), &["tag", "v4.0.0+20261024.2", &f.head]);
            }
            "moved" => {
                git(remote.path(), &["tag", "v1.2.3+20261024.1", &f.head]);
                f.run(&["tag", "-f", "v1.2.3+20261024.1", &target]);
            }
            "malformed" => {
                git(remote.path(), &["tag", "v1.2.3+20260230.1", &f.head]);
            }
            "target" => {
                f.run(&["push", "origin", "main"]);
                git(remote.path(), &["tag", "v9.0.0+20261024.8", &target]);
            }
            _ => (),
        }
        let error = f
            .repository
            .tag(&Control::default(), &o, "origin")
            .unwrap_err();
        assert!(!error.result.created, "{mode}");
        assert!(f.run(&["tag", "--list", "v1.2.3+20261024.9"]).is_empty());
    }
}
#[test]
fn named_remote_and_single_matching_destination_are_required() {
    let f = Fixture::new();
    let c = Control::default();
    for name in [
        "--all",
        "https://user:secret@example.invalid/project.git",
        "x\nsecret",
        "missing",
        "x..y",
    ] {
        let error = f.repository.tag(&c, &options(&f.head), name).unwrap_err();
        assert!(!error.result.created);
        assert!(!error.to_string().contains("secret"));
    }
    let remote = f.remote();
    let other = tempfile::tempdir().unwrap();
    git(other.path(), &["init", "--bare"]);
    f.run(&[
        "config",
        "--add",
        "remote.origin.pushurl",
        other.path().to_str().unwrap(),
    ]);
    assert!(
        !f.repository
            .tag(&c, &options(&f.head), "origin")
            .unwrap_err()
            .result
            .created
    );
    f.run(&[
        "config",
        "--add",
        "remote.origin.pushurl",
        remote.path().to_str().unwrap(),
    ]);
    assert!(
        !f.repository
            .tag(&c, &options(&f.head), "origin")
            .unwrap_err()
            .result
            .created
    );
}
#[test]
fn shallow_grafts_and_replacement_objects_do_not_change_history_policy() {
    let f = Fixture::new();
    let c = Control::default();
    f.run(&["tag", "v1.2.3+20261024.1", &f.head]);
    let target = commit(f.dir.path());
    let mut o = options(&target);
    o.initial_core.clear();
    let shallow = tempfile::tempdir().unwrap();
    let clone = shallow.path().join("clone");
    let url = format!(
        "file:///{}",
        f.dir.path().to_string_lossy().replace('\\', "/")
    );
    git(
        shallow.path(),
        &["clone", "--depth=1", &url, clone.to_str().unwrap()],
    );
    let r = Repository::new(&clone, &c).unwrap();
    assert!(r.next(&c, &o).is_err());
    assert!(r.inspect(&c).is_err());
    assert!(r.commit_count(&c, "main").is_err());
    let graft = f.dir.path().join(".git/info/grafts");
    fs::write(&graft, format!("{target}\n")).unwrap();
    assert!(f.repository.next(&c, &o).is_err());
    assert!(f.repository.inspect(&c).is_err());
    fs::remove_file(graft).unwrap();
    f.run(&["replace", &target, &f.head]);
    assert_eq!(
        f.repository.next(&c, &o).unwrap().previous_tag,
        "v1.2.3+20261024.1"
    );
}
#[test]
fn cancellation_and_expiry_apply_to_constructor_and_inspection() {
    let f = Fixture::new();
    let canceled = Control::default();
    canceled.cancel();
    assert!(Repository::new(f.dir.path(), &canceled).is_err());
    assert!(f.repository.inspect(&canceled).is_err());
    let expired = Control::new(Duration::ZERO);
    assert!(Repository::new(f.dir.path(), &expired).is_err());
}
#[test]
fn primary_main_is_primary_even_from_linked_checkout_and_rejects_bare_or_wrong_branch() {
    let f = Fixture::new();
    let c = Control::default();
    assert_eq!(
        f.repository.primary_main(&c, "main").unwrap(),
        fs::canonicalize(f.dir.path()).unwrap()
    );
    let linked_root = tempfile::tempdir().unwrap();
    let linked = linked_root.path().join("linked");
    f.run(&["worktree", "add", "-b", "feature", linked.to_str().unwrap()]);
    let r = Repository::new(&linked, &c).unwrap();
    assert_eq!(
        r.primary_main(&c, "main").unwrap(),
        fs::canonicalize(f.dir.path()).unwrap()
    );
    assert!(r.primary_main(&c, "feature").is_err());
    let remote = f.remote();
    assert!(
        Repository::new(remote.path(), &c)
            .unwrap()
            .primary_main(&c, "main")
            .is_err()
    );
    f.run(&["switch", "-c", "different"]);
    assert!(f.repository.primary_main(&c, "main").is_err());
    f.run(&["worktree", "remove", linked.to_str().unwrap()]);
}
#[test]
fn counter_files_must_be_ignored_and_untracked_case_insensitively() {
    let f = Fixture::new();
    let c = Control::default();
    assert!(f.repository.check_counter_files(&c).is_err());
    fs::write(
        f.dir.path().join(".gitignore"),
        "VERSION\nVERSION.authority.json\n",
    )
    .unwrap();
    f.repository.check_counter_files(&c).unwrap();
    fs::write(f.dir.path().join("VERSION"), "100\n").unwrap();
    f.run(&["add", "-f", "VERSION"]);
    assert!(f.repository.check_counter_files(&c).is_err());
    f.run(&["reset", "HEAD", "--", "VERSION"]);
    fs::remove_file(f.dir.path().join("VERSION")).unwrap();
    fs::write(f.dir.path().join("version"), "legacy\n").unwrap();
    f.run(&["add", "-f", "version"]);
    assert!(f.repository.check_counter_files(&c).is_err());
}
#[test]
fn commit_count_counts_reachable_side_commits_and_excludes_unrelated_refs() {
    let f = Fixture::new();
    let c = Control::default();
    f.run(&["switch", "-c", "side"]);
    commit(f.dir.path());
    f.run(&["switch", "main"]);
    commit(f.dir.path());
    f.run(&["merge", "--no-ff", "side", "-m", "Merge example"]);
    let evidence = f.repository.commit_count(&c, "main").unwrap();
    assert_eq!(evidence.count, 4);
    assert_eq!(evidence.commit, f.run(&["rev-parse", "HEAD"]));
    assert_eq!(
        evidence.command,
        format!("git rev-list --count {} --", evidence.commit)
    );
    f.run(&["switch", "--orphan", "unrelated"]);
    commit(f.dir.path());
    commit(f.dir.path());
    assert!(f.repository.commit_count(&c, "main").is_err());
    f.run(&["switch", "main"]);
    assert_eq!(f.repository.commit_count(&c, "main").unwrap().count, 4);
}
#[test]
fn release_verification_requires_existing_tag_selected_head_policy_and_clean_source() {
    let f = Fixture::new();
    let c = Control::default();
    let o = options(&f.head);
    assert!(
        f.repository
            .verify_release(&c, "1.2.3+20261024.9", &o)
            .is_err()
    );
    let tagged = f.repository.tag(&c, &o, "").unwrap();
    f.repository
        .verify_release(&c, &tagged.plan.version, &o)
        .unwrap();
    assert!(
        f.repository
            .verify_release(&c, "2.0.0+20261024.9", &o)
            .is_err()
    );
    fs::write(f.dir.path().join("untracked"), "unique input").unwrap();
    assert!(
        f.repository
            .verify_release(&c, &tagged.plan.version, &o)
            .is_err()
    );
    fs::remove_file(f.dir.path().join("untracked")).unwrap();
    commit(f.dir.path());
    assert!(
        f.repository
            .verify_release(&c, &tagged.plan.version, &o)
            .is_err()
    );
}

// Exercise inherited environment isolation in a child test process so parallel
// tests never mutate process-wide environment or require unsafe env setters.
#[test]
fn inherited_git_environment_isolation() {
    const MARKER: &str = "RUST_VERSIONING_GIT_ISOLATION_HELPER";
    if std::env::var_os(MARKER).is_some() {
        let dir = PathBuf::from(std::env::var_os("RUST_VERSIONING_GIT_FIXTURE").unwrap());
        let r = Repository::new(dir, &Control::default()).unwrap();
        let head = std::env::var("RUST_VERSIONING_GIT_HEAD").unwrap();
        r.next(&Control::default(), &options(&head)).unwrap();
        return;
    }
    let f = Fixture::new();
    let other = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "inherited_git_environment_isolation",
        "--nocapture",
    ])
    .env(MARKER, "1")
    .env("RUST_VERSIONING_GIT_FIXTURE", f.dir.path())
    .env("RUST_VERSIONING_GIT_HEAD", &f.head);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_SHALLOW_FILE",
        "GIT_QUARANTINE_PATH",
    ] {
        cmd.env(key, other.path().join("private-input"));
    }
    cmd.env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.bare")
        .env("GIT_CONFIG_VALUE_0", "true")
        .env("GIT_CONFIG_PARAMETERS", "invalid secret override");
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn sha256_commit_identity_is_not_truncated() {
    let dir = tempfile::tempdir().unwrap();
    git(
        dir.path(),
        &["init", "-b", "main", "--object-format=sha256"],
    );
    git(dir.path(), &["config", "commit.gpgsign", "false"]);
    let head = commit(dir.path());
    assert_eq!(head.len(), 64);
    let control = Control::default();
    let repository = Repository::new(dir.path(), &control).unwrap();
    let plan = repository.next(&control, &options(&head)).unwrap();
    assert_eq!(plan.commit, head);
    repository.tag(&control, &options(&head), "").unwrap();
    assert_eq!(repository.inspect(&control).unwrap().commit, head);
    assert_eq!(repository.commit_count(&control, "main").unwrap().count, 1);
}
#[test]
fn release_verification_preserves_reviewed_bump_policy() {
    let f = Fixture::new();
    let control = Control::default();
    f.repository.tag(&control, &options(&f.head), "").unwrap();
    let target = commit(f.dir.path());
    let mut o = options(&target);
    o.initial_core.clear();
    o.bump = Bump::Minor;
    o.pr = 10;
    let result = f.repository.tag(&control, &o, "").unwrap();
    f.repository
        .verify_release(&control, &result.plan.version, &o)
        .unwrap();
    o.bump = Bump::Inherit;
    assert!(
        f.repository
            .verify_release(&control, &result.plan.version, &o)
            .is_err()
    );
}

#[test]
fn remote_inventory_strips_only_its_outer_tag_namespace() {
    for annotated in [false, true] {
        let f = Fixture::new();
        let remote = f.remote();
        // This legal tag's name itself begins with refs/tags/. Only the
        // inventory's outer namespace is removed; the name is not an app tag.
        let unrelated = "refs/tags/v9.8.7+20261107.8";
        if annotated {
            f.run(&[
                "tag",
                "-a",
                unrelated,
                "-m",
                "Unrelated namespace fixture",
                &f.head,
            ]);
        } else {
            f.run(&["tag", unrelated, &f.head]);
        }
        let reference = format!("refs/tags/{unrelated}");
        f.run(&["push", "origin", &format!("{reference}:{reference}")]);
        let before = git(remote.path(), &["rev-parse", "--verify", &reference]);
        let control = Control::default();
        let planned = f.repository.next(&control, &options(&f.head)).unwrap();
        let published = f
            .repository
            .tag(&control, &options(&f.head), "origin")
            .unwrap();
        assert_eq!(published.plan, planned);
        assert!(published.local && published.remote && published.created);
        assert_eq!(
            git(remote.path(), &["rev-parse", "--verify", &reference]),
            before
        );
        assert_eq!(
            git(
                remote.path(),
                &[
                    "rev-parse",
                    "--verify",
                    &format!("refs/tags/{}", planned.tag)
                ]
            ),
            f.head
        );
    }
}

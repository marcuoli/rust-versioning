#![cfg(feature = "build-tools")]
use rust_versioning::{
    Control,
    buildcounter::{Request, Reservation, Seed, Status, Store},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::Duration,
};
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn control() -> Control {
    Control::new(Duration::from_secs(30))
}
fn req(id: &str) -> Request {
    Request {
        id: id.into(),
        version: "0.0.0+unknown".into(),
        commit: COMMIT.into(),
    }
}
fn seed() -> Seed {
    Seed {
        number: 70,
        method: "legacy".into(),
        commit: COMMIT.into(),
        command: "inspect VERSION <&> history".into(),
        evidence: "synthetic continuity evidence".into(),
        checked_time: "2026-11-05T20:00:00Z".into(),
    }
}
struct Fixture {
    _temp: tempfile::TempDir,
    journal: PathBuf,
    main: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("main");
        fs::create_dir(&main).unwrap();
        let output = Command::new("git")
            .args(["init", "--initial-branch=main"])
            .arg(&main)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let journal = temp.path().join("journal");
        Self {
            _temp: temp,
            journal,
            main,
        }
    }
    fn store(&self) -> Store {
        Store::initialize(&self.journal, "fixture-app", None, None, &control()).unwrap()
    }
    fn version(&self) -> PathBuf {
        self.main.join("VERSION")
    }
    fn receipt(&self, number: u64) -> PathBuf {
        self.journal
            .join("reservations")
            .join(format!("{number:020}.json"))
    }
}
fn replace_header(f: &Fixture, from: &str, to: &str) {
    let p = f.journal.join("counter.json");
    let data = fs::read_to_string(&p).unwrap();
    assert!(data.contains(from));
    fs::write(p, data.replacen(from, to, 1)).unwrap();
}
#[test]
fn explicit_init_retry_and_original_timestamp() {
    let f = Fixture::new();
    assert!(Store::open(&f.journal, "fixture-app").is_err());
    assert!(!f.journal.exists());
    let s = f.store();
    assert!(Store::initialize(&f.journal, "fixture-app", None, None, &control()).is_err());
    assert!(Store::open(&f.journal, "other-app").is_err());
    let first = s.reserve(&control(), req("one")).unwrap();
    assert_eq!(first.info.overall_build_number, 1);
    chrono::DateTime::parse_from_rfc3339(&first.info.build_time).unwrap();
    assert_eq!(
        Store::open(&f.journal, "fixture-app")
            .unwrap()
            .reserve(&control(), req("one"))
            .unwrap(),
        first
    );
    let mut changed = req("one");
    changed.commit = "b".repeat(40);
    assert!(s.reserve(&control(), changed).is_err());
    assert_eq!(
        s.reserve(&control(), req("two"))
            .unwrap()
            .info
            .overall_build_number,
        2
    );
    assert_eq!(s.status(&control()).unwrap().tracked_attempts, 2);
}
#[test]
fn concurrent_allocations_and_migration_share_the_lock() {
    let f = Fixture::new();
    let s = Arc::new(f.store());
    let mut workers = Vec::new();
    for i in 0..16 {
        let s = s.clone();
        workers.push(thread::spawn(move || {
            s.reserve(&control(), req(&format!("worker-{i}"))).unwrap()
        }));
    }
    let migrate = {
        let s = s.clone();
        thread::spawn(move || s.migrate(&control(), seed()).unwrap())
    };
    let mut numbers = std::collections::HashSet::new();
    for w in workers {
        assert!(numbers.insert(w.join().unwrap().info.overall_build_number));
    }
    migrate.join().unwrap();
    let status = s.status(&control()).unwrap();
    assert_eq!(status.last_number, 86);
    assert_eq!(status.tracked_attempts, 16);
}
#[test]
fn abandoned_lock_obeys_deadline_and_cancellation_without_stealing() {
    let f = Fixture::new();
    let s = f.store();
    let lock = f.journal.join(".lock");
    fs::create_dir(&lock).unwrap();
    assert!(
        s.reserve(&Control::new(Duration::from_millis(40)), req("timeout"))
            .is_err()
    );
    assert!(lock.is_dir());
    let c = control();
    c.cancel();
    assert!(s.status(&c).is_err());
    assert!(lock.is_dir());
    fs::remove_dir(lock).unwrap();
    assert_eq!(s.status(&control()).unwrap().last_number, 0);
}
#[test]
fn uncertain_tail_or_record_corruption_never_reuses_a_number() {
    for mode in [
        "missing-record",
        "missing-log",
        "truncated-log",
        "pending-issue",
        "gap",
        "unknown-entry",
        "duplicate-key",
        "unknown-field",
        "alternate-json",
        "oversize",
        "bad-authority",
        "missing-metadata",
    ] {
        let f = Fixture::new();
        let s = f.store();
        s.reserve(&control(), req("one")).unwrap();
        match mode {
            "missing-record" => fs::remove_file(f.receipt(1)).unwrap(),
            "missing-log" => fs::remove_file(f.journal.join("issued.log")).unwrap(),
            "truncated-log" => fs::write(f.journal.join("issued.log"), b"").unwrap(),
            "pending-issue" => fs::write(
                f.journal.join("issued.log"),
                b"00000000000000000001\n00000000000000000002\n",
            )
            .unwrap(),
            "gap" => fs::rename(f.receipt(1), f.receipt(2)).unwrap(),
            "unknown-entry" => {
                fs::write(f.journal.join("reservations/evidence"), b"retain").unwrap()
            }
            "duplicate-key" => replace_header(&f, "\"schema\":2", "\"schema\":2,\"schema\":2"),
            "unknown-field" => replace_header(&f, "\"schema\":2", "\"schema\":2,\"unknown\":1"),
            "alternate-json" => replace_header(&f, "\"schema\":2", "\"schema\": 2"),
            "oversize" => fs::write(f.receipt(1), vec![b'x'; 16385]).unwrap(),
            "bad-authority" => {
                let p = f.receipt(1);
                let data = fs::read_to_string(&p).unwrap();
                let id = s.status(&control()).unwrap().counter_id;
                fs::write(p, data.replace(&id, &"b".repeat(32))).unwrap();
            }
            "missing-metadata" => fs::remove_file(f.journal.join("counter.json")).unwrap(),
            _ => unreachable!(),
        }
        assert!(
            s.reserve(&control(), req("two")).is_err(),
            "accepted {mode}"
        );
    }
}
#[test]
fn schema_one_migration_preserves_historical_bytes_and_retries() {
    let f = Fixture::new();
    let s = f.store();
    replace_header(&f, "\"schema\":2", "\"schema\":1");
    fs::remove_file(f.journal.join("VERSION")).unwrap();
    let first = s.reserve(&control(), req("one")).unwrap();
    s.reserve(&control(), req("two")).unwrap();
    let bytes = fs::read(f.receipt(1)).unwrap();
    assert_eq!(s.migrate(&control(), seed()).unwrap().last_number, 72);
    assert_eq!(fs::read(f.receipt(1)).unwrap(), bytes);
    assert_eq!(s.reserve(&control(), req("one")).unwrap(), first);
    assert_eq!(
        s.reserve(&control(), req("three"))
            .unwrap()
            .info
            .overall_build_number,
        73
    );
    let mut later = seed();
    later.checked_time = "2026-11-06T20:00:00Z".into();
    assert_eq!(s.migrate(&control(), later).unwrap().last_number, 73);
    let mut changed = seed();
    changed.number += 1;
    assert!(s.migrate(&control(), changed).is_err());
}
#[test]
fn seeded_initialization_rejects_invalid_or_overflow_and_missing_evidence() {
    for mode in [
        "missing-version",
        "wrong-version",
        "missing-baseline",
        "digest-change",
        "unexpected-baseline",
        "overflow",
    ] {
        let f = Fixture::new();
        let mut initial = seed();
        if mode == "overflow" {
            initial.number = u64::MAX;
        }
        let s =
            Store::initialize(&f.journal, "fixture-app", None, Some(initial), &control()).unwrap();
        match mode {
            "missing-version" => fs::remove_file(f.journal.join("VERSION")).unwrap(),
            "wrong-version" => fs::write(f.journal.join("VERSION"), b"1.2.3+20261107.1\n").unwrap(),
            "missing-baseline" => fs::remove_file(f.journal.join("baseline.json")).unwrap(),
            "digest-change" => {
                let p = f.journal.join("baseline.json");
                let mut b = fs::read(&p).unwrap();
                b.push(b' ');
                fs::write(p, b).unwrap();
            }
            "unexpected-baseline" => {
                let p = f.journal.join("counter.json");
                let data = fs::read_to_string(&p).unwrap();
                let start = data.find(",\"baseline_sha256\"").unwrap();
                let end = data[start + 1..].find('}').unwrap() + start + 1;
                fs::write(p, format!("{}{}", &data[..start], &data[end..])).unwrap();
            }
            _ => {}
        }
        assert!(
            s.reserve(&control(), req("blocked")).is_err(),
            "accepted {mode}"
        );
    }
    let f = Fixture::new();
    let mut invalid = seed();
    invalid.command = "&".repeat(4096);
    invalid.evidence = invalid.command.clone();
    assert!(Store::initialize(&f.journal, "fixture-app", None, Some(invalid), &control()).is_err());
    assert!(!f.journal.exists());
}
#[test]
fn relocation_and_readonly_checks_preserve_all_history() {
    let f = Fixture::new();
    let s = f.store();
    s.migrate(&control(), seed()).unwrap();
    let first = s.reserve(&control(), req("one")).unwrap();
    let receipt = fs::read(f.receipt(71)).unwrap();
    let issued = fs::read(f.journal.join("issued.log")).unwrap();
    assert!(s.check_location(&control(), &f.version()).is_err());
    assert!(!f.version().exists());
    let status = s.relocate_version(&control(), &f.version()).unwrap();
    assert_eq!(status.last_number, 71);
    assert!(status.location_compliant);
    assert_eq!(fs::read(f.receipt(71)).unwrap(), receipt);
    assert_eq!(fs::read(f.journal.join("issued.log")).unwrap(), issued);
    assert_eq!(
        fs::read(f.journal.join("VERSION.retired")).unwrap(),
        b"71\n"
    );
    assert!(!f.journal.join("VERSION").exists());
    assert_eq!(
        s.check_location(&control(), &f.version())
            .unwrap()
            .tracked_attempts,
        1
    );
    assert_eq!(s.reserve(&control(), req("one")).unwrap(), first);
    assert_eq!(
        s.reserve(&control(), req("two"))
            .unwrap()
            .info
            .overall_build_number,
        72
    );
    assert_eq!(
        s.relocate_version(&control(), &f.version())
            .unwrap()
            .last_number,
        72
    );
    let other = f._temp.path().join("other");
    fs::create_dir(&other).unwrap();
    assert!(
        s.relocate_version(&control(), &other.join("VERSION"))
            .is_err()
    );
    fs::remove_file(f.journal.join("VERSION.retired")).unwrap();
    assert!(s.status(&control()).is_err());
}
#[test]
fn relocation_pending_transaction_resumes_but_copies_and_other_targets_fail() {
    let f = Fixture::new();
    let s = f.store();
    s.reserve(&control(), req("one")).unwrap();
    let header = f.journal.join("counter.json");
    let data = fs::read_to_string(&header).unwrap();
    // Preserve the exact Go field order, including omission of zero-value fields.
    let path = |p: &Path| serde_json::to_string(p.to_str().unwrap()).unwrap();
    fs::write(&header,data.replace("\"schema\":2","\"schema\":3").replace("}\n",&format!(",\"version_file\":{},\"journal_path\":{},\"version_pending\":true,\"located_number\":1,\"had_version\":true}}\n",path(&f.version()),path(&f.journal)))).unwrap();
    assert!(s.status(&control()).is_err());
    assert!(s.reserve(&control(), req("blocked")).is_err());
    let copy = f._temp.path().join("copy");
    fs::create_dir(&copy).unwrap();
    fs::create_dir(copy.join("reservations")).unwrap();
    fs::copy(&header, copy.join("counter.json")).unwrap();
    assert!(Store::open(&copy, "fixture-app").is_err());
    assert!(!f.version().exists());
    assert_eq!(
        s.relocate_version(&control(), &f.version())
            .unwrap()
            .last_number,
        1
    );
    replace_header(
        &f,
        "\"located_number\":1",
        "\"version_pending\":true,\"located_number\":1",
    );
    assert_eq!(
        s.relocate_version(&control(), &f.version())
            .unwrap()
            .last_number,
        1
    );
    let owner = f.version().with_file_name("VERSION.authority.json");
    fs::remove_file(owner).unwrap();
    assert!(s.status(&control()).is_err());
}
#[test]
fn bound_initialization_and_later_baseline_keep_ownership() {
    let f = Fixture::new();
    let s = Store::initialize(
        &f.journal,
        "fixture-app",
        Some(&f.version()),
        None,
        &control(),
    )
    .unwrap();
    s.reserve(&control(), req("one")).unwrap();
    assert_eq!(s.migrate(&control(), seed()).unwrap().last_number, 71);
    s.check_location(&control(), &f.version()).unwrap();
    let second = f._temp.path().join("second");
    let mut initial = seed();
    initial.number = 71;
    assert!(
        Store::initialize(
            &second,
            "fixture-app",
            Some(&f.version()),
            Some(initial),
            &control()
        )
        .is_err()
    );
    assert!(!second.exists());
}
#[test]
fn conflicting_release_version_is_preserved_before_any_relocation_mutation() {
    let f = Fixture::new();
    let s = f.store();
    let before = fs::read(f.journal.join("counter.json")).unwrap();
    fs::write(f.version(), b"1.2.3+20261107.8\n").unwrap();
    assert!(s.relocate_version(&control(), &f.version()).is_err());
    assert_eq!(fs::read(f.journal.join("counter.json")).unwrap(), before);
    assert_eq!(fs::read(f.version()).unwrap(), b"1.2.3+20261107.8\n");
    assert!(
        Store::initialize(
            &f.main.join("inside"),
            "fixture-app",
            Some(&f.version()),
            None,
            &control()
        )
        .is_err()
    );
}

fn go_run(binary: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new(binary).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "Go oracle failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
#[test]
#[ignore = "requires explicit GO_VERSIONING_REFERENCE and installed Go; allocates only isolated synthetic fixtures"]
fn actual_go_rust_go_wire_compatibility() {
    let reference = std::env::var("GO_VERSIONING_REFERENCE")
        .expect("explicit first-party Go reference source required");
    let f = Fixture::new();
    let module = f._temp.path().join("oracle");
    fs::create_dir(&module).unwrap();
    fs::write(module.join("go.mod"),format!("module fixture.invalid/counter-oracle\n\ngo 1.27.3\n\nrequire github.com/marcuoli/go-versioning v0.0.0\nreplace github.com/marcuoli/go-versioning => {}\n",reference.replace('\\',"/"))).unwrap();
    fs::write(
        module.join("main.go"),
        include_str!("counter_support/main.go"),
    )
    .unwrap();
    let binary = module.join(if cfg!(windows) {
        "counter-oracle.exe"
    } else {
        "counter-oracle"
    });
    let go = std::env::var("GO_VERSIONING_GO").unwrap_or_else(|_| "go".into());
    let out = Command::new(go)
        .current_dir(&module)
        .args(["build", "-mod=mod", "-o"])
        .arg(&binary)
        .arg(".")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let journal = f.journal.to_str().unwrap();
    let version = f.version();
    let version = version.to_str().unwrap();
    go_run(&binary, &["init", journal]);
    replace_header(&f, "\"schema\":2", "\"schema\":1");
    fs::remove_file(f.journal.join("VERSION")).unwrap();
    let first: Reservation =
        serde_json::from_slice(&go_run(&binary, &["reserve", journal, "go-one"])).unwrap();
    let s = Store::open(&f.journal, "fixture-app").unwrap();
    assert_eq!(s.reserve(&control(), req("go-one")).unwrap(), first);
    assert_eq!(
        s.reserve(&control(), req("rust-two"))
            .unwrap()
            .info
            .overall_build_number,
        2
    );
    let status: Status = serde_json::from_slice(&go_run(&binary, &["migrate", journal])).unwrap();
    assert_eq!(status.last_number, 72);
    assert_eq!(
        s.reserve(&control(), req("rust-three"))
            .unwrap()
            .info
            .overall_build_number,
        73
    );
    let go_four: Reservation =
        serde_json::from_slice(&go_run(&binary, &["reserve", journal, "go-four"])).unwrap();
    assert_eq!(go_four.info.overall_build_number, 74);
    let historical = fs::read(f.receipt(1)).unwrap();
    s.relocate_version(&control(), Path::new(version)).unwrap();
    go_run(&binary, &["check", journal, version]);
    let go_five: Reservation =
        serde_json::from_slice(&go_run(&binary, &["reserve", journal, "go-five"])).unwrap();
    assert_eq!(go_five.info.overall_build_number, 75);
    assert_eq!(s.reserve(&control(), req("go-one")).unwrap(), first);
    assert_eq!(fs::read(f.receipt(1)).unwrap(), historical);
    // Real Go processes and Rust threads contend on the same live fixture lock.
    let mut go_children = Vec::new();
    let mut rust_workers = Vec::new();
    for index in 0..4 {
        go_children.push(
            Command::new(&binary)
                .args(["reserve", journal, &format!("go-concurrent-{index}")])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let store = s.clone();
        rust_workers.push(thread::spawn(move || {
            store
                .reserve(&control(), req(&format!("rust-concurrent-{index}")))
                .unwrap()
        }));
    }
    let mut mixed_numbers = std::collections::HashSet::new();
    for child in go_children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let receipt: Reservation = serde_json::from_slice(&output.stdout).unwrap();
        assert!(mixed_numbers.insert(receipt.info.overall_build_number));
    }
    for worker in rust_workers {
        assert!(mixed_numbers.insert(worker.join().unwrap().info.overall_build_number));
    }
    assert_eq!(mixed_numbers.len(), 8);
    assert_eq!(
        s.check_location(&control(), Path::new(version))
            .unwrap()
            .last_number,
        83
    );

    // Reverse direction: Rust initializes/migrates, Go relocates and allocates.
    let reverse = Fixture::new();
    let r = reverse.store();
    r.reserve(&control(), req("rust-first")).unwrap();
    r.migrate(&control(), seed()).unwrap();
    let p = reverse.journal.to_str().unwrap();
    let v = reverse.version();
    go_run(&binary, &["relocate", p, v.to_str().unwrap()]);
    // A completed Go relocation with pending final header resumes in Rust.
    replace_header(
        &reverse,
        "\"located_number\":71",
        "\"version_pending\":true,\"located_number\":71",
    );
    r.relocate_version(&control(), &v).unwrap();
    go_run(&binary, &["check", p, v.to_str().unwrap()]);

    let receipt: Reservation =
        serde_json::from_slice(&go_run(&binary, &["reserve", p, "go-second"])).unwrap();
    assert_eq!(receipt.info.overall_build_number, 72);
    r.check_location(&control(), &v).unwrap();
    // Schema3 ownership initialized directly by either language is shared too.
    let go_bound = Fixture::new();
    let go_version = go_bound.version();
    go_run(
        &binary,
        &[
            "init-at",
            go_bound.journal.to_str().unwrap(),
            go_version.to_str().unwrap(),
        ],
    );
    let bound = Store::open(&go_bound.journal, "fixture-app").unwrap();
    bound.check_location(&control(), &go_version).unwrap();
    bound.migrate(&control(), seed()).unwrap();
    let next: Reservation = serde_json::from_slice(&go_run(
        &binary,
        &[
            "reserve",
            go_bound.journal.to_str().unwrap(),
            "go-after-rust-migration",
        ],
    ))
    .unwrap();
    assert_eq!(next.info.overall_build_number, 71);
    let rust_bound = Fixture::new();
    let rust_version = rust_bound.version();
    let bound = Store::initialize(
        &rust_bound.journal,
        "fixture-app",
        Some(&rust_version),
        Some(seed()),
        &control(),
    )
    .unwrap();
    let next: Reservation = serde_json::from_slice(&go_run(
        &binary,
        &[
            "reserve",
            rust_bound.journal.to_str().unwrap(),
            "go-after-rust-seed-init",
        ],
    ))
    .unwrap();
    assert_eq!(next.info.overall_build_number, 71);
    bound.check_location(&control(), &rust_version).unwrap();
}

#[test]
fn counter_process_worker() {
    let Ok(path) = std::env::var("RUST_VERSIONING_COUNTER_WORKER_STORE") else {
        return;
    };
    let id = std::env::var("RUST_VERSIONING_COUNTER_WORKER_ID").unwrap();
    let store = Store::open(Path::new(&path), "fixture-app").unwrap();
    for i in 0..5 {
        store
            .reserve(&control(), req(&format!("process-{id}-{i}")))
            .unwrap();
    }
}
#[test]
fn independent_processes_allocate_one_persistent_sequence() {
    let f = Fixture::new();
    let s = f.store();
    let mut children = Vec::new();
    for id in 0..4 {
        children.push(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "counter_process_worker", "--nocapture"])
                .env("RUST_VERSIONING_COUNTER_WORKER_STORE", &f.journal)
                .env("RUST_VERSIONING_COUNTER_WORKER_ID", id.to_string())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(s.status(&control()).unwrap().last_number, 20);
}
#[test]
fn concurrent_relocation_and_allocation_preserve_location() {
    let f = Fixture::new();
    let s = Arc::new(f.store());
    let mut workers = Vec::new();
    for i in 0..12 {
        let s = s.clone();
        workers.push(thread::spawn(move || {
            s.reserve(&control(), req(&format!("allocation-{i}")))
                .unwrap();
        }));
    }
    for _ in 0..4 {
        let s = s.clone();
        let target = f.version();
        workers.push(thread::spawn(move || {
            s.relocate_version(&control(), &target).unwrap();
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(
        s.check_location(&control(), &f.version())
            .unwrap()
            .last_number,
        12
    );
}

#[test]
fn request_metadata_uses_shared_unknown_and_commit_normalization() {
    let f = Fixture::new();
    let s = f.store();
    let request = Request {
        id: "unknown-version".into(),
        version: String::new(),
        commit: "A".repeat(40),
    };
    let receipt = s.reserve(&control(), request).unwrap();
    assert_eq!(receipt.info.version, "0.0.0+unknown");
    assert_eq!(receipt.info.commit, COMMIT);
    s.status(&control()).unwrap();
}

#[cfg(windows)]
#[test]
fn failed_version_publication_retains_known_reservation_and_uncertain_state() {
    use rust_versioning::buildcounter::ReservationFailure;
    struct RestorePermissions {
        path: PathBuf,
        original: fs::Permissions,
    }
    impl Drop for RestorePermissions {
        fn drop(&mut self) {
            fs::set_permissions(&self.path, self.original.clone()).unwrap();
        }
    }
    let f = Fixture::new();
    let version = f.version();
    let store =
        Store::initialize(&f.journal, "fixture-app", Some(&version), None, &control()).unwrap();
    // On Windows a readonly destination prevents atomic replacement after the
    // receipt is synced. Change only this fixture's file attribute, never ACLs.
    let original = fs::metadata(&version).unwrap().permissions();
    let restore = RestorePermissions {
        path: version.clone(),
        original: original.clone(),
    };
    let mut readonly = original;
    readonly.set_readonly(true);
    fs::set_permissions(&version, readonly).unwrap();
    let error = store
        .reserve(&control(), req("failed-publication"))
        .unwrap_err();
    let failure = error
        .downcast_ref::<ReservationFailure>()
        .expect("known candidate was lost after issuance");
    assert_eq!(failure.reservation.request_id, "failed-publication");
    assert_eq!(failure.reservation.info.overall_build_number, 1);
    let receipt: Reservation = serde_json::from_slice(&fs::read(f.receipt(1)).unwrap()).unwrap();
    assert_eq!(receipt, failure.reservation);
    assert_eq!(
        fs::read(f.journal.join("issued.log")).unwrap(),
        b"00000000000000000001\n"
    );
    assert_eq!(fs::read(&version).unwrap(), b"0\n");
    assert!(!f.journal.join(".lock").exists());
    drop(restore);
    // Restoring the fixture attribute cannot repair its uncertain publication.
    // Validation fails before selecting any reservation candidate on a new call.
    let retry = store
        .reserve(&control(), req("failed-publication"))
        .unwrap_err();
    assert!(retry.downcast_ref::<ReservationFailure>().is_none());
    assert!(store.status(&control()).is_err());
}

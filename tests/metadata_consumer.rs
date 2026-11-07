//! Qualification of call-site capture using two independently compiled consumers.
use std::{fs, process::Command};
#[test]
#[ignore = "nested compiler qualification; run the owning validation script with -ConsumerProof"]
fn metadata_is_captured_in_each_consumer_and_ignores_runtime_environment() {
    let source = tempfile::tempdir().unwrap();
    let target_parent =
        std::env::var_os("CARGO_TARGET_DIR").expect("explicit external Cargo target root required");
    let target = tempfile::tempdir_in(target_parent).unwrap();
    let dependency = serde_json::to_string(env!("CARGO_MANIFEST_DIR")).unwrap();
    for (name, version, number, commit) in [
        ("consumer_one", "0.8.0+20261107.41", "11", "a".repeat(40)),
        (
            "consumer_two",
            "1.0.0-snapshot+20261107.42",
            "22",
            "b".repeat(64),
        ),
    ] {
        let root = source.path().join(name);
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        let manifest = format!(
            "[package]\nname={name:?}\nversion=\"9.9.9\"\nedition=\"2024\"\n[dependencies]\nrust-versioning={{path={dependency}}}\n"
        );
        fs::write(root.join("Cargo.toml"), manifest).unwrap();
        fs::write(root.join("src/main.rs"),r#"fn main() {
            let i=rust_versioning::current_build!().expect("explicit compiled metadata");
            println!("{}|{}|{}|{}|{}",i.version,i.commit,i.build_time,i.overall_build_number,i.build_counter_id);
        }"#).unwrap();
        let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .arg("build")
            .arg("--offline")
            .arg("--manifest-path")
            .arg(root.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(target.path())
            .env("APP_VERSION", version)
            .env("APP_COMMIT", &commit)
            .env("APP_BUILD_TIME", "2026-11-07T12:00:00Z")
            .env("APP_BUILD_NUMBER", number)
            .env("APP_BUILD_COUNTER_ID", "c".repeat(32))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let executable = target
            .path()
            .join("debug")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let output = Command::new(executable)
            .env("APP_VERSION", "not-runtime-metadata")
            .env("APP_BUILD_NUMBER", "999999")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            format!(
                "{version}|{commit}|2026-11-07T12:00:00Z|{number}|{}",
                "c".repeat(32)
            )
        );
    }
}

//! Frozen outputs from the official Go implementation, not Rust-produced
//! expectations. No Go installation or build-tools feature is needed to run.
use anyhow::{Context, bail};
use rust_versioning::{Bump, Core, Info, Result, Version};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/core-go.json")).expect("valid Go-produced fixture")
}
fn string<'a>(input: &'a Value, name: &str) -> &'a str {
    input[name].as_str().expect("fixture string input")
}
fn evaluate(operation: &str, input: &Value) -> Result<Value> {
    Ok(match operation {
        "parse-core" => json!(string(input, "value").parse::<Core>()?.to_string()),
        "bump" => {
            let core: Core = string(input, "core").parse()?;
            let bump: Bump = string(input, "bump").parse()?;
            json!(core.bump(bump)?.to_string())
        }
        "parse-version" => json!(string(input, "value").parse::<Version>()?.to_string()),
        "version-tag" => json!(string(input, "value").parse::<Version>()?.tag()?),
        "parse-tag" => {
            let (version, legacy) = rust_versioning::parse_tag(string(input, "value"))?;
            json!({"version":version.to_string(), "legacy":legacy})
        }
        "next" => {
            let core: Core = string(input, "core").parse()?;
            let stamp = chrono::DateTime::parse_from_rfc3339(string(input, "time"))?;
            let pr = input["pr"].as_u64().context("fixture PR")?;
            let bump = string(input, "bump").parse()?;
            json!(rust_versioning::next(core, stamp, pr, bump)?.to_string())
        }
        "build-number" => json!(rust_versioning::parse_build_number(string(input, "value"))?),
        "resolve" => {
            let injected: Info = serde_json::from_value(input["injected"].clone())?;
            let embedded: Info = serde_json::from_value(input["embedded"].clone())?;
            serde_json::to_value(rust_versioning::resolve(injected, embedded)?)?
        }
        _ => bail!("unsupported golden operation"),
    })
}
fn check(operation: &str) {
    let fixture = fixture();
    let vectors = fixture["vectors"].as_array().expect("fixture vector array");
    let mut checked = 0;
    let mut failures = Vec::new();
    for case in vectors.iter().filter(|case| case["operation"] == operation) {
        checked += 1;
        let actual = evaluate(operation, &case["input"]);
        let expected = case["accepted"].as_bool().expect("fixture acceptance");
        match (expected, actual) {
            (true, Ok(output)) if output == case["output"] => (),
            (false, Err(_)) => (),
            (true, Ok(output)) => failures.push(format!(
                "{}: expected {}, got {}",
                case["name"], case["output"], output
            )),
            (true, Err(error)) => failures.push(format!(
                "{}: Go accepted {}, Rust rejected: {error:#}",
                case["name"], case["output"]
            )),
            (false, Ok(output)) => failures.push(format!(
                "{}: Go rejected, Rust accepted {}",
                case["name"], output
            )),
        }
    }
    assert!(
        checked > 0,
        "golden operation was not exercised: {operation}"
    );
    assert!(
        failures.is_empty(),
        "{operation}: {}/{} Go goldens disagree:\n{}",
        failures.len(),
        checked,
        failures.join("\n")
    );
}
#[test]
fn provenance_is_exact_and_public_safe() {
    let fixture = fixture();
    assert_eq!(fixture["schema"], 1);
    assert_eq!(fixture["vectors"].as_array().unwrap().len(), 253);
    assert_eq!(
        fixture["source_module"],
        "github.com/marcuoli/go-versioning"
    );
    assert_eq!(
        fixture["source_commit"],
        "4c3c478eb8271ef67c594655c3207334c85efde9"
    );
    assert_eq!(fixture["toolchain"], "go1.27.3");
    assert_eq!(fixture["platform"], "windows/amd64");
    let raw = include_str!("fixtures/core-go.json");
    for private_prefix in ["C:\\", "I:\\", "V:\\", "/Users/", "SynologyDrive"] {
        assert!(!raw.contains(private_prefix));
    }
}
#[test]
fn core_parse_goldens() {
    check("parse-core");
}
#[test]
fn bump_policy_and_overflow_goldens() {
    check("bump");
}
#[test]
fn version_parse_goldens() {
    check("parse-version");
}
#[test]
fn release_tag_creation_goldens() {
    check("version-tag");
}
#[test]
fn canonical_and_legacy_tag_parse_goldens() {
    check("parse-tag");
}
#[test]
fn sao_paulo_calendar_dst_and_range_goldens() {
    check("next");
}
#[test]
fn canonical_build_number_goldens() {
    check("build-number");
}
#[test]
fn metadata_injection_embedded_modules_and_counter_provenance_goldens() {
    check("resolve");
}

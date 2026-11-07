use crate::{Result, UNKNOWN_VERSION, Version};
use anyhow::{Context, ensure};
use chrono::DateTime;
use serde::{Deserialize, Serialize};

fn zero(number: &u64) -> bool {
    *number == 0
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Info {
    pub version: String,
    pub commit: String,
    pub build_time: String,
    #[serde(skip_serializing_if = "zero")]
    pub overall_build_number: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub build_counter_id: String,
}
fn canonical_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn valid_time(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() < 20 {
        return false;
    }
    for (i, c) in b.iter().take(19).enumerate() {
        let valid = match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            _ => c.is_ascii_digit(),
        };
        if !valid {
            return false;
        }
    }
    if &b[11..13] > b"23" || &b[14..16] > b"59" || &b[17..19] > b"59" {
        return false;
    }
    let mut i = 19;
    if b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1
        }
        if start == i {
            return false;
        }
    }
    let zone = &b[i..];
    let lexical = zone == b"Z"
        || (zone.len() == 6
            && matches!(zone[0], b'+' | b'-')
            && zone[1..3].iter().all(u8::is_ascii_digit)
            && zone[3] == b':'
            && zone[4..6].iter().all(u8::is_ascii_digit)
            && &zone[1..3] <= b"23"
            && &zone[4..6] <= b"59");
    lexical && DateTime::parse_from_rfc3339(value).is_ok()
}
impl Info {
    fn complete(&self) -> bool {
        !self.version.is_empty() && !self.commit.is_empty() && !self.build_time.is_empty()
    }
    pub fn validate(&self) -> Result<Self> {
        validate(self, false)
    }
    /// Build-script directives carrying the caller's complete identity. This
    /// method only formats validated data; it never allocates or reads a store.
    pub fn cargo_env(&self) -> Result<String> {
        let info = resolve(self.clone(), Self::default())?;
        Ok(format!(
            "cargo:rustc-env=APP_VERSION={}\ncargo:rustc-env=APP_COMMIT={}\ncargo:rustc-env=APP_BUILD_TIME={}\ncargo:rustc-env=APP_BUILD_NUMBER={}\ncargo:rustc-env=APP_BUILD_COUNTER_ID={}\n",
            info.version,
            info.commit,
            info.build_time,
            info.overall_build_number,
            info.build_counter_id
        ))
    }
    /// Resolve explicitly supplied build-time values. Never reads the process
    /// environment, clock, Git, dependency package versions or a counter store.
    pub fn from_values(
        version: &str,
        commit: &str,
        build_time: &str,
        number: &str,
        counter_id: &str,
    ) -> Result<Self> {
        resolve(
            Self {
                version: version.into(),
                commit: commit.into(),
                build_time: build_time.into(),
                overall_build_number: parse_build_number(number)?,
                build_counter_id: counter_id.into(),
            },
            Self::default(),
        )
    }
}
fn module_suffix(value: &str) -> bool {
    // Go's embedded-module recognizer is deliberately broader than SemVer:
    // prerelease zeroes and unbounded decimal cores mean "not an app identity".
    fn identifiers(value: &str) -> bool {
        value.split('.').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    }
    let (base, build) = value
        .split_once('+')
        .map_or((value, None), |(a, b)| (a, Some(b)));
    if build.is_some_and(|v| !identifiers(v)) {
        return false;
    }
    let (core, pre) = base
        .split_once('-')
        .map_or((base, None), |(a, b)| (a, Some(b)));
    if pre.is_some_and(|v| !identifiers(v)) {
        return false;
    }
    let parts: Vec<_> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|v| {
            !v.is_empty()
                && v.bytes().all(|b| b.is_ascii_digit())
                && (*v == "0" || !v.starts_with('0'))
        })
}
fn validate(input: &Info, embedded: bool) -> Result<Info> {
    let mut info = input.clone();
    if !info.version.is_empty() && info.version != UNKNOWN_VERSION {
        let value = if embedded {
            info.version.strip_prefix('v').unwrap_or(&info.version)
        } else {
            &info.version
        };
        match value.parse::<Version>() {
            Ok(version) => info.version = version.to_string(),
            Err(error) => {
                let module = embedded
                    && (info.version == "(devel)"
                        || info.version.strip_prefix('v').is_some_and(module_suffix));
                if module {
                    info.version.clear()
                } else {
                    return Err(error.context("invalid build version"));
                }
            }
        }
    }
    if !info.commit.is_empty() {
        ensure!(
            matches!(info.commit.len(), 40 | 64)
                && info.commit.bytes().all(|c| c.is_ascii_hexdigit()),
            "build commit must be a full 40- or 64-digit hexadecimal identity"
        );
        info.commit.make_ascii_lowercase();
    }
    if !info.build_time.is_empty() {
        ensure!(
            valid_time(&info.build_time),
            "build time must use valid RFC3339 syntax"
        );
    }
    if info.overall_build_number != 0 || !info.build_counter_id.is_empty() {
        ensure!(
            info.overall_build_number > 0
                && canonical_hex(&info.build_counter_id, 32)
                && info.complete(),
            "build counter requires a positive number, authority ID and complete version/commit/time"
        );
    }
    Ok(info)
}
pub fn resolve(injected: Info, embedded: Info) -> Result<Info> {
    let mut injected = validate(&injected, false)?;
    if injected.complete() {
        return Ok(injected);
    }
    let embedded = validate(&embedded, true)?;
    ensure!(
        injected.commit.is_empty()
            || embedded.commit.is_empty()
            || injected.commit == embedded.commit,
        "injected and embedded commits conflict"
    );
    if injected.version.is_empty() {
        injected.version = embedded.version.clone()
    }
    if injected.commit.is_empty() {
        injected.commit = embedded.commit.clone()
    }
    if injected.build_time.is_empty() {
        injected.build_time = embedded.build_time.clone()
    }
    if injected.version.is_empty() {
        injected.version = UNKNOWN_VERSION.to_owned()
    }
    if embedded.overall_build_number != 0 {
        ensure!(
            injected.version == embedded.version
                && injected.commit == embedded.commit
                && injected.build_time == embedded.build_time,
            "embedded counter conflicts with resolved build identity"
        );
        injected.overall_build_number = embedded.overall_build_number;
        injected.build_counter_id = embedded.build_counter_id;
    }
    Ok(injected)
}
pub fn parse_build_number(value: &str) -> Result<u64> {
    if value.is_empty() || value == "0" {
        return Ok(0);
    }
    let number = value
        .parse::<u64>()
        .context("build number must be unsigned decimal")?;
    ensure!(
        number.to_string() == value,
        "build number must be canonical unsigned decimal"
    );
    Ok(number)
}

/// Capture the consumer's explicit compile-time metadata, not this dependency's
/// Cargo coordinates. Expands at the application call site and returns Result.
#[macro_export]
macro_rules! current_build {
    () => {
        $crate::Info::from_values(
            option_env!("APP_VERSION").unwrap_or(""),
            option_env!("APP_COMMIT").unwrap_or(""),
            option_env!("APP_BUILD_TIME").unwrap_or(""),
            option_env!("APP_BUILD_NUMBER").unwrap_or(""),
            option_env!("APP_BUILD_COUNTER_ID").unwrap_or(""),
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    fn info() -> Info {
        Info {
            version: "1.2.3+20261107.42".into(),
            commit: "a".repeat(40),
            build_time: "2026-11-07T10:20:30Z".into(),
            ..Default::default()
        }
    }
    #[test]
    fn injection_precedence_and_unknown() {
        assert_eq!(
            resolve(Info::default(), Info::default()).unwrap().version,
            UNKNOWN_VERSION
        );
        let valid = info();
        assert_eq!(
            resolve(
                valid.clone(),
                Info {
                    version: "invalid".into(),
                    ..Default::default()
                }
            )
            .unwrap(),
            valid
        );
        assert_eq!(
            resolve(
                Info {
                    version: UNKNOWN_VERSION.into(),
                    ..Default::default()
                },
                info()
            )
            .unwrap()
            .version,
            UNKNOWN_VERSION
        );
        assert_eq!(
            resolve(
                Info::default(),
                Info {
                    version: "v1.2.3".into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .version,
            UNKNOWN_VERSION
        );
        assert_eq!(
            resolve(
                Info::default(),
                Info {
                    version: "v1.2.3+20261107.42".into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .version,
            "1.2.3+20261107.42"
        );
    }
    #[test]
    fn commits_and_timestamps_are_validated() {
        let mut valid = info();
        valid.commit = "A".repeat(64);
        assert_eq!(valid.validate().unwrap().commit, "a".repeat(64));
        for value in [
            "2026-02-30T00:00:00Z",
            "2026-11-07 10:20:30Z",
            "2026-11-07t10:20:30z",
            "2026-11-07T10:20:60Z",
            "2026-11-07T24:00:00Z",
            "2026-11-07T10:20:30+24:00",
            "秘密秘密秘密秘密秘密",
        ] {
            let bad = Info {
                build_time: value.into(),
                ..info()
            };
            assert!(bad.validate().is_err(), "{value}");
        }
        for value in [
            "2026-11-07T10:20:30.123456789123Z",
            "2026-11-07T10:20:30-03:00",
        ] {
            assert!(
                Info {
                    build_time: value.into(),
                    ..info()
                }
                .validate()
                .is_ok()
            );
        }
        assert!(
            Info {
                commit: "a".repeat(39),
                ..info()
            }
            .validate()
            .is_err()
        );
        assert!(
            resolve(
                Info {
                    commit: "b".repeat(40),
                    ..Default::default()
                },
                info()
            )
            .is_err()
        );
    }
    #[test]
    fn counter_provenance_and_rebinding() {
        let known = Info {
            overall_build_number: 16,
            build_counter_id: "a".repeat(32),
            ..info()
        };
        assert_eq!(resolve(Info::default(), known.clone()).unwrap(), known);
        assert!(
            resolve(
                Info {
                    version: "1.2.3+20261107.99".into(),
                    ..Default::default()
                },
                known
            )
            .is_err()
        );
        for bad in [
            Info {
                overall_build_number: 1,
                ..info()
            },
            Info {
                build_counter_id: "a".repeat(32),
                ..info()
            },
            Info {
                overall_build_number: 1,
                build_counter_id: "A".repeat(32),
                ..info()
            },
        ] {
            assert!(bad.validate().is_err());
        }
        assert!(
            Info {
                overall_build_number: 1,
                build_counter_id: "f".repeat(32),
                version: UNKNOWN_VERSION.into(),
                ..info()
            }
            .validate()
            .is_ok()
        );
    }
    #[test]
    fn build_number_canonicality_and_json() {
        assert_eq!(parse_build_number("").unwrap(), 0);
        assert_eq!(
            parse_build_number("18446744073709551615").unwrap(),
            u64::MAX
        );
        for v in ["01", "+1", " 1", "-1", "18446744073709551616"] {
            assert!(parse_build_number(v).is_err());
        }
        assert!(serde_json::from_str::<Info>(r#"{"version":"a","version":"b"}"#).is_err());
        assert!(serde_json::from_str::<Info>(r#"{"unknown":1}"#).is_err());
    }
}

use crate::Result;
use anyhow::{Context, bail, ensure};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Core {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

fn decimal(value: &str) -> Result<u64> {
    let number = value.parse::<u64>().context("invalid unsigned decimal")?;
    ensure!(number.to_string() == value, "noncanonical unsigned decimal");
    Ok(number)
}
impl FromStr for Core {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        let fields: Vec<_> = value.split('.').collect();
        ensure!(
            fields.len() == 3,
            "version core requires three numeric components"
        );
        Ok(Self {
            major: decimal(fields[0])?,
            minor: decimal(fields[1])?,
            patch: decimal(fields[2])?,
        })
    }
}
impl fmt::Display for Core {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bump {
    #[default]
    Inherit,
    Major,
    Minor,
    Patch,
}
impl FromStr for Bump {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        match value {
            "" | "inherit" => Ok(Self::Inherit),
            "major" => Ok(Self::Major),
            "minor" => Ok(Self::Minor),
            "patch" => Ok(Self::Patch),
            _ => bail!("invalid version bump"),
        }
    }
}
impl Core {
    pub fn bump(self, bump: Bump) -> Result<Self> {
        Ok(match bump {
            Bump::Inherit => self,
            Bump::Major => Self {
                major: self
                    .major
                    .checked_add(1)
                    .context("major version overflow")?,
                minor: 0,
                patch: 0,
            },
            Bump::Minor => Self {
                major: self.major,
                minor: self
                    .minor
                    .checked_add(1)
                    .context("minor version overflow")?,
                patch: 0,
            },
            Bump::Patch => Self {
                patch: self
                    .patch
                    .checked_add(1)
                    .context("patch version overflow")?,
                ..self
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    pub core: Core,
    pub date: NaiveDate,
    pub pr: u64,
    pub snapshot: bool,
}
impl FromStr for Version {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        let (core, date_pr) = value
            .split_once('+')
            .context("application version requires date/PR suffix")?;
        let (core, snapshot) = match core.strip_suffix("-snapshot") {
            Some(c) => (c, true),
            None => (core, false),
        };
        let core = core.parse()?;
        let (date, pr) = date_pr
            .split_once('.')
            .context("application version requires positive PR")?;
        ensure!(
            date.len() == 8 && date.bytes().all(|c| c.is_ascii_digit()),
            "application date must be YYYYMMDD"
        );
        let date = NaiveDate::parse_from_str(date, "%Y%m%d").context("invalid application date")?;
        ensure!(
            (1..=9999).contains(&date.year()),
            "application date out of range"
        );
        let pr = decimal(pr)?;
        ensure!(pr > 0, "application PR must be positive");
        Ok(Self {
            core,
            date,
            pr,
            snapshot,
        })
    }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}+{}.{}",
            self.core,
            if self.snapshot { "-snapshot" } else { "" },
            self.date.format("%Y%m%d"),
            self.pr
        )
    }
}
impl Version {
    pub fn tag(&self) -> Result<String> {
        ensure!(!self.snapshot, "snapshot versions cannot be release tags");
        ensure!(
            self.date.year() != 1 || self.date.ordinal() != 1,
            "application version date is missing"
        );
        self.to_string().parse::<Self>()?;
        Ok(format!("v{self}"))
    }
}
pub fn parse_tag(value: &str) -> Result<(Version, bool)> {
    let legacy = value.starts_with("build/");
    let suffix = if legacy {
        &value[6..]
    } else {
        value
            .strip_prefix('v')
            .context("application tag requires v or build/ prefix")?
    };
    let version: Version = suffix.parse()?;
    ensure!(
        !version.snapshot,
        "snapshot versions cannot be release tags"
    );
    Ok((version, legacy))
}
/// Select the committer's calendar day in Sao Paulo without constructing a
/// nonexistent local midnight on historical daylight-saving transition days.
pub fn next(
    previous: Core,
    commit_time: DateTime<FixedOffset>,
    pr: u64,
    bump: Bump,
) -> Result<Version> {
    ensure!(pr > 0, "PR must be positive");
    // Go's zero time is an absent commit timestamp, not a real release date.
    ensure!(
        commit_time.timestamp() != -62_135_596_800 || commit_time.timestamp_subsec_nanos() != 0,
        "commit time is missing"
    );
    let date = commit_time
        .with_timezone(&chrono_tz::America::Sao_Paulo)
        .date_naive();
    ensure!(
        (1..=9999).contains(&date.year()),
        "commit date out of range"
    );
    Ok(Version {
        core: previous.bump(bump)?,
        date,
        pr,
        snapshot: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cores_are_canonical_and_overflow_checked() {
        for value in [
            "",
            "1.2",
            "01.2.3",
            "+1.2.3",
            "1.2.3.4",
            "1.2.18446744073709551616",
            " 1.2.3",
        ] {
            assert!(value.parse::<Core>().is_err(), "{value}");
        }
        let core: Core = "1.2.3".parse().unwrap();
        assert_eq!(core.bump(Bump::Major).unwrap().to_string(), "2.0.0");
        assert_eq!(core.bump(Bump::Minor).unwrap().to_string(), "1.3.0");
        assert_eq!(core.bump(Bump::Patch).unwrap().to_string(), "1.2.4");
        assert!(
            Core {
                major: u64::MAX,
                ..core
            }
            .bump(Bump::Major)
            .is_err()
        );
        assert!(
            Core {
                minor: u64::MAX,
                ..core
            }
            .bump(Bump::Minor)
            .is_err()
        );
        assert!(
            Core {
                patch: u64::MAX,
                ..core
            }
            .bump(Bump::Patch)
            .is_err()
        );
    }
    #[test]
    fn releases_snapshots_and_legacy_tags() {
        for value in [
            "1.2.3+20260228.42",
            "1.2.3-snapshot+20240229.42",
            "0.0.0+00010101.1",
        ] {
            assert_eq!(value.parse::<Version>().unwrap().to_string(), value);
        }
        for value in [
            "0.0.0+unknown",
            "1.2.3+20260229.2",
            "1.2.3+00000101.1",
            "1.2.3+20261107.0",
            "1.2.3+20261107.01",
            "1.2.3+20261107.18446744073709551616",
            "1.2.3+20261107.1.extra",
            "v1.2.3+20261107.1",
        ] {
            assert!(value.parse::<Version>().is_err(), "{value}");
        }
        assert!(parse_tag("v1.2.3-snapshot+20261107.2").is_err());
        assert!(parse_tag("v1.2.3").is_err());
        assert!(parse_tag("build/1.2.3+20261107.2").unwrap().1);
        assert!(!parse_tag("v1.2.3+20261107.2").unwrap().1);
    }
    #[test]
    fn timezone_day_is_not_utc_or_fixed_offset() {
        let core = Core::default();
        let boundary = DateTime::parse_from_rfc3339("2026-11-07T01:00:00Z").unwrap();
        assert_eq!(
            next(core, boundary, 7, Bump::Inherit).unwrap().to_string(),
            "0.0.0+20261106.7"
        );
        let dst = DateTime::parse_from_rfc3339("2018-11-04T02:30:00Z").unwrap();
        assert_eq!(
            next(core, dst, 7, Bump::Inherit).unwrap().to_string(),
            "0.0.0+20181103.7"
        );
        assert!(next(core, boundary, 0, Bump::Inherit).is_err());
    }
}

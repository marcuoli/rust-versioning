//! Explicit, filesystem-backed build-attempt allocation compatible with go-versioning.
//!
//! This module never recovers uncertain writes or steals abandoned locks. A caller
//! must stop the build on any error and preserve the journal for investigation.
use crate::{Control, Info, Result};
use anyhow::{Context, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

const MAX_RECORD: usize = 16 * 1024;

#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
    application: String,
    id: String,
    opened_version: String,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub id: String,
    pub version: String,
    pub commit: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    pub application: String,
    pub request_id: String,
    pub info: Info,
}
/// A known reservation returned with an allocation/publication or unlock error.
/// It is diagnostic evidence, never permission to continue compilation. Preserve
/// the authority and retry the original request only after investigating the error.
#[derive(Debug)]
pub struct ReservationFailure {
    pub reservation: Reservation,
    pub error: anyhow::Error,
}
impl std::fmt::Display for ReservationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, formatter)
    }
}
impl std::error::Error for ReservationFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error.as_ref())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    pub number: u64,
    pub method: String,
    pub commit: String,
    pub command: String,
    pub evidence: String,
    pub checked_time: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub application: String,
    pub counter_id: String,
    pub last_number: u64,
    pub tracked_attempts: u64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub baseline: Option<Seed>,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub version_file: String,
    pub location_compliant: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    schema: u32,
    application: String,
    counter_id: String,
    created_time: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    baseline_sha256: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    version_file: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    journal_path: String,
    #[serde(skip_serializing_if = "is_false", default)]
    version_pending: bool,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    rebind_digest: String,
    #[serde(skip_serializing_if = "is_zero", default)]
    located_number: u64,
    #[serde(skip_serializing_if = "is_false", default)]
    had_version: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Baseline {
    seed: Seed,
    counter_id: String,
    prior_attempts: u64,
    applied_time: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct VersionOwner {
    application: String,
    counter_id: String,
    store_path: String,
    version_file: String,
    located_number: u64,
    had_version: bool,
}
fn is_false(v: &bool) -> bool {
    !v
}
fn is_zero(v: &u64) -> bool {
    *v == 0
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true)
}
fn identity(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c))
}
fn authority(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn path_string(p: &Path) -> Result<String> {
    Ok(p.to_str()
        .context("authority paths must be valid UTF-8")?
        .to_owned())
}
// Rust's Windows canonicalize uses the extended path prefix; Go persists ordinary
// host-native paths. Strip only that syntactic prefix, retaining the resolved path.
fn canonical(p: &Path) -> Result<PathBuf> {
    let path = fs::canonicalize(p)?;
    #[cfg(windows)]
    {
        let s = path_string(&path)?;
        if let Some(s) = s.strip_prefix(r"\\?\UNC\") {
            return Ok(PathBuf::from(format!(r"\\{s}")));
        }
        if let Some(s) = s.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(s));
        }
    }
    Ok(path)
}
fn inputs(path: &Path, app: &str) -> Result<()> {
    ensure!(
        path.is_absolute() && identity(app),
        "an absolute store path and stable application ID are required"
    );
    Ok(())
}
fn record_bytes<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    // Go encoding/json escapes these characters even in otherwise plain text.
    let mut json = serde_json::to_string(v)?
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    json.push('\n');
    ensure!(
        json.len() <= MAX_RECORD,
        "encoded counter record exceeds supported size"
    );
    Ok(json.into_bytes())
}
fn read_json<T: DeserializeOwned + Serialize>(path: &Path) -> Result<T> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= MAX_RECORD as u64,
        "counter record must be a bounded regular file"
    );
    let mut data = Vec::new();
    File::open(path)?
        .take((MAX_RECORD + 1) as u64)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() <= MAX_RECORD,
        "counter record exceeds supported size"
    );
    let value: T = serde_json::from_slice(&data).context("invalid counter record")?;
    let canonical = record_bytes(&value)?;
    let trimmed = |v: &[u8]| {
        let first = v
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .unwrap_or(v.len());
        let end = v
            .iter()
            .rposition(|b| !b.is_ascii_whitespace())
            .map_or(first, |i| i + 1);
        v[first..end].to_vec()
    };
    ensure!(
        trimmed(&data) == trimmed(&canonical),
        "counter record is not canonical JSON"
    );
    Ok(value)
}
fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}
fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    write_new(path, &record_bytes(v)?)
}
fn replace_bytes(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().context("publication parent required")?;
    let stage = parent.join(format!(".publish-{}", uuid::Uuid::new_v4().simple()));
    write_new(&stage, data)?;
    // Keep staged bytes on failure, just as the Go allocator does.
    fs::rename(&stage, path).context("publish synced counter state by atomic replacement")
}
fn replace_json<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    replace_bytes(path, &record_bytes(v)?)
}
fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn absent(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}
fn check_number_file(path: &Path, number: u64, optional: bool) -> Result<()> {
    if optional && absent(path)? {
        return Ok(());
    }
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink() && m.len() <= 21,
        "VERSION must be a bounded regular decimal-number file; preserve existing content"
    );
    ensure!(
        fs::read(path)? == format!("{number}\n").as_bytes(),
        "VERSION disagrees with authority history; preserve state for recovery"
    );
    Ok(())
}
fn create_number(path: &Path, number: u64) -> Result<()> {
    check_number_file(path, number, true)?;
    if absent(path)? {
        write_new(path, format!("{number}\n").as_bytes())?;
    }
    Ok(())
}
fn canonical_version(file: &Path) -> Result<PathBuf> {
    ensure!(
        file.is_absolute()
            && file.file_name().is_some_and(|n| n == "VERSION")
            && path_string(file)?.len() <= 4096,
        "VERSION must be an absolute authority-host path named VERSION at permanent main"
    );
    let parent = canonical(file.parent().context("VERSION parent required")?)?;
    ensure!(parent.is_dir(), "VERSION parent must be a directory");
    Ok(parent.join("VERSION"))
}
fn separate_location(store: &Path, file: &Path) -> Result<()> {
    let store = canonical(store.parent().context("store parent required")?)?
        .join(store.file_name().context("store name required")?);
    let root = file.parent().context("VERSION parent required")?;
    ensure!(
        !store.starts_with(root) && !root.starts_with(&store),
        "journals must be external to the permanent main VERSION root"
    );
    Ok(())
}
fn last_number(seed: u64, attempts: u64) -> Result<u64> {
    seed.checked_add(attempts)
        .context("build baseline plus attempts exceeds uint64")
}
impl Baseline {
    fn number(&self, index: u64) -> Result<u64> {
        if index <= self.prior_attempts {
            Ok(index)
        } else {
            last_number(self.seed.number, index)
        }
    }
}
impl Seed {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.method == "legacy" || self.method == "git-commits",
            "seed method must be legacy or git-commits"
        );
        let info = Info {
            commit: self.commit.clone(),
            build_time: self.checked_time.clone(),
            ..Default::default()
        }
        .validate()?;
        ensure!(
            !info.commit.is_empty()
                && !self.checked_time.is_empty()
                && self.checked_time.len() <= 64,
            "seed requires full commit and RFC3339 check time"
        );
        for text in [&self.command, &self.evidence] {
            ensure!(
                !text.trim().is_empty() && text.len() <= 4096 && !text.contains('\0'),
                "seed requires bounded command and investigation evidence"
            );
        }
        ensure!(
            self.method != "git-commits" || self.number > 0,
            "commit-count seed must be positive"
        );
        record_bytes(&Baseline {
            seed: self.clone(),
            counter_id: "0".repeat(32),
            prior_attempts: u64::MAX,
            applied_time: "2000-01-01T00:00:00.123456789Z".into(),
        })?;
        Ok(())
    }
}
fn read_header(root: &Path) -> Result<Header> {
    let h: Header = read_json(&root.join("counter.json"))?;
    ensure!(
        (1..=3).contains(&h.schema)
            && identity(&h.application)
            && authority(&h.counter_id)
            && !h.created_time.is_empty(),
        "invalid counter authority metadata"
    );
    Info {
        build_time: h.created_time.clone(),
        ..Default::default()
    }
    .validate()?;
    if h.schema == 3 {
        ensure!(
            h.journal_path == path_string(root)?,
            "authority journal path changed or was copied; resume only on its original host/path"
        );
        let file = Path::new(&h.version_file);
        ensure!(
            file.is_absolute()
                && file.file_name().is_some_and(|n| n == "VERSION")
                && h.version_file.len() <= 4096,
            "invalid authority-host VERSION path; cross-OS aliases require allocation on the designated host"
        );
    } else {
        ensure!(
            h.journal_path.is_empty()
                && h.version_file.is_empty()
                && !h.version_pending
                && !h.had_version
                && h.located_number == 0,
            "legacy schema cannot contain VERSION location state"
        );
    }
    ensure!(
        h.rebind_digest.is_empty() || (h.schema == 3 && h.version_pending),
        "invalid rebind intent"
    );
    let dir = fs::symlink_metadata(root.join("reservations"))?;
    ensure!(
        dir.is_dir() && !dir.file_type().is_symlink(),
        "counter reservations must be an actual directory"
    );
    Ok(h)
}
// Explicit release reports unlock failures; Drop is only panic-path cleanup.
struct Lock {
    path: PathBuf,
    held: bool,
}
impl Lock {
    fn release(mut self) -> Result<()> {
        self.held = false;
        fs::remove_dir(&self.path).context("release counter lock")
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        if self.held {
            let _ = fs::remove_dir(&self.path);
        }
    }
}
impl Store {
    pub fn initialize(
        path: &Path,
        application: &str,
        version_file: Option<&Path>,
        seed: Option<Seed>,
        control: &Control,
    ) -> Result<Self> {
        control.check()?;
        inputs(path, application)?;
        if let Some(seed) = &seed {
            seed.validate()?;
        }
        let file = version_file.map(canonical_version).transpose()?;
        let initial = seed.as_ref().map_or(0, |s| s.number);
        if let Some(file) = &file {
            separate_location(path, file)?;
            check_number_file(file, initial, true)?;
            ensure!(
                absent(&owner_path(file))?,
                "main VERSION already has ownership; no new authority may replace it"
            );
        }
        fs::create_dir(path).context("initialize new counter directory")?;
        let path = canonical(path)?;
        fs::create_dir(path.join("reservations"))?;
        write_new(&path.join("issued.log"), &[])?;
        let mut h = Header {
            schema: 2,
            application: application.into(),
            counter_id: uuid::Uuid::new_v4().simple().to_string(),
            created_time: now(),
            baseline_sha256: String::new(),
            version_file: String::new(),
            journal_path: String::new(),
            version_pending: false,
            rebind_digest: String::new(),
            located_number: 0,
            had_version: false,
        };
        if let Some(seed) = seed {
            let bytes = record_bytes(&Baseline {
                seed,
                counter_id: h.counter_id.clone(),
                prior_attempts: 0,
                applied_time: h.created_time.clone(),
            })?;
            h.baseline_sha256 = digest(&bytes);
            write_new(&path.join("baseline.json"), &bytes)?;
        }
        let store = Self {
            path,
            application: application.into(),
            id: h.counter_id.clone(),
            opened_version: String::new(),
        };
        if let Some(file) = file {
            h.schema = 3;
            h.version_file = path_string(&file)?;
            h.journal_path = path_string(&store.path)?;
            h.located_number = initial;
            store.claim_owner(&h, false)?;
            create_number(&file, initial)?;
        } else {
            write_new(
                &store.path.join("VERSION"),
                format!("{initial}\n").as_bytes(),
            )?;
        }
        // Last publication keeps partially initialized authorities unopenable.
        write_json(&store.path.join("counter.json"), &h)?;
        Self::open(&store.path, application)
    }
    pub fn open(path: &Path, application: &str) -> Result<Self> {
        inputs(path, application)?;
        let path = canonical(path)?;
        let h = read_header(&path)?;
        ensure!(
            h.application == application,
            "counter application identity does not match"
        );
        Ok(Self {
            path,
            application: application.into(),
            id: h.counter_id,
            opened_version: h.version_file,
        })
    }
    fn check(&self) -> Result<Header> {
        let h = read_header(&self.path)?;
        ensure!(
            h.counter_id == self.id && h.application == self.application,
            "counter authority changed; refusing to reset sequence"
        );
        Ok(h)
    }
    fn lock(&self, control: &Control) -> Result<Lock> {
        control.check()?;
        self.check()?;
        let path = self.path.join(".lock");
        let mut permission_retries = 0;
        loop {
            control.check()?;
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Lock { path, held: true }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                // Match the bounded Windows delete-pending retry, without ACL changes.
                Err(e)
                    if cfg!(windows) && e.raw_os_error() == Some(5) && permission_retries < 3 =>
                {
                    permission_retries += 1;
                }
                Err(e) => return Err(e).context("acquire counter lock"),
            }
            thread::sleep(Duration::from_millis(25).min(control.remaining()?));
        }
    }
    fn locked<T>(&self, control: &Control, action: impl FnOnce() -> Result<T>) -> Result<T> {
        let lock = self.lock(control)?;
        let result = action();
        let unlock = lock.release();
        match (result, unlock) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) => Err(error),
            (Ok(_), Err(error)) => Err(error),
            (Err(error), Err(unlock)) => {
                Err(error.context(format!("also failed to release counter lock: {unlock:#}")))
            }
        }
    }
    pub fn reserve(&self, control: &Control, req: Request) -> Result<Reservation> {
        ensure!(
            identity(&req.id),
            "a bounded nonempty build request ID is required"
        );
        let mut info = crate::resolve(
            Info {
                version: req.version,
                commit: req.commit,
                ..Default::default()
            },
            Info::default(),
        )?;
        ensure!(!info.commit.is_empty(), "a full source commit is required");
        let mut candidate = None;
        let result = self.locked(control, || {
            let header = self.check()?;
            // Check after acquiring the writer lock, even on request replay.
            ensure!(
                self.opened_version == header.version_file
                    || (self.opened_version.is_empty() && absent(&self.transfer_receipt(&header))?),
                "counter checkout changed since open; reopen and verify main"
            );
            let records = self.ledger(control, true)?;
            if let Some(record) = records.iter().find(|r| r.request_id == req.id) {
                ensure!(
                    record.info.version == info.version && record.info.commit == info.commit,
                    "build request ID already belongs to different source metadata"
                );
                candidate = Some(record.clone());
                return Ok(record.clone());
            }
            let h = read_header(&self.path)?;
            let b = self.read_baseline(&h)?;
            let last = last_number(b.seed.number, records.len() as u64)?;
            let number = last
                .checked_add(1)
                .context("build counter exhausted uint64")?;
            control.check()?;
            info.overall_build_number = number;
            info.build_counter_id = self.id.clone();
            info.build_time = now();
            let result = Reservation {
                application: self.application.clone(),
                request_id: req.id,
                info,
            };
            // Like Go Reserve, preserve the assigned candidate before the first
            // durable issuance attempt; success is still unknown after any error.
            candidate = Some(result.clone());
            self.issue(number)?;
            write_json(
                &self
                    .path
                    .join("reservations")
                    .join(format!("{number:020}.json")),
                &result,
            )?;
            if h.schema >= 2 {
                self.replace_version(number)?;
            }
            Ok(result)
        });
        match (result, candidate) {
            (Err(error), Some(reservation)) => {
                Err(ReservationFailure { reservation, error }.into())
            }
            (result, _) => result,
        }
    }
    pub fn status(&self, control: &Control) -> Result<Status> {
        self.locked(control, || {
            self.check()?;
            let records = self.ledger(control, true)?;
            let h = read_header(&self.path)?;
            let b = self.read_baseline(&h)?;
            Ok(self.make_status(
                last_number(b.seed.number, records.len() as u64)?,
                &b,
                records.len() as u64,
                &h.version_file,
            ))
        })
    }
    fn make_status(&self, last: u64, b: &Baseline, attempts: u64, file: &str) -> Status {
        Status {
            application: self.application.clone(),
            counter_id: self.id.clone(),
            last_number: last,
            tracked_attempts: attempts,
            baseline: (!b.seed.method.is_empty()).then(|| b.seed.clone()),
            version_file: file.into(),
            location_compliant: !file.is_empty(),
        }
    }
    fn read_baseline(&self, h: &Header) -> Result<Baseline> {
        let path = self.path.join("baseline.json");
        if h.baseline_sha256.is_empty() {
            ensure!(
                absent(&path)?,
                "unexpected baseline receipt; preserve incomplete migration for recovery"
            );
            return Ok(Baseline::default());
        }
        ensure!(
            h.schema == 2 || h.schema == 3,
            "legacy header cannot contain a baseline"
        );
        let b: Baseline = read_json(&path)?;
        ensure!(
            digest(&fs::read(&path)?) == h.baseline_sha256,
            "baseline receipt digest mismatch"
        );
        ensure!(
            b.counter_id == self.id && !b.applied_time.is_empty(),
            "baseline authority or time mismatch"
        );
        DateTime::parse_from_rfc3339(&b.applied_time)?;
        b.seed.validate()?;
        Ok(b)
    }
    fn ledger(&self, control: &Control, verify_version: bool) -> Result<Vec<Reservation>> {
        let h = read_header(&self.path)?;
        let b = self.read_baseline(&h)?;
        let mut entries =
            fs::read_dir(self.path.join("reservations"))?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        ensure!(
            b.prior_attempts <= entries.len() as u64,
            "baseline prefix exceeds preserved ledger"
        );
        ensure!(
            self.issued(control, &b)? == b.number(entries.len() as u64)?,
            "issued sequence and reservation ledger disagree; preserve state for recovery"
        );
        let mut records = Vec::with_capacity(entries.len());
        let mut requests = HashSet::new();
        for (index, entry) in entries.iter().enumerate() {
            control.check()?;
            let number = b.number(index as u64 + 1)?;
            ensure!(
                entry.file_name() == format!("{number:020}.json").as_str(),
                "counter ledger has an unexpected entry or sequence gap"
            );
            let r: Reservation = read_json(&entry.path())?;
            let validated = r.info.validate()?;
            ensure!(
                r.application == self.application
                    && r.info.build_counter_id == self.id
                    && r.info.overall_build_number == number
                    && identity(&r.request_id)
                    && requests.insert(r.request_id.clone())
                    && validated == r.info,
                "counter ledger identity, request or metadata mismatch"
            );
            records.push(r);
        }
        if verify_version && h.schema >= 2 {
            let last = last_number(b.seed.number, records.len() as u64)?;
            if h.schema == 3 {
                self.check_location_state(&h, last)?;
            } else {
                check_number_file(&self.path.join("VERSION"), last, false)?;
            }
        }
        Ok(records)
    }
    fn issue(&self, number: u64) -> Result<()> {
        let mut f = OpenOptions::new()
            .append(true)
            .open(self.path.join("issued.log"))?;
        f.write_all(format!("{number:020}\n").as_bytes())?;
        f.sync_all()?;
        Ok(())
    }
    fn issued(&self, control: &Control, b: &Baseline) -> Result<u64> {
        let path = self.path.join("issued.log");
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.is_file() && !meta.file_type().is_symlink(),
            "issued sequence must be a regular file"
        );
        let mut reader = BufReader::new(File::open(path)?);
        let mut index = 0_u64;
        let mut last = b.number(0)?;
        loop {
            control.check()?;
            // A row is exactly 21 bytes. Bound reads even if corruption has no LF.
            let mut row = Vec::with_capacity(22);
            let read = reader.by_ref().take(22).read_until(b'\n', &mut row)?;
            if read == 0 {
                return Ok(last);
            }
            ensure!(
                row.len() == 21 && row.last() == Some(&b'\n'),
                "issued sequence is incomplete or unreadable"
            );
            index = index
                .checked_add(1)
                .context("build counter exhausted uint64")?;
            last = b.number(index)?;
            ensure!(
                row == format!("{last:020}\n").as_bytes(),
                "issued sequence is not canonical and contiguous"
            );
        }
    }
    fn replace_version(&self, last: u64) -> Result<()> {
        let h = read_header(&self.path)?;
        let path = if h.schema == 3 {
            PathBuf::from(h.version_file)
        } else {
            self.path.join("VERSION")
        };
        replace_bytes(&path, format!("{last}\n").as_bytes())
    }
    pub fn migrate(&self, control: &Control, seed: Seed) -> Result<Status> {
        seed.validate()?;
        self.locked(control, || {
            self.check()?;
            let records = self.ledger(control, true)?;
            let mut h = read_header(&self.path)?;
            let prior = self.read_baseline(&h)?;
            let attempts = records.len() as u64;
            if !h.baseline_sha256.is_empty() {
                let mut comparable = seed.clone();
                comparable.checked_time = prior.seed.checked_time.clone();
                ensure!(
                    prior.seed == comparable,
                    "authority already has a different one-time baseline"
                );
                return Ok(self.make_status(
                    last_number(prior.seed.number, attempts)?,
                    &prior,
                    attempts,
                    &h.version_file,
                ));
            }
            let last = last_number(seed.number, attempts)?;
            if h.schema == 1 {
                check_number_file(&self.path.join("VERSION"), attempts, true)?;
            }
            control.check()?;
            let receipt = Baseline {
                seed,
                counter_id: self.id.clone(),
                prior_attempts: attempts,
                applied_time: now(),
            };
            let data = record_bytes(&receipt)?;
            if h.schema < 3 {
                h.schema = 2;
            }
            h.baseline_sha256 = digest(&data);
            // Publish intent before the dependent receipt/VERSION; interrupted steps
            // must block both old and new allocators rather than reuse numbers.
            replace_json(&self.path.join("counter.json"), &h)?;
            write_new(&self.path.join("baseline.json"), &data)?;
            self.replace_version(last)?;
            Ok(self.make_status(last, &receipt, attempts, &h.version_file))
        })
    }
    pub fn bound_version_file(&self) -> Result<Option<PathBuf>> {
        let h = self.check()?;
        Ok((h.schema == 3).then(|| PathBuf::from(h.version_file)))
    }
    fn owner(&self, h: &Header) -> Result<VersionOwner> {
        Ok(VersionOwner {
            application: self.application.clone(),
            counter_id: self.id.clone(),
            store_path: path_string(&self.path)?,
            version_file: h.version_file.clone(),
            located_number: h.located_number,
            had_version: h.had_version,
        })
    }
    fn check_owner(&self, h: &Header) -> Result<()> {
        let owner: VersionOwner = read_json(&owner_path(Path::new(&h.version_file)))?;
        ensure!(
            owner == self.owner(h)?,
            "main VERSION belongs to a different authority or journal location"
        );
        Ok(())
    }
    fn claim_owner(&self, h: &Header, resume: bool) -> Result<()> {
        let path = owner_path(Path::new(&h.version_file));
        if !absent(&path)? {
            ensure!(
                resume,
                "main VERSION is already claimed; preserve its authority"
            );
            return self.check_owner(h);
        }
        write_json(&path, &self.owner(h)?)
    }
    pub fn relocate_version(&self, control: &Control, file: &Path) -> Result<Status> {
        let file = canonical_version(file)?;
        separate_location(&self.path, &file)?;
        self.locked(control, || {
            let mut h = self.check()?;
            ensure!(h.rebind_digest.is_empty(), "checkout transfer pending");
            ensure!(
                h.schema != 3 || h.version_file == path_string(&file)?,
                "authority is bound to another main VERSION; alternate copies are forbidden"
            );
            let records = self.ledger(control, h.schema < 3 || !h.version_pending)?;
            let b = self.read_baseline(&h)?;
            let attempts = records.len() as u64;
            let last = last_number(b.seed.number, attempts)?;
            if h.schema == 3 && !h.version_pending {
                return Ok(self.make_status(last, &b, attempts, &h.version_file));
            }
            if h.schema < 3 {
                check_number_file(&self.path.join("VERSION"), last, h.schema == 1)?;
                check_number_file(&file, last, true)?;
                ensure!(
                    absent(&owner_path(&file))?,
                    "target VERSION ownership exists or is unreadable; refusing to claim"
                );
                h.had_version = !absent(&self.path.join("VERSION"))?;
                h.located_number = last;
                h.schema = 3;
                h.version_file = path_string(&file)?;
                h.journal_path = path_string(&self.path)?;
                h.version_pending = true;
                control.check()?;
                replace_json(&self.path.join("counter.json"), &h)?;
            } else {
                ensure!(
                    last == h.located_number,
                    "journal changed during pending VERSION relocation"
                );
            }
            // Once intent is durable, finish bounded writes even if cancelled.
            self.claim_owner(&h, true)?;
            create_number(&file, last)?;
            self.retire_version(&h)?;
            h.version_pending = false;
            replace_json(&self.path.join("counter.json"), &h)?;
            self.ledger(control, true)?;
            Ok(self.make_status(last, &b, attempts, &h.version_file))
        })
    }
    fn retire_version(&self, h: &Header) -> Result<()> {
        let old = self.path.join("VERSION");
        let retired = self.path.join("VERSION.retired");
        if !h.had_version {
            ensure!(
                absent(&old)? && absent(&retired)?,
                "unexpected legacy VERSION evidence"
            );
            return Ok(());
        }
        if absent(&old)? {
            return check_number_file(&retired, h.located_number, false);
        }
        check_number_file(&old, h.located_number, false)?;
        if absent(&retired)? {
            write_new(&retired, &fs::read(&old)?)?;
        }
        check_number_file(&retired, h.located_number, false)?;
        fs::remove_file(old)?;
        Ok(())
    }
    fn check_location_state(&self, h: &Header, last: u64) -> Result<()> {
        ensure!(
            !h.version_pending,
            "VERSION relocation is incomplete; retry counter-relocate with the same main root"
        );
        self.check_owner(h)?;
        check_number_file(Path::new(&h.version_file), last, false)?;
        ensure!(
            absent(&self.path.join("VERSION"))?,
            "legacy live VERSION remains in journal; preserve relocation evidence"
        );
        if h.had_version {
            check_number_file(&self.path.join("VERSION.retired"), h.located_number, false)?;
        }
        Ok(())
    }
    pub fn check_location(&self, control: &Control, expected: &Path) -> Result<Status> {
        let expected = canonical_version(expected)?;
        let status = self.status(control)?;
        ensure!(
            status.location_compliant,
            "legacy VERSION layout is not compliant; upgrade builders and run counter-relocate, without seeding or allocating"
        );
        ensure!(
            status.version_file == path_string(&expected)?,
            "VERSION is bound to a different main root; use the real --main-repo on the designated authority host, not a checkout copy"
        );
        Ok(status)
    }
}
fn owner_path(file: &Path) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(".authority.json");
    PathBuf::from(path)
}
mod rebind;

//! Explicit Git inspection and immutable application-tag allocation.
//! No operation discovers a repository from the current working directory,
//! fetches history, moves tags, or implicitly chooses a remote.
mod process;
mod remote;

use crate::{Bump, Control, Core, Info, Result, UNKNOWN_VERSION, Version};
use anyhow::{Context, bail, ensure};
use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
pub use remote::{TagFailure, TagResult};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Repository {
    path: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanOptions {
    pub commit: String,
    pub branch: String,
    pub initial_core: String,
    pub pr: u64,
    pub bump: Bump,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    pub version: String,
    pub tag: String,
    pub commit: String,
    pub previous_tag: String,
    pub branch: String,
    pub verification: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommitCountEvidence {
    pub commit: String,
    pub count: u64,
    pub command: String,
    pub checked_time: String,
}
#[derive(Clone, Debug)]
struct ApplicationTag {
    name: String,
    commit: String,
    version: Version,
    legacy: bool,
}
fn full_commit(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|c| c.is_ascii_hexdigit())
}
fn candidate(name: &str) -> bool {
    name.starts_with("build/") || (name.starts_with('v') && name.contains('+'))
}
fn predecessor<'a>(
    history: &[String],
    tags: &'a [ApplicationTag],
) -> Result<Option<&'a ApplicationTag>> {
    // Canonical tags win across the entire first-parent history. A nearer
    // legacy tag cannot override an earlier canonical application identity.
    for legacy in [false, true] {
        for commit in history {
            let mut found = tags
                .iter()
                .filter(|t| t.legacy == legacy && &t.commit == commit);
            if let Some(tag) = found.next() {
                ensure!(
                    found.next().is_none(),
                    "ambiguous application tags on first-parent history"
                );
                return Ok(Some(tag));
            }
        }
    }
    Ok(None)
}
impl Repository {
    /// Accepts an explicit absolute worktree root or bare repository. A directory
    /// merely contained within another repository cannot become a new authority.
    pub fn new(path: impl AsRef<Path>, control: &Control) -> Result<Self> {
        control.check()?;
        let path = path.as_ref();
        ensure!(
            path.is_absolute(),
            "an explicit absolute repository root is required"
        );
        let absolute = fs::canonicalize(path).context("repository path is unavailable")?;
        let result = Self {
            path: absolute.clone(),
        };
        let bare = result.run(
            control,
            "repository validation",
            &["rev-parse", "--is-bare-repository"],
        )?;
        let root = result.run(
            control,
            "repository validation",
            &[
                "rev-parse",
                if bare == "true" {
                    "--absolute-git-dir"
                } else {
                    "--show-toplevel"
                },
            ],
        )?;
        ensure!(
            fs::canonicalize(root).context("repository root is unavailable")? == absolute,
            "path must identify the repository root"
        );
        Ok(result)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn complete(&self, control: &Control) -> Result<()> {
        ensure!(
            std::env::var_os("GIT_GRAFT_FILE").is_none_or(|s| s.is_empty()),
            "inherited Git graft configuration is not supported"
        );
        let common = self.run(
            control,
            "graft history validation",
            &["rev-parse", "--git-common-dir"],
        )?;
        let mut common = PathBuf::from(common);
        if !common.is_absolute() {
            common = self.path.join(common);
        }
        match fs::read_to_string(common.join("info").join("grafts")) {
            Ok(grafts) => ensure!(
                !grafts.lines().any(|l| {
                    let l = l.trim();
                    !l.is_empty() && !l.starts_with('#')
                }),
                "active Git grafts are incompatible with complete history"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => bail!("Git graft history validation failed"),
        }
        ensure!(
            self.run(
                control,
                "history validation",
                &["rev-parse", "--is-shallow-repository"]
            )? == "false",
            "complete first-parent history is required; shallow repository rejected"
        );
        Ok(())
    }
    fn commit_time(&self, control: &Control, commit: &str) -> Result<DateTime<FixedOffset>> {
        let stamp = self.run(
            control,
            "commit time",
            &["show", "-s", "--format=%cI", commit, "--"],
        )?;
        DateTime::parse_from_rfc3339(&stamp).context("invalid Git committer time")
    }
    fn tags(&self, control: &Control) -> Result<Vec<ApplicationTag>> {
        let names = self.run(
            control,
            "tag inventory",
            &["for-each-ref", "--format=%(refname:strip=2)", "refs/tags/"],
        )?;
        names
            .lines()
            .filter(|name| candidate(name))
            .map(|name| {
                let (version, legacy) =
                    crate::parse_tag(name).context("malformed application tag in repository")?;
                let commit = self.run(
                    control,
                    "tag commit validation",
                    &[
                        "rev-parse",
                        "--verify",
                        &format!("refs/tags/{name}^{{commit}}"),
                    ],
                )?;
                Ok(ApplicationTag {
                    name: name.into(),
                    commit,
                    version,
                    legacy,
                })
            })
            .collect()
    }
    fn history(&self, control: &Control, commit: &str) -> Result<Vec<String>> {
        let result = self.run(
            control,
            "first-parent history",
            &["rev-list", "--first-parent", commit, "--"],
        )?;
        ensure!(!result.is_empty(), "first-parent history is unavailable");
        Ok(result.lines().map(str::to_owned).collect())
    }
    fn branch_commit(&self, control: &Control, branch: &str) -> Result<String> {
        ensure!(
            !branch.is_empty() && !branch.starts_with('-') && !branch.contains(['\0', '\r', '\n']),
            "valid target branch is required"
        );
        let reference = if branch.starts_with("refs/") {
            branch.to_owned()
        } else {
            format!("refs/heads/{branch}")
        };
        ensure!(
            reference.starts_with("refs/heads/") || reference.starts_with("refs/remotes/"),
            "target must name a branch"
        );
        self.run(
            control,
            "branch name validation",
            &["check-ref-format", &reference],
        )?;
        self.run(
            control,
            "target branch resolution",
            &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
        )
    }
    /// All source-derived identities are snapshots, even exactly at a release tag.
    pub fn inspect(&self, control: &Control) -> Result<Info> {
        self.complete(control)?;
        let commit = self.run(
            control,
            "HEAD inspection",
            &["rev-parse", "--verify", "HEAD^{commit}"],
        )?;
        let stamp = self.commit_time(control, &commit)?;
        let tags = self.tags(control)?;
        let history = self.history(control, &commit)?;
        let version = if let Some(previous) = predecessor(&history, &tags)? {
            let mut v = previous.version.clone();
            v.snapshot = true;
            v.to_string()
        } else {
            UNKNOWN_VERSION.to_owned()
        };
        Ok(Info {
            version,
            commit,
            build_time: stamp.to_rfc3339_opts(SecondsFormat::Secs, true),
            overall_build_number: 0,
            build_counter_id: String::new(),
        })
    }
    /// Proposes an allocation without writing refs. Full commit identity, a
    /// designated branch and a positive merged PR are always caller supplied.
    pub fn next(&self, control: &Control, options: &PlanOptions) -> Result<Plan> {
        let o = options;
        ensure!(
            full_commit(&o.commit),
            "target commit must be a full hexadecimal identity"
        );
        if !o.initial_core.is_empty() {
            o.initial_core
                .parse::<Core>()
                .context("explicit initial core must be valid")?;
        }
        ensure!(o.pr > 0, "PR must be positive");
        self.complete(control)?;
        let target = self.run(
            control,
            "target commit resolution",
            &["rev-parse", "--verify", &format!("{}^{{commit}}", o.commit)],
        )?;
        ensure!(
            target == o.commit.to_ascii_lowercase(),
            "target identity does not identify that commit exactly"
        );
        let tip = self.branch_commit(control, &o.branch)?;
        ensure!(
            self.history(control, &tip)?.contains(&target),
            "target commit is not on the branch first-parent history"
        );
        let history = self.history(control, &target)?;
        let tags = self.tags(control)?;
        let previous = predecessor(&history[1..], &tags)?;
        let core = if let Some(previous) = previous {
            ensure!(
                o.initial_core.is_empty(),
                "initial core is only valid without a predecessor"
            );
            previous.version.core
        } else {
            ensure!(
                o.bump == Bump::Inherit,
                "initial allocation cannot also bump a version"
            );
            o.initial_core
                .parse::<Core>()
                .context("initial core is required and must be valid without a predecessor")?
        };
        let v = crate::next(core, self.commit_time(control, &target)?, o.pr, o.bump)?;
        let name = v.tag()?;
        let current: Vec<_> = tags.iter().filter(|t| t.commit == target).collect();
        ensure!(current.len() <= 1, "target has ambiguous application tags");
        ensure!(
            current.iter().all(|t| t.name == name),
            "target already has a different application tag"
        );
        ensure!(
            tags.iter().all(|t| t.name != name || t.commit == target),
            "expected application tag belongs to another commit"
        );
        Ok(Plan {
            version: v.to_string(),
            tag: name,
            commit: target,
            previous_tag: previous.map_or_else(String::new, |p| p.name.clone()),
            branch: o.branch.clone(),
            verification: "local-only: complete first-parent history; remote not verified".into(),
        })
    }
    /// Returns Git's primary worktree only if it is on the designated branch.
    /// This does not prove mount permanence, ownership, or remote project identity.
    pub fn primary_main(&self, control: &Control, branch: &str) -> Result<PathBuf> {
        ensure!(!branch.is_empty(), "main branch is required");
        self.run(
            control,
            "main branch validation",
            &["check-ref-format", &format!("refs/heads/{branch}")],
        )?;
        let output = self.run(
            control,
            "primary main checkout",
            &["worktree", "list", "--porcelain", "-z"],
        )?;
        let first = output.split("\0\0").next().unwrap_or_default();
        let mut root = None;
        let mut on_branch = false;
        for line in first.split('\0') {
            if let Some(path) = line.strip_prefix("worktree ") {
                root = Some(path);
            }
            if line == format!("branch refs/heads/{branch}") {
                on_branch = true;
            }
            ensure!(
                line != "bare",
                "main VERSION requires a primary worktree, not a bare repository"
            );
        }
        ensure!(
            on_branch,
            "primary permanent checkout must be on the designated main branch"
        );
        fs::canonicalize(root.context("primary worktree is unavailable")?)
            .context("primary worktree is unavailable")
    }
    /// Checks policy only; never edits ignores, untracks a file, or migrates state.
    pub fn check_counter_files(&self, control: &Control) -> Result<()> {
        ensure!(
            self.run(
                control,
                "VERSION tracking validation",
                &[
                    "ls-files",
                    "-z",
                    "--",
                    ":(top,icase,literal)VERSION",
                    ":(top,icase,literal)VERSION.authority.json"
                ]
            )?
            .is_empty(),
            "main VERSION/ownership is tracked; a reviewed migration is required"
        );
        for name in ["VERSION", "VERSION.authority.json"] {
            self.run(control, "VERSION ignore validation", &["check-ignore", "--quiet", "--no-index", "--", name]).context("main VERSION and VERSION.authority.json must both be Git-ignored through reviewed project rules")?;
        }
        Ok(())
    }
    /// One-time continuity evidence, never an automatic build allocation. Counts
    /// unique reachable commits including merged side history, excluding other refs.
    pub fn commit_count(&self, control: &Control, branch: &str) -> Result<CommitCountEvidence> {
        self.complete(control)?;
        ensure!(
            !branch.is_empty(),
            "canonical integration branch is required"
        );
        let reference = format!("refs/heads/{branch}");
        self.run(
            control,
            "integration branch validation",
            &["check-ref-format", &reference],
        )?;
        let head = self.run(
            control,
            "seed HEAD",
            &["rev-parse", "--verify", "HEAD^{commit}"],
        )?;
        let resolve_branch = || {
            self.run(
                control,
                "seed branch",
                &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
            )
        };
        ensure!(
            full_commit(&head) && head == resolve_branch()?,
            "seed HEAD must match the designated canonical integration branch"
        );
        let text = self.run(
            control,
            "reachable commit count",
            &["rev-list", "--count", &head, "--"],
        )?;
        let count = text
            .parse::<u64>()
            .context("invalid reachable commit count")?;
        ensure!(
            count > 0 && count.to_string() == text,
            "invalid reachable commit count"
        );
        ensure!(
            self.run(
                control,
                "seed HEAD verification",
                &["rev-parse", "--verify", "HEAD^{commit}"]
            )? == head
                && resolve_branch()? == head,
            "integration HEAD changed while collecting seed evidence"
        );
        Ok(CommitCountEvidence {
            command: format!("git rev-list --count {head} --"),
            commit: head,
            count,
            checked_time: Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true),
        })
    }
    /// Verifies an existing allocation and clean HEAD. Trusted merged-PR and
    /// remote tag verification remain the release caller's responsibility.
    pub fn verify_release(
        &self,
        control: &Control,
        version: &str,
        options: &PlanOptions,
    ) -> Result<()> {
        let plan = self.next(control, options)?;
        ensure!(
            plan.version == version,
            "release version disagrees with allocation policy"
        );
        let head = self.run(
            control,
            "release HEAD verification",
            &["rev-parse", "--verify", "HEAD^{commit}"],
        )?;
        ensure!(
            head == plan.commit,
            "release must build the selected commit at HEAD"
        );
        ensure!(
            self.tags(control)?
                .iter()
                .any(|t| t.name == plan.tag && t.commit == head),
            "release requires its existing immutable application tag"
        );
        ensure!(
            self.run(
                control,
                "release worktree verification",
                &["status", "--porcelain=v1", "--untracked-files=normal"]
            )?
            .is_empty(),
            "release requires a clean source worktree"
        );
        Ok(())
    }
}

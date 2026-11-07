use super::*;
use std::{collections::HashMap, fmt};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagResult {
    pub plan: Plan,
    pub local: bool,
    pub remote: bool,
    pub created: bool,
}
/// A failed publication carries verified state. In particular, a failed push
/// leaves the immutable local tag in place for an explicit idempotent retry.
#[derive(Debug)]
pub struct TagFailure {
    pub result: TagResult,
    pub error: anyhow::Error,
}
impl fmt::Display for TagFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}
impl std::error::Error for TagFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error.as_ref())
    }
}
fn validate_remote_tags(
    plan: &Plan,
    local: &[ApplicationTag],
    remote: &[ApplicationTag],
) -> Result<bool> {
    let locals: HashMap<_, _> = local
        .iter()
        .map(|t| (t.name.as_str(), t.commit.as_str()))
        .collect();
    let mut predecessor_present = plan.previous_tag.is_empty();
    let mut expected = false;
    let mut target_count = 0;
    for tag in remote {
        if tag.commit == plan.commit {
            target_count += 1;
            ensure!(
                tag.name == plan.tag,
                "remote target has a different application tag"
            );
        }
        if tag.name == plan.tag {
            ensure!(
                tag.commit == plan.commit,
                "remote expected tag belongs to another commit"
            );
            expected = true;
        }
        ensure!(
            locals.get(tag.name.as_str()) == Some(&tag.commit.as_str()),
            "remote application tags must exist locally with matching commits"
        );
        if tag.name == plan.previous_tag
            && locals.get(tag.name.as_str()) == Some(&tag.commit.as_str())
        {
            predecessor_present = true;
        }
    }
    ensure!(
        target_count <= 1,
        "remote target has ambiguous application tags"
    );
    ensure!(
        predecessor_present,
        "predecessor application tag is absent from remote"
    );
    Ok(expected)
}
impl Repository {
    fn validate_remote(&self, control: &Control, remote: &str) -> Result<()> {
        ensure!(
            !remote.is_empty()
                && remote.as_bytes()[0].is_ascii_alphanumeric()
                && remote
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
                && !remote.contains(".."),
            "remote must be a configured name"
        );
        let names = self.run(control, "remote inventory", &["remote"])?;
        ensure!(
            names.lines().any(|n| n == remote),
            "remote name is not configured"
        );
        let fetch = self.run(
            control,
            "remote fetch destination",
            &["remote", "get-url", "--all", remote],
        )?;
        let push = self.run(
            control,
            "remote push destination",
            &["remote", "get-url", "--push", "--all", remote],
        )?;
        ensure!(
            !fetch.is_empty() && fetch == push && !fetch.contains(['\r', '\n']),
            "remote requires one matching fetch and push destination"
        );
        Ok(())
    }
    fn remote_tags(&self, control: &Control, remote: &str) -> Result<Vec<ApplicationTag>> {
        let output = self.run(
            control,
            "remote tag inventory",
            &["ls-remote", "--tags", remote],
        )?;
        let mut refs = HashMap::new();
        let mut peeled = HashMap::new();
        for line in output.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            ensure!(
                fields.len() == 2 && full_commit(fields[0]) && fields[1].starts_with("refs/tags/"),
                "invalid remote tag inventory"
            );
            // Remove the inventory namespace once: a legal unrelated tag can
            // itself start with refs/tags/ and must retain that part of its name.
            let name = fields[1]
                .strip_prefix("refs/tags/")
                .context("invalid remote tag inventory")?;
            if let Some(name) = name.strip_suffix("^{}") {
                peeled.insert(name, fields[0]);
            } else {
                refs.insert(name, fields[0]);
            }
        }
        refs.into_iter()
            .filter(|(name, _)| candidate(name))
            .map(|(name, identity)| {
                let (version, legacy) =
                    crate::parse_tag(name).context("malformed remote application tag")?;
                Ok(ApplicationTag {
                    name: name.into(),
                    commit: peeled.get(name).copied().unwrap_or(identity).into(),
                    version,
                    legacy,
                })
            })
            .collect()
    }
    /// Creates a lightweight immutable tag and optionally pushes that exact ref.
    /// All remote application history is validated before local tag creation.
    pub fn tag(
        &self,
        control: &Control,
        options: &PlanOptions,
        remote: &str,
    ) -> std::result::Result<TagResult, Box<TagFailure>> {
        let mut result = TagResult::default();
        if let Err(error) = self.tag_inner(control, options, remote, &mut result) {
            return Err(Box::new(TagFailure { result, error }));
        }
        Ok(result)
    }
    fn tag_inner(
        &self,
        control: &Control,
        options: &PlanOptions,
        remote: &str,
        result: &mut TagResult,
    ) -> Result<()> {
        result.plan = self.next(control, options)?;
        let plan = &result.plan;
        let local = self.tags(control)?;
        result.local = local
            .iter()
            .any(|t| t.name == plan.tag && t.commit == plan.commit);
        if !remote.is_empty() {
            self.validate_remote(control, remote)?;
            result.remote =
                validate_remote_tags(plan, &local, &self.remote_tags(control, remote)?)?;
        }
        if !result.local {
            match self.run(
                control,
                "local tag creation",
                &[
                    "-c",
                    "tag.gpgSign=false",
                    "tag",
                    "--",
                    &plan.tag,
                    &plan.commit,
                ],
            ) {
                Ok(_) => {
                    result.local = true;
                    result.created = true;
                }
                Err(error) => {
                    // Accept a racing creator only after revalidating every local
                    // history and identity constraint, never by moving a tag.
                    if self.next(control, options).is_ok() {
                        result.local = self
                            .tags(control)?
                            .iter()
                            .any(|t| t.name == plan.tag && t.commit == plan.commit);
                    }
                    if !result.local {
                        return Err(error);
                    }
                }
            }
        }
        if remote.is_empty() || result.remote {
            return Ok(());
        }
        let reference = format!("refs/tags/{}", plan.tag);
        let push = self.run(
            control,
            "tag push",
            &[
                "-c",
                &format!("remote.{remote}.mirror=false"),
                "push",
                "--porcelain",
                "--no-follow-tags",
                "--recurse-submodules=no",
                remote,
                &format!("{reference}:{reference}"),
            ],
        );
        // A server can accept the tag before transport fails. Preserve both the
        // transport error and observed remote state rather than deleting a tag.
        let verify = self.remote_tags(control, remote);
        if let Ok(tags) = &verify {
            result.remote = tags
                .iter()
                .any(|t| t.name == plan.tag && t.commit == plan.commit);
        }
        push?;
        verify?;
        ensure!(result.remote, "pushed tag could not be verified remotely");
        Ok(())
    }
}

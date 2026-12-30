use super::*;
use crate::gitversion::Repository;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Transfer {
    from: VersionOwner,
    to: VersionOwner,
    head: String,
    number: u64,
    branch: String,
}

impl Store {
    /// Rebind a quiescent schema-3 journal. Keep the old files as evidence.
    pub fn rebind_checkout(
        &self,
        control: &Control,
        old: &Path,
        new: &Path,
        branch: &str,
        expected: (&str, u64, &str),
    ) -> Result<Status> {
        let (id, number, head) = expected;
        ensure!(self.id == id, "unexpected counter identity");
        self.locked(control, || {
            let verify = |root: &Path| -> Result<PathBuf> {
                let repo = Repository::new(root, control)?;
                ensure!(
                    repo.primary_main(control, branch)? == fs::canonicalize(root)?,
                    "primary checkout required"
                );
                repo.check_counter_files(control)?;
                ensure!(
                    repo.inspect(control)?.commit == head,
                    "unexpected checkout commit"
                );
                let file = canonical_version(&root.join("VERSION"))?;
                separate_location(&self.path, &file)?;
                Ok(file)
            };
            let from = verify(old)?;
            let to = verify(new)?;
            ensure!(from != to, "distinct checkouts required");
            let mut h = self.check()?;
            ensure!(
                h.schema == 3 && !h.version_pending,
                "completed schema 3 binding required"
            );
            let attempts = self.ledger(control, true)?.len() as u64;
            let baseline = self.read_baseline(&h)?;
            ensure!(
                last_number(baseline.seed.number, attempts)? == number,
                "unexpected high water mark"
            );
            let committed = h.version_file == path_string(&to)?;
            ensure!(
                committed || h.version_file == path_string(&from)?,
                "unrelated source binding"
            );
            h.version_file = path_string(&from)?;
            self.check_owner(&h)?;
            check_number_file(&from, number, false)?;
            let source = self.owner(&h)?;
            h.version_file = path_string(&to)?;
            let transfer = Transfer {
                from: source,
                to: self.owner(&h)?,
                number,
                head: head.into(),
                branch: branch.into(),
            };
            // Bind retries to one destination and the original request. Never
            // adopt an occupied target just because its number happens to match.
            let receipt = self
                .path
                .join(format!("rebind-{}.json", digest(h.version_file.as_bytes())));
            if absent(&receipt)? {
                ensure!(
                    !committed && absent(&to)? && absent(&owner_path(&to))?,
                    "destination already claimed"
                );
                write_json(&receipt, &transfer)?;
            } else {
                ensure!(
                    read_json::<Transfer>(&receipt)? == transfer,
                    "rebind intent mismatch"
                );
            }
            if !committed {
                let resume = !absent(&owner_path(&to))?;
                ensure!(resume || absent(&to)?, "unowned destination VERSION");
                self.claim_owner(&h, resume)?;
                create_number(&to, number)?;
                self.check_location_state(&h, number)?;
                // Only this atomic replacement changes the authoritative path.
                control.check()?;
                replace_json(&self.path.join("counter.json"), &h)?;
                self.ledger(control, true)?;
            }
            Ok(self.make_status(number, &baseline, attempts, &h.version_file))
        })
    }
}

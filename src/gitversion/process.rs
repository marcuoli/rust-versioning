use super::*;
use std::{
    env,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;

/// Spool output to a file rather than a pipe: Git helpers can inherit stdout
/// after Git exits, which would otherwise make pipe draining outlive cancellation.
/// The caller scopes its OS temporary directory before invoking build tooling.
struct OutputFile {
    file: File,
    path: PathBuf,
}
impl OutputFile {
    fn new() -> Result<Self> {
        let path =
            env::temp_dir().join(format!("rust-versioning-git-{}.out", uuid::Uuid::new_v4()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .context("Git output staging failed")?;
        Ok(Self { file, path })
    }
}
impl Drop for OutputFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
fn isolated_command(path: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for (key, _) in env::vars_os() {
        let upper = key.to_string_lossy().to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "GIT_DIR"
                | "GIT_WORK_TREE"
                | "GIT_INDEX_FILE"
                | "GIT_COMMON_DIR"
                | "GIT_OBJECT_DIRECTORY"
                | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
                | "GIT_NAMESPACE"
                | "GIT_SHALLOW_FILE"
                | "GIT_GRAFT_FILE"
                | "GIT_REPLACE_REF_BASE"
                | "GIT_CONFIG"
                | "GIT_CONFIG_PARAMETERS"
                | "GIT_CONFIG_COUNT"
                | "GIT_PREFIX"
                | "GIT_INTERNAL_SUPER_PREFIX"
                | "GIT_QUARANTINE_PATH"
                | "GIT_NO_REPLACE_OBJECTS"
                | "GIT_TERMINAL_PROMPT"
                | "GIT_NO_LAZY_FETCH"
        ) || upper.starts_with("GIT_CONFIG_KEY_")
            || upper.starts_with("GIT_CONFIG_VALUE_")
        {
            cmd.env_remove(key);
        }
    }
    cmd.env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env(
            "GIT_GRAFT_FILE",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        );
    cmd
}
impl Repository {
    pub(super) fn run(&self, control: &Control, operation: &str, args: &[&str]) -> Result<String> {
        control.check()?;
        let mut output = OutputFile::new()?;
        let mut command = isolated_command(&self.path);
        command.args(args).stdout(Stdio::from(
            output
                .file
                .try_clone()
                .context("Git output staging failed")?,
        ));
        let mut child = command
            .spawn()
            .with_context(|| format!("git {operation} failed"))?;
        let started = Instant::now();
        let status = loop {
            // Cancellation takes priority over a coincident process exit.
            if let Err(e) = control.check() {
                let _ = child.kill();
                child
                    .wait()
                    .with_context(|| format!("git {operation} process reaping failed"))?;
                return Err(e.context(format!("git {operation}")));
            }
            if started.elapsed() >= COMMAND_TIMEOUT {
                let _ = child.kill();
                child
                    .wait()
                    .with_context(|| format!("git {operation} process reaping failed"))?;
                bail!("git {operation}: command deadline exceeded");
            }
            if output.file.metadata().is_ok_and(|m| m.len() > MAX_OUTPUT) {
                let _ = child.kill();
                child
                    .wait()
                    .with_context(|| format!("git {operation} process reaping failed"))?;
                bail!("git {operation}: output limit exceeded");
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("git {operation} process wait failed");
                }
            }
        };
        ensure!(status.success(), "git {operation} failed");
        ensure!(
            output
                .file
                .metadata()
                .context("Git output unavailable")?
                .len()
                <= MAX_OUTPUT,
            "git {operation}: output limit exceeded"
        );
        output
            .file
            .seek(SeekFrom::Start(0))
            .context("Git output unavailable")?;
        let mut bytes = Vec::new();
        // A descendant may still write its inherited handle; bound reads as well
        // as the metadata check so such a writer cannot exhaust caller memory.
        (&mut output.file)
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .context("Git output unavailable")?;
        ensure!(
            bytes.len() as u64 <= MAX_OUTPUT,
            "git {operation}: output limit exceeded"
        );
        let value = String::from_utf8(bytes).context("Git returned non-UTF-8 output")?;
        Ok(value.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, process::Command, time::Instant};

    #[test]
    fn pipe_helper() {
        let Some(mode) = env::var_os("RUST_VERSIONING_PIPE_HELPER") else {
            return;
        };
        let marker = PathBuf::from(env::var_os("RUST_VERSIONING_PIPE_MARKER").unwrap());
        if mode == "child" {
            thread::sleep(Duration::from_secs(2));
            fs::write(marker.with_extension("child-done"), "done").unwrap();
            return;
        }
        let mut child = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "gitversion::process::tests::pipe_helper",
                "--nocapture",
            ])
            .env("RUST_VERSIONING_PIPE_HELPER", "child")
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        fs::write(marker.with_extension("started"), "started").unwrap();
        assert!(child.wait().unwrap().success());
        fs::write(marker.with_extension("parent-done"), "done").unwrap();
    }
    fn wait_marker(path: &Path, timeout: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if path.exists() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }
    fn quote(path: &Path) -> String {
        format!(
            "'{}'",
            path.to_string_lossy()
                .replace('\\', "/")
                .replace('\'', "'\"'\"'")
        )
    }
    #[test]
    fn cancellation_never_waits_for_inherited_descendant_output() {
        let fixture = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--bare"])
                .arg(fixture.path())
                .output()
                .unwrap()
                .status
                .success()
        );
        let marker = fixture.path().join("helper");
        let alias = format!(
            "! RUST_VERSIONING_PIPE_HELPER=parent RUST_VERSIONING_PIPE_MARKER={} {} --exact gitversion::process::tests::pipe_helper --nocapture",
            quote(&marker),
            quote(&env::current_exe().unwrap())
        );
        let repo = Repository {
            path: fixture.path().to_owned(),
        };
        let control = Control::new(Duration::from_secs(10));
        let cancel = control.clone();
        let started_marker = marker.with_extension("started");
        let canceler = thread::spawn(move || {
            assert!(
                wait_marker(&started_marker, Duration::from_secs(5)),
                "helper failed to start"
            );
            let when = Instant::now();
            cancel.cancel();
            when
        });
        let error = repo
            .run(
                &control,
                "pipe cancellation test",
                &["-c", &format!("alias.pipe-helper={alias}"), "pipe-helper"],
            )
            .unwrap_err();
        let canceled = canceler.join().unwrap();
        assert!(error.to_string().contains("pipe cancellation test"));
        assert!(canceled.elapsed() < Duration::from_secs(1));
        assert!(wait_marker(
            &marker.with_extension("child-done"),
            Duration::from_secs(5)
        ));
        assert!(wait_marker(
            &marker.with_extension("parent-done"),
            Duration::from_secs(5)
        ));
    }
    #[test]
    fn caller_deadline_bounds_a_running_git_child() {
        let fixture = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--bare"])
                .arg(fixture.path())
                .output()
                .unwrap()
                .status
                .success()
        );
        let repo = Repository {
            path: fixture.path().to_owned(),
        };
        let started = Instant::now();
        let error = repo
            .run(
                &Control::new(Duration::from_millis(100)),
                "deadline test",
                &["-c", "alias.delayed=!sleep 1", "delayed"],
            )
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_millis(750));
        assert!(error.to_string().contains("deadline test"));
        // The test's inherited shell helper has a finite lifetime of one second.
        thread::sleep(Duration::from_secs(1));
    }
}

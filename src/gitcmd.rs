//! Running git, both in the user's repo and in the encrypted cache repo.
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// git in the user's own repository.
pub fn user() -> Command {
    Command::new("git")
}

/// git in the encrypted cache. Drops variables that point at the user's repo.
pub fn cache(dir: &Path) -> Command {
    let mut c = Command::new("git");
    for v in [
        "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_COMMON_DIR", "GIT_PREFIX", "GIT_NAMESPACE",
        "GIT_SHALLOW_FILE", "GIT_GRAFT_FILE", "GIT_REPLACE_REF_BASE",
    ] {
        c.env_remove(v);
    }
    c.arg("--git-dir").arg(dir);
    c
}

/// Runs to completion and returns stdout. stderr goes to the user.
pub fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::inherit()).output().context("could not run git")?;
    if !out.status.success() {
        bail!("git command failed ({})", out.status);
    }
    Ok(out.stdout)
}

pub fn run_line(cmd: &mut Command) -> Result<String> {
    Ok(String::from_utf8(run(cmd)?)?.trim().to_owned())
}

pub fn run_input(cmd: &mut Command, input: &[u8]) -> Result<String> {
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
    child.stdin.take().unwrap().write_all(input)?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("git command failed ({})", out.status);
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// Exit status only, with no output.
pub fn ok(cmd: &mut Command) -> Result<bool> {
    Ok(cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?.success())
}

fn config(args: &[&str]) -> Result<Option<String>> {
    let out = user().arg("config").args(args).stderr(Stdio::null()).output().context("could not run git")?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok((out.status.success() && !v.is_empty()).then_some(v))
}

pub fn config_path(name: &str) -> Result<Option<String>> {
    config(&["--type=path", "--get", name])
}

pub fn config_get(name: &str) -> Result<Option<String>> {
    config(&["--get", name])
}

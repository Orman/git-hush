//! The hush key: one random secret, kept in a file on your machine.
use crate::{crypto, gitcmd};
use anyhow::{bail, Context, Result};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const PREFIX: &str = "git-hush-key-1-";

pub struct HushKey(String);

impl HushKey {
    pub fn generate() -> Result<Self> {
        Ok(Self(format!("{PREFIX}{}", crypto::random_hex(32)?)))
    }

    /// Only accepts generated keys, so nobody can use a weak password by mistake.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        match text.strip_prefix(PREFIX) {
            Some(h) if h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => {
                Ok(Self(text.to_owned()))
            }
            _ => bail!("this is not a git-hush key (it should start with {PREFIX})"),
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| {
            format!(
                "no hush key at {}\n  new here?          run: git hush setup <url>\n  have a key already? run: git hush key import",
                path.display()
            )
        })?;
        Self::parse(&text).with_context(|| format!("bad key file {}", path.display()))
    }

    /// Never overwrites: losing a key means losing every repo locked with it.
    pub fn save_new(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(path)
            .with_context(|| format!("could not create {} (existing keys are never replaced)", path.display()))?;
        writeln!(f, "{}", self.0)?;
        f.sync_all()?;
        Ok(())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// GIT_HUSH_KEY_FILE, then `git config hush.keyFile`, then the default file.
pub fn path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("GIT_HUSH_KEY_FILE").filter(|p| !p.is_empty()) {
        return Ok(p.into());
    }
    if let Some(p) = gitcmd::config_path("hush.keyFile")? {
        return Ok(p.into());
    }
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = var("XDG_CONFIG_HOME")
        .or_else(|| var("HOME").or_else(|| var("USERPROFILE")).map(|h| h.join(".config")))
        .context("could not find your home folder; set GIT_HUSH_KEY_FILE")?;
    Ok(base.join("git-hush").join("key"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_weak_ones_are_refused() {
        let k = HushKey::generate().unwrap();
        assert_eq!(HushKey::parse(&format!("  {}\n", k.as_str())).unwrap().as_str(), k.as_str());
        assert!(HushKey::parse("hunter2").is_err());
        assert!(HushKey::parse("git-hush-key-1-abc").is_err());
    }
}

//! The encrypted side: a normal git branch that holds only age files.
//!
//! ```text
//! refs/heads/hush
//!   README.md         says what this is
//!   manifest.age      branches, tags and the list of packs
//!   packs/<id>.<n>    encrypted git packs, split so hosts accept them
//! ```
//! Each push adds one commit and is never forced, so the host's own
//! fast-forward check stops two people from overwriting each other.
use crate::key::HushKey;
use crate::{crypto, gitcmd};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::Stdio;

pub const BRANCH: &str = "refs/heads/hush";
const LOCAL: &str = "refs/hush/remote";
/// GitHub refuses files over 100 MB, so stay well under.
const PART_BYTES: usize = 45 * 1024 * 1024;
const README: &str = "# Encrypted repository\n\nThis repository was encrypted with git-hush before it was uploaded.\nThe host can't read the code, file names, branch names or commit messages.\n\nWith the tool installed and the right key, clone it like any other repo:\n\n    git clone hush::<this repository's URL>\n";

#[derive(Serialize, Deserialize, Clone)]
pub struct Manifest {
    pub version: u32,
    pub repo_id: String,
    pub generation: u64,
    pub head: Option<String>,
    pub refs: BTreeMap<String, String>,
    pub packs: Vec<Pack>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Pack {
    pub id: String,
    pub parts: Vec<Part>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Part {
    pub name: String,
    pub sha256: String,
}

/// What this machine last saw, used to notice a host serving old data.
#[derive(Serialize, Deserialize, Default)]
struct Seen {
    repo_id: String,
    generation: u64,
    tip: String,
    #[serde(default)]
    imported: BTreeSet<String>,
}

pub struct Store {
    url: String,
    dir: PathBuf,
    key: HushKey,
    seen: Seen,
    tip: Option<String>,
    pub manifest: Option<Manifest>,
    _lock: File,
    _temp: Option<tempfile::TempDir>,
}

pub enum Publish {
    Done,
    /// Someone else pushed first. Sync and try again.
    Raced,
}

impl Store {
    pub fn open(url: &str, key: HushKey) -> Result<Self> {
        // `git ls-remote` can run outside any repo; use a throwaway cache there.
        let common = gitcmd::user().args(["rev-parse", "--path-format=absolute", "--git-common-dir"]).stderr(Stdio::null()).output()?;
        let (root, temp) = if common.status.success() {
            let p = PathBuf::from(String::from_utf8(common.stdout)?.trim_end_matches(['\n', '\r']));
            (p.join("hush"), None)
        } else {
            let t = tempfile::tempdir()?;
            (t.path().to_owned(), Some(t))
        };
        let dir = root.join(&crypto::sha256_hex(url.as_bytes())[..16]);
        fs::create_dir_all(&dir)?;
        let lock = File::create(dir.join("hush.lock"))?;
        lock.lock().context("could not lock the hush cache")?;
        if !dir.join("HEAD").exists() {
            gitcmd::run(gitcmd::cache(&dir).args(["init", "--quiet", "--bare", "--template=", "--object-format=sha1"]))?;
        }
        // Encrypted data can't be compressed, and the user's hooks must not run here.
        for (k, v) in [
            ("core.compression", "0"), ("core.bigFileThreshold", "1"), ("core.hooksPath", "/dev/null"),
            ("gc.auto", "0"), ("push.gpgSign", "false"), ("push.followTags", "false"),
        ] {
            gitcmd::run(gitcmd::cache(&dir).args(["config", k, v]))?;
        }
        // The network happens from the cache repo, so carry over a per-repo SSH setup.
        if let Some(ssh) = gitcmd::config_get("core.sshCommand")? {
            gitcmd::run(gitcmd::cache(&dir).args(["config", "core.sshCommand", &ssh]))?;
        }
        let seen = match fs::read(dir.join("seen.json")) {
            Ok(b) => serde_json::from_slice(&b).context("damaged hush cache; delete .git/hush and retry")?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Seen::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { url: url.into(), dir, key, seen, tip: None, manifest: None, _lock: lock, _temp: temp })
    }

    /// Downloads and checks the newest manifest.
    pub fn sync(&mut self) -> Result<()> {
        let listing = String::from_utf8(
            gitcmd::run(gitcmd::cache(&self.dir).args(["ls-remote", "--", &self.url]))
                .context("could not reach the remote")?,
        )?;
        let refs: Vec<(&str, &str)> = listing.lines().filter_map(|l| l.split_once('\t')).collect();
        let Some(&(tip, _)) = refs.iter().find(|(_, n)| *n == BRANCH) else {
            ensure!(
                self.seen.tip.is_empty(),
                "the encrypted branch is gone from the remote, but this machine has seen it before.\nIf you deleted it on purpose, remove .git/hush and push again."
            );
            if let Some((_, name)) = refs.iter().find(|(_, n)| n.starts_with("refs/heads/") || n.starts_with("refs/tags/")) {
                bail!("the remote already has unencrypted content ({name}).\nUse a new, empty repository. Encrypting now would not hide what is already there.");
            }
            self.tip = None;
            self.manifest = None;
            return Ok(());
        };
        let spec = format!("+{BRANCH}:{LOCAL}");
        if !gitcmd::ok(gitcmd::cache(&self.dir).args(["rev-parse", "--verify", "--quiet", LOCAL]))?
            || gitcmd::run_line(gitcmd::cache(&self.dir).args(["rev-parse", LOCAL]))? != tip
        {
            gitcmd::run(gitcmd::cache(&self.dir).args(["fetch", "--quiet", "--no-tags", "--", &self.url, &spec]))
                .context("could not download from the remote")?;
        }
        let tip = gitcmd::run_line(gitcmd::cache(&self.dir).args(["rev-parse", LOCAL]))?;
        let sealed = gitcmd::run(gitcmd::cache(&self.dir).args(["cat-file", "blob", &format!("{tip}:manifest.age")]))
            .context("the remote has a branch named 'hush' that this tool did not make")?;
        let plain = crypto::decrypt(&self.key, &sealed)
            .context("could not unlock this repository: wrong key, or the data was changed")?;
        let m: Manifest = serde_json::from_slice(&plain).context("unreadable manifest")?;
        ensure!(m.version == 1, "this repository needs a newer version of git-hush");
        for (name, sha) in &m.refs {
            ensure!(
                name.starts_with("refs/") && !name.contains(|c: char| c.is_whitespace() || c.is_control())
                    && sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                "the manifest has an invalid ref"
            );
        }
        if !self.seen.tip.is_empty() {
            ensure!(m.repo_id == self.seen.repo_id, "the remote now holds a different encrypted repository");
            ensure!(
                m.generation > self.seen.generation || (m.generation == self.seen.generation && tip == self.seen.tip),
                "the remote is serving an older version than this machine has already seen.\nThe host may have rolled it back. Nothing was changed."
            );
        }
        self.seen.repo_id = m.repo_id.clone();
        self.seen.generation = m.generation;
        self.seen.tip = tip.clone();
        self.save_seen()?;
        self.tip = Some(tip);
        self.manifest = Some(m);
        Ok(())
    }

    fn save_seen(&self) -> Result<()> {
        let mut t = tempfile::NamedTempFile::new_in(&self.dir)?;
        t.write_all(&serde_json::to_vec(&self.seen)?)?;
        t.persist(self.dir.join("seen.json"))?;
        Ok(())
    }

    /// Unlocks packs into the user's repo until every wanted object is there.
    pub fn import(&mut self, wants: &[String]) -> Result<()> {
        if complete(wants)? {
            return Ok(());
        }
        let packs = self.manifest.as_ref().map(|m| m.packs.clone()).unwrap_or_default();
        // git may have cleaned up objects imported earlier, so the second pass redoes all of them.
        for redo in [false, true] {
            for p in &packs {
                if redo || !self.seen.imported.contains(&p.id) {
                    self.import_pack(p)?;
                    self.seen.imported.insert(p.id.clone());
                }
            }
            if complete(wants)? {
                return self.save_seen();
            }
        }
        bail!("the encrypted repository is missing objects")
    }

    fn import_pack(&self, pack: &Pack) -> Result<()> {
        let parts = PartReader { store: self, parts: pack.parts.iter(), buf: io::Cursor::new(Vec::new()) };
        let mut plain = crypto::decrypt_from(&self.key, parts).context("could not unlock a pack")?;
        let mut child = gitcmd::user()
            .args(["index-pack", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        let copied = io::copy(&mut plain, &mut child.stdin.take().unwrap());
        let status = child.wait()?;
        copied.context("could not unlock a pack")?;
        ensure!(status.success(), "git could not read an unlocked pack");
        Ok(())
    }

    /// Encrypts whatever the remote doesn't have yet and publishes the new refs.
    pub fn publish(&mut self, refs: BTreeMap<String, String>, head: Option<String>) -> Result<Publish> {
        let mut m = match self.manifest.clone() {
            Some(m) => m,
            None => Manifest {
                version: 1,
                repo_id: crypto::random_hex(16)?,
                generation: 0,
                head: None,
                refs: BTreeMap::new(),
                packs: Vec::new(),
            },
        };
        let mut entries = match &self.tip {
            Some(t) if !m.packs.is_empty() => {
                gitcmd::run_line(gitcmd::cache(&self.dir).args(["ls-tree", &format!("{t}:packs")]))? + "\n"
            }
            _ => String::new(),
        };
        if let Some((pack, blobs)) = self.seal_new_objects(&m.refs, &refs)? {
            for (part, blob) in pack.parts.iter().zip(blobs) {
                entries += &format!("100644 blob {blob}\t{}\n", part.name);
            }
            m.packs.push(pack);
        }
        m.refs = refs;
        m.head = head;
        m.generation += 1;

        let manifest = self.write_blob(&crypto::encrypt(&self.key, &serde_json::to_vec(&m)?)?)?;
        let readme = self.write_blob(README.as_bytes())?;
        let packs = gitcmd::run_input(gitcmd::cache(&self.dir).arg("mktree"), entries.as_bytes())?;
        let root = format!("100644 blob {readme}\tREADME.md\n100644 blob {manifest}\tmanifest.age\n040000 tree {packs}\tpacks\n");
        let tree = gitcmd::run_input(gitcmd::cache(&self.dir).arg("mktree"), root.as_bytes())?;

        let mut c = gitcmd::cache(&self.dir);
        c.args(["commit-tree", &tree, "-m", "encrypted update"]);
        if let Some(t) = &self.tip {
            c.args(["-p", t]);
        }
        // The host shouldn't learn the real author from the outer commit.
        for who in ["AUTHOR", "COMMITTER"] {
            c.env(format!("GIT_{who}_NAME"), "hush").env(format!("GIT_{who}_EMAIL"), "hush@localhost");
            c.env_remove(format!("GIT_{who}_DATE"));
        }
        c.env("TZ", "UTC");
        let commit = gitcmd::run_line(&mut c)?;

        let out = gitcmd::cache(&self.dir)
            .args(["push", "--porcelain", "--quiet", "--", &self.url, &format!("{commit}:{BRANCH}")])
            .stdin(Stdio::null())
            .output()?;
        if !out.status.success() {
            let before = self.tip.clone();
            self.sync()?;
            if self.tip != before && self.tip.as_deref() != Some(commit.as_str()) {
                return Ok(Publish::Raced);
            }
            if self.tip.as_deref() != Some(commit.as_str()) {
                bail!("the host refused the upload:\n{}", String::from_utf8_lossy(&out.stderr).trim());
            }
        }
        gitcmd::run(gitcmd::cache(&self.dir).args(["update-ref", LOCAL, &commit]))?;
        if let Some(p) = m.packs.last() {
            // These objects came from this repo, so there's no need to import them back.
            self.seen.imported.insert(p.id.clone());
        }
        self.seen.repo_id = m.repo_id.clone();
        self.seen.generation = m.generation;
        self.seen.tip = commit.clone();
        self.save_seen()?;
        self.tip = Some(commit);
        self.manifest = Some(m);
        Ok(Publish::Done)
    }

    fn seal_new_objects(
        &self,
        old: &BTreeMap<String, String>,
        new: &BTreeMap<String, String>,
    ) -> Result<Option<(Pack, Vec<String>)>> {
        let have: BTreeSet<&String> = old.values().collect();
        let mut input = String::new();
        for sha in new.values().collect::<BTreeSet<_>>().difference(&have) {
            input += &format!("{sha}\n");
        }
        if input.is_empty() {
            return Ok(None);
        }
        for sha in have {
            if has_object(sha)? {
                input += &format!("^{sha}\n");
            }
        }
        let mut list = tempfile::tempfile()?;
        list.write_all(input.as_bytes())?;
        io::Seek::rewind(&mut list)?;
        let mut child = gitcmd::user()
            .args(["pack-objects", "--revs", "--stdout", "--quiet", "--delta-base-offset"])
            .stdin(list)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut out = child.stdout.take().unwrap();
        let mut header = [0u8; 12];
        out.read_exact(&mut header).context("git could not pack the new commits")?;
        let empty = header[8..] == [0; 4];
        let limit = match std::env::var("GIT_HUSH_PART_BYTES") {
            Ok(v) => v.parse().context("bad GIT_HUSH_PART_BYTES")?,
            Err(_) => PART_BYTES,
        };
        ensure!(limit > 0, "bad GIT_HUSH_PART_BYTES");
        let sink = PartWriter { store: self, id: crypto::random_hex(16)?, buf: Vec::new(), limit, parts: vec![], blobs: vec![] };
        let mut w = crypto::encrypt_to(&self.key, sink)?;
        w.write_all(&header)?;
        io::copy(&mut out, &mut w)?;
        let mut sink = w.finish()?;
        sink.flush_part()?;
        ensure!(child.wait()?.success(), "git could not pack the new commits");
        if empty {
            return Ok(None);
        }
        Ok(Some((Pack { id: sink.id, parts: sink.parts }, sink.blobs)))
    }

    fn write_blob(&self, data: &[u8]) -> Result<String> {
        gitcmd::run_input(gitcmd::cache(&self.dir).args(["hash-object", "-w", "--stdin"]), data)
    }
}

/// Splits the encrypted stream into blobs.
struct PartWriter<'a> {
    store: &'a Store,
    id: String,
    buf: Vec<u8>,
    limit: usize,
    parts: Vec<Part>,
    blobs: Vec<String>,
}

impl PartWriter<'_> {
    fn flush_part(&mut self) -> Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        self.blobs.push(self.store.write_blob(&self.buf)?);
        self.parts.push(Part {
            name: format!("{}.{:05}", self.id, self.parts.len()),
            sha256: crypto::sha256_hex(&self.buf),
        });
        self.buf.clear();
        Ok(())
    }
}

impl Write for PartWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(self.limit - self.buf.len());
        self.buf.extend_from_slice(&data[..n]);
        if self.buf.len() == self.limit {
            self.flush_part().map_err(io::Error::other)?;
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Joins the parts back together, checking each one before any of it is used.
struct PartReader<'a> {
    store: &'a Store,
    parts: std::slice::Iter<'a, Part>,
    buf: io::Cursor<Vec<u8>>,
}

impl Read for PartReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.buf.read(out)?;
            if n > 0 || out.is_empty() {
                return Ok(n);
            }
            let Some(part) = self.parts.next() else { return Ok(0) };
            let spec = format!("{}:packs/{}", self.store.tip.as_deref().unwrap_or_default(), part.name);
            let data = gitcmd::run(gitcmd::cache(&self.store.dir).args(["cat-file", "blob", &spec]))
                .map_err(io::Error::other)?;
            if crypto::sha256_hex(&data) != part.sha256 {
                return Err(io::Error::other("a pack was changed on the remote"));
            }
            self.buf = io::Cursor::new(data);
        }
    }
}

pub fn has_object(sha: &str) -> Result<bool> {
    gitcmd::ok(gitcmd::user().args(["cat-file", "-e", sha]))
}

/// True if the user's repo has these objects and everything they point to.
fn complete(wants: &[String]) -> Result<bool> {
    for w in wants {
        if !has_object(w)? {
            return Ok(false);
        }
    }
    let mut c = gitcmd::user();
    c.args(["rev-list", "--objects", "--quiet"]).args(wants).args(["--not", "--all"]);
    gitcmd::ok(&mut c)
}

pub fn validate_user_repo() -> Result<()> {
    let q = |a: &str| gitcmd::run_line(gitcmd::user().args(["rev-parse", a]));
    ensure!(q("--is-shallow-repository")? != "true", "can't push from a shallow clone. Run 'git fetch --unshallow' first.");
    ensure!(q("--show-object-format")? == "sha1", "SHA-256 repositories are not supported yet");
    Ok(())
}


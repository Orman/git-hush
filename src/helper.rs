//! The git remote helper protocol (see `man gitremote-helpers`).
use crate::gitcmd;
use crate::key::{self, HushKey};
use crate::store::{self, Publish, Store};
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};

const MAX_TRIES: usize = 8;
const NONE: &str = "0000000000000000000000000000000000000000";

struct Update {
    src: String,
    dst: String,
    force: bool,
}

#[derive(Default)]
struct Options {
    dry_run: bool,
    quiet: bool,
    leases: BTreeMap<String, String>,
}

pub fn run(url: &str) -> Result<()> {
    let mut store: Option<Store> = None;
    let mut opts = Options::default();
    let mut lines = io::stdin().lock().lines();
    let mut out = io::stdout().lock();

    while let Some(line) = lines.next() {
        let line = line?;
        let (cmd, rest) = line.split_once(' ').unwrap_or((&line, ""));
        match cmd {
            "" => break,
            "capabilities" => writeln!(out, "fetch\npush\noption\n")?,
            "option" => writeln!(out, "{}", opts.set(rest))?,
            "list" => {
                let s = synced(&mut store, url)?;
                if let Some(m) = &s.manifest {
                    for (name, sha) in &m.refs {
                        writeln!(out, "{sha} {name}")?;
                    }
                    if let Some(h) = m.head.as_ref().filter(|h| m.refs.contains_key(*h)) {
                        writeln!(out, "@{h} HEAD")?;
                    }
                }
                writeln!(out)?;
            }
            "fetch" => {
                let mut wants = vec![first_word(rest)];
                for l in batch(&mut lines, "fetch ")? {
                    wants.push(first_word(&l));
                }
                wants.sort();
                wants.dedup();
                synced(&mut store, url)?.import(&wants)?;
                writeln!(out)?;
            }
            "push" => {
                let mut specs = vec![rest.to_owned()];
                specs.extend(batch(&mut lines, "push ")?);
                let updates = specs.iter().map(|s| parse(s)).collect::<Result<Vec<_>>>()?;
                for (dst, res) in push(synced(&mut store, url)?, &updates, &opts)? {
                    match res {
                        None => writeln!(out, "ok {dst}")?,
                        Some(why) => writeln!(out, "error {dst} {why}")?,
                    }
                }
                writeln!(out)?;
            }
            _ => bail!("git asked for something this tool doesn't support: {cmd}"),
        }
        out.flush()?;
    }
    Ok(())
}

fn synced<'a>(slot: &'a mut Option<Store>, url: &str) -> Result<&'a mut Store> {
    if slot.is_none() {
        let mut s = Store::open(url, HushKey::load(&key::path()?)?)?;
        s.sync()?;
        *slot = Some(s);
    }
    Ok(slot.as_mut().unwrap())
}

fn first_word(s: &str) -> String {
    s.split(' ').next().unwrap_or_default().to_owned()
}

/// Reads the rest of a batch, which ends with a blank line.
fn batch(lines: &mut impl Iterator<Item = io::Result<String>>, prefix: &str) -> Result<Vec<String>> {
    let mut v = Vec::new();
    for l in lines {
        let l = l?;
        if l.is_empty() {
            break;
        }
        v.push(l.strip_prefix(prefix).context("unexpected line from git")?.to_owned());
    }
    Ok(v)
}

fn parse(spec: &str) -> Result<Update> {
    let (force, spec) = match spec.strip_prefix('+') {
        Some(s) => (true, s),
        None => (false, spec),
    };
    let (src, dst) = spec.rsplit_once(':').context("bad push request from git")?;
    Ok(Update { src: src.into(), dst: dst.into(), force })
}

impl Options {
    fn set(&mut self, line: &str) -> &'static str {
        let (name, value) = line.split_once(' ').unwrap_or((line, ""));
        match name {
            "dry-run" => self.dry_run = value == "true",
            "verbosity" => self.quiet = value.parse::<i32>().is_ok_and(|v| v < 1),
            "progress" => {}
            // --force-with-lease
            "cas" => match value.trim_matches('"').rsplit_once(':') {
                Some((r, sha)) => {
                    self.leases.insert(r.into(), sha.into());
                }
                None => return "error bad lease",
            },
            _ => return "unsupported",
        }
        "ok"
    }
}

type Results = Vec<(String, Option<&'static str>)>;

fn push(store: &mut Store, updates: &[Update], opts: &Options) -> Result<Results> {
    store::validate_user_repo()?;
    for _ in 0..MAX_TRIES {
        let old = store.manifest.as_ref().map(|m| m.refs.clone()).unwrap_or_default();
        let mut refs = old.clone();
        let mut results = Results::new();
        for u in updates {
            results.push((u.dst.clone(), apply(&mut refs, u, opts.leases.get(&u.dst))?));
        }
        if opts.dry_run || (refs == old && store.manifest.is_some()) || results.iter().all(|r| r.1.is_some()) {
            return Ok(results);
        }
        let head = pick_head(store.manifest.as_ref().and_then(|m| m.head.clone()), &refs)?;
        if !opts.quiet {
            eprintln!("hush: encrypting and uploading...");
        }
        match store.publish(refs, head)? {
            Publish::Done => return Ok(results),
            Publish::Raced => {
                if !opts.quiet {
                    eprintln!("hush: someone else pushed at the same time, trying again...");
                }
            }
        }
    }
    bail!("the remote kept changing; try again in a moment")
}

/// Applies one ref update, or says why it can't be done.
fn apply(refs: &mut BTreeMap<String, String>, u: &Update, lease: Option<&String>) -> Result<Option<&'static str>> {
    let current = refs.get(&u.dst).cloned();
    if let Some(want) = lease {
        if want != current.as_deref().unwrap_or(NONE) {
            return Ok(Some("stale info"));
        }
    }
    if u.src.is_empty() {
        refs.remove(&u.dst);
        return Ok(None);
    }
    let new = gitcmd::run_line(gitcmd::user().args(["rev-parse", "--verify", &u.src]))?;
    if let Some(old) = current.filter(|o| *o != new && !u.force && lease.is_none()) {
        if u.dst.starts_with("refs/tags/") {
            return Ok(Some("already exists"));
        }
        if !store::has_object(&old)? {
            return Ok(Some("fetch first"));
        }
        if !gitcmd::ok(gitcmd::user().args(["merge-base", "--is-ancestor", &old, &new]))? {
            return Ok(Some("non-fast-forward"));
        }
    }
    refs.insert(u.dst.clone(), new);
    Ok(None)
}

/// The branch that `git clone` checks out.
fn pick_head(current: Option<String>, refs: &BTreeMap<String, String>) -> Result<Option<String>> {
    if let Some(h) = current.filter(|h| refs.contains_key(h)) {
        return Ok(Some(h));
    }
    let local = gitcmd::user().args(["symbolic-ref", "--quiet", "HEAD"]).output()?;
    let local = String::from_utf8_lossy(&local.stdout).trim().to_owned();
    let mut choices = vec![local, "refs/heads/main".into(), "refs/heads/master".into()];
    choices.extend(refs.keys().filter(|r| r.starts_with("refs/heads/")).cloned());
    Ok(choices.into_iter().find(|c| refs.contains_key(c)))
}

//! Drives real git against local bare repos that stand in for GitHub.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

struct World {
    tmp: TempDir,
}

impl World {
    fn new() -> Self {
        let w = World { tmp: tempfile::tempdir().unwrap() };
        std::fs::create_dir(w.path("home")).unwrap();
        w.git(".", &["init", "-q", "--bare", "host.git"]);
        w
    }
    fn path(&self, p: &str) -> PathBuf {
        self.tmp.path().join(p)
    }
    fn host(&self) -> String {
        self.path("host.git").display().to_string()
    }
    fn url(&self) -> String {
        format!("hush::{}", self.host())
    }
    fn try_git(&self, dir: &str, args: &[&str]) -> Output {
        let bin = Path::new(env!("CARGO_BIN_EXE_git-hush")).parent().unwrap();
        let old = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(std::iter::once(bin.to_owned()).chain(std::env::split_paths(&old))).unwrap();
        Command::new("git")
            .args(args)
            .current_dir(self.path(dir))
            .env("PATH", path)
            .env("HOME", self.path("home"))
            .env_remove("XDG_CONFIG_HOME")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_HUSH_PART_BYTES", "4000")
            .envs([("GIT_AUTHOR_NAME", "Realname"), ("GIT_AUTHOR_EMAIL", "real@example.com")])
            .envs([("GIT_COMMITTER_NAME", "Realname"), ("GIT_COMMITTER_EMAIL", "real@example.com")])
            .output()
            .unwrap()
    }
    fn git(&self, dir: &str, args: &[&str]) -> String {
        let o = self.try_git(dir, args);
        assert!(o.status.success(), "git {args:?} failed:\n{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }
    fn fails(&self, dir: &str, args: &[&str], needle: &str) {
        let o = self.try_git(dir, args);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success(), "git {args:?} should have failed");
        assert!(err.contains(needle), "expected {needle:?} in:\n{err}");
    }
    fn commit(&self, dir: &str, file: &str, text: &str) {
        std::fs::write(self.path(dir).join(file), text).unwrap();
        self.git(dir, &["add", "."]);
        self.git(dir, &["commit", "-q", "-m", &format!("secret message about {file}")]);
    }
    /// A repo with one commit, already pushed.
    fn pushed(&self) {
        self.git(".", &["init", "-q", "-b", "main", "a"]);
        self.commit("a", "plans.txt", "TOPSECRET");
        self.git("a", &["hush", "setup", &self.host()]);
        self.git("a", &["push", "-q", "-u", "origin", "main"]);
    }
    fn clone(&self, name: &str) {
        self.git(".", &["clone", "-q", &self.url(), name]);
    }
    fn head(&self, dir: &str) -> String {
        self.git(dir, &["rev-parse", "HEAD"])
    }
}

#[test]
fn push_clone_pull_round_trip() {
    let w = World::new();
    w.pushed();
    w.clone("b");
    assert_eq!(w.head("a"), w.head("b"));
    assert_eq!(std::fs::read_to_string(w.path("b/plans.txt")).unwrap(), "TOPSECRET");
    w.commit("b", "more.txt", "hi");
    w.git("b", &["push", "-q"]);
    w.git("a", &["pull", "-q"]);
    assert_eq!(w.head("a"), w.head("b"));
    w.git("a", &["fsck", "--strict"]);
    assert!(w.git("a", &["status", "-sb"]).ends_with("origin/main"));
}

#[test]
fn host_sees_nothing_readable() {
    let w = World::new();
    w.pushed();
    w.git("a", &["push", "-q", "origin", "main:hiddenbranch"]);
    let ids = w.git("host.git", &["rev-list", "--all", "--objects", "--no-object-names"]);
    assert_eq!(w.git("host.git", &["for-each-ref", "--format=%(refname)"]), "refs/heads/hush");
    for id in ids.lines() {
        let kind = w.git("host.git", &["cat-file", "-t", id]);
        let raw = w.try_git("host.git", &["cat-file", &kind, id]).stdout;
        let text = String::from_utf8_lossy(&raw);
        for s in ["TOPSECRET", "plans.txt", "secret message", "hiddenbranch", "Realname", "real@example.com"] {
            assert!(!text.contains(s), "host can read {s:?}");
        }
    }
}

#[test]
fn big_files_are_split_and_restored() {
    let w = World::new();
    w.pushed();
    let mut x = 1u64;
    let noise: String = (0..60_000)
        .map(|_| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); char::from(33 + (x >> 40) as u8 % 90) })
        .collect();
    w.commit("a", "big.bin", &noise);
    w.git("a", &["push", "-q"]);
    assert!(w.git("host.git", &["ls-tree", "hush:packs"]).lines().count() > 5);
    w.clone("b");
    assert_eq!(std::fs::read_to_string(w.path("b/big.bin")).unwrap(), noise);
}

#[test]
fn branches_tags_delete_and_force() {
    let w = World::new();
    w.pushed();
    w.git("a", &["checkout", "-q", "-b", "feature"]);
    w.commit("a", "f.txt", "1");
    w.git("a", &["tag", "-a", "v1", "-m", "one"]);
    w.git("a", &["push", "-q", "origin", "feature", "v1"]);
    w.clone("b");
    assert_eq!(w.git("b", &["branch", "--show-current"]), "main");
    assert_eq!(w.git("b", &["rev-parse", "v1^{}"]), w.head("a"));

    w.git("a", &["commit", "-q", "--amend", "-m", "rewritten"]);
    w.fails("a", &["push", "origin", "feature"], "rejected");
    w.git("a", &["push", "-q", "--force-with-lease", "origin", "feature"]);
    w.git("b", &["fetch", "-q"]);
    assert_eq!(w.git("b", &["rev-parse", "origin/feature"]), w.head("a"));

    w.git("a", &["push", "-q", "origin", "--delete", "feature"]);
    w.git("b", &["fetch", "-q", "--prune"]);
    assert!(!w.git("b", &["branch", "-r"]).contains("feature"));
    let before = w.git("host.git", &["rev-parse", "hush"]);
    w.git("a", &["push", "-q", "--dry-run", "origin", "main:other"]);
    assert_eq!(before, w.git("host.git", &["rev-parse", "hush"]));
}

#[test]
fn teammates_cannot_overwrite_each_other() {
    let w = World::new();
    w.pushed();
    w.clone("b");
    w.commit("a", "a.txt", "a");
    w.commit("b", "b.txt", "b");
    w.git("a", &["push", "-q"]);
    w.fails("b", &["push"], "rejected");
    w.git("b", &["pull", "-q", "--rebase"]);
    w.git("b", &["push", "-q"]);
    w.git("a", &["pull", "-q"]);
    assert!(w.path("a/b.txt").exists() && w.path("a/a.txt").exists());
}

#[test]
fn simultaneous_pushes_all_land() {
    let w = World::new();
    w.pushed();
    for n in ["c0", "c1", "c2", "c3"] {
        w.clone(n);
        w.git(n, &["checkout", "-q", "-b", n]);
        w.commit(n, n, n);
    }
    std::thread::scope(|s| {
        for n in ["c0", "c1", "c2", "c3"] {
            let w = &w;
            s.spawn(move || w.git(n, &["push", "-q", "origin", n]));
        }
    });
    w.git("a", &["fetch", "-q"]);
    for n in ["c0", "c1", "c2", "c3"] {
        assert_eq!(w.git("a", &["rev-parse", &format!("origin/{n}")]), w.head(n));
    }
}

#[test]
fn wrong_or_missing_key_is_refused() {
    let w = World::new();
    w.pushed();
    let key = w.path("home/.config/git-hush/key");
    let good = std::fs::read_to_string(&key).unwrap();
    std::fs::remove_file(&key).unwrap();
    w.fails(".", &["clone", &w.url(), "b"], "no hush key");
    std::fs::write(&key, format!("git-hush-key-1-{}", "0".repeat(64))).unwrap();
    w.fails(".", &["clone", &w.url(), "b"], "wrong key");
    std::fs::write(&key, good).unwrap();
    w.clone("b");
}

#[test]
fn rollback_and_tampering_are_noticed() {
    let w = World::new();
    w.pushed();
    let old = w.git("host.git", &["rev-parse", "hush"]);
    w.commit("a", "two.txt", "2");
    w.git("a", &["push", "-q"]);
    let new = w.git("host.git", &["rev-parse", "hush"]);
    w.git("host.git", &["update-ref", "refs/heads/hush", &old]);
    w.fails("a", &["fetch"], "older version");
    w.git("host.git", &["update-ref", "refs/heads/hush", &new]);
    w.git("a", &["fetch", "-q"]);

    // The host replaces one encrypted pack with another.
    w.git(".", &["clone", "-q", "-b", "hush", &w.host(), "evil"]);
    let packs: Vec<_> = std::fs::read_dir(w.path("evil/packs")).unwrap().map(|e| e.unwrap().path()).collect();
    std::fs::copy(&packs[0], &packs[1]).unwrap();
    w.git("evil", &["commit", "-qam", "x"]);
    w.git("evil", &["push", "-q"]);
    w.fails(".", &["clone", &w.url(), "b"], "changed on the remote");
}

#[test]
fn normal_repos_and_remotes_are_untouched() {
    let w = World::new();
    w.pushed();
    // A separate, normal repo.
    w.git(".", &["init", "-q", "--bare", "plain.git"]);
    let plain = w.path("plain.git").display().to_string();
    w.git(".", &["init", "-q", "-b", "main", "normal"]);
    w.commit("normal", "x", "x");
    w.git("normal", &["remote", "add", "origin", &plain]);
    w.git("normal", &["push", "-q", "origin", "main"]);
    assert_eq!(w.git("plain.git", &["show", "main:x"]), "x");
    assert!(w.git("normal", &["hush", "status"]).starts_with("NOT encrypted"));
    // setup never replaces an existing remote, and won't encrypt over plain data.
    w.fails("normal", &["hush", "setup", &w.host()], "already points to");
    w.git("normal", &["hush", "setup", &plain, "enc"]);
    w.fails("normal", &["push", "enc", "main"], "already has unencrypted content");
    // One repo with both kinds of remote.
    w.git(".", &["init", "-q", "--bare", "public.git"]);
    w.git("a", &["remote", "add", "public", &w.path("public.git").display().to_string()]);
    w.git("a", &["push", "-q", "public", "main"]);
    assert_eq!(w.git("public.git", &["rev-parse", "main"]), w.head("a"));
    let st = w.git("a", &["hush", "status"]);
    assert!(st.contains("encrypted      origin") && st.contains("NOT encrypted  public"), "{st}");
}

#[test]
fn objects_removed_by_gc_are_unlocked_again() {
    let w = World::new();
    w.pushed();
    w.git("a", &["push", "-q", "origin", "main:extra"]);
    w.git("a", &["checkout", "-q", "-b", "side"]);
    w.commit("a", "side.txt", "side");
    w.git("a", &["push", "-q", "origin", "side"]);
    w.git(".", &["clone", "-q", "--single-branch", &w.url(), "b"]);
    w.git("b", &["gc", "-q", "--prune=now"]);
    w.git("b", &["fetch", "-q", "origin", "side"]);
    assert_eq!(w.git("b", &["rev-parse", "FETCH_HEAD"]), w.head("a"));
}

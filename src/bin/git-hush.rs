//! `git hush ...`: setup and key handling.
use anyhow::{bail, ensure, Result};
use git_hush::gitcmd;
use git_hush::key::{self, HushKey};
use std::io::Read;
use std::process::ExitCode;

const HELP: &str = "\
Encrypt your repo before it reaches GitHub, GitLab or any other git host.

  git hush setup <url> [remote]   make a key if needed and add the encrypted remote
                                   (remote name defaults to origin)
  git hush status                 show which remotes are encrypted and which are not
  git hush key show               print your key, to back it up or share it
  git hush key import             save a key from another machine (reads stdin)
  git hush key path               show where the key is kept

After setup, use git like normal:
  git push -u origin main
  git clone hush::https://github.com/you/repo.git
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[&str]) -> Result<()> {
    match args {
        [] | ["help" | "-h" | "--help"] => print!("{HELP}"),
        ["version" | "-V" | "--version"] => println!("git-hush {}", env!("CARGO_PKG_VERSION")),
        ["setup", url] => setup(url, "origin")?,
        ["setup", url, remote] => setup(url, remote)?,
        ["status"] => status()?,
        ["key", "path"] => println!("{}", key::path()?.display()),
        ["key", "show"] => println!("{}", HushKey::load(&key::path()?)?.as_str()),
        ["key", "import"] => {
            eprintln!("Paste the key, then press Enter and Ctrl+D (Ctrl+Z and Enter on Windows):");
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            let path = key::path()?;
            HushKey::parse(&text)?.save_new(&path)?;
            eprintln!("Saved to {}", path.display());
        }
        _ => bail!("unknown command\n\n{HELP}"),
    }
    Ok(())
}

fn status() -> Result<()> {
    let remotes = gitcmd::run_line(gitcmd::user().arg("remote"))?;
    if remotes.is_empty() {
        println!("This repo has no remotes yet. Add one with: git hush setup <url>");
    }
    for r in remotes.lines() {
        // A remote can have several push URLs, so check where pushes really go.
        let urls = gitcmd::run_line(gitcmd::user().args(["remote", "get-url", "--push", "--all", r]))?;
        for u in urls.lines() {
            let state = if u.starts_with("hush::") { "encrypted    " } else { "NOT encrypted" };
            println!("{state}  {r}  {u}");
        }
    }
    Ok(())
}

fn setup(url: &str, remote: &str) -> Result<()> {
    ensure!(!url.starts_with('-') && !remote.starts_with('-'), "unknown option\n\n{HELP}");
    ensure!(
        gitcmd::ok(gitcmd::user().args(["rev-parse", "--git-dir"]))?,
        "run this inside a git repository (or run 'git init' first)"
    );
    let url = url.strip_prefix("hush::").unwrap_or(url);
    if let Some(old) = gitcmd::config_get(&format!("remote.{remote}.url"))? {
        bail!(
            "'{remote}' already points to {old}\nIt was left alone. Pick another name, for example: git hush setup <url> hush\nAnything already pushed there stays unencrypted."
        );
    }
    let path = key::path()?;
    let fresh = !path.exists();
    if fresh {
        HushKey::generate()?.save_new(&path)?;
    } else {
        HushKey::load(&path)?;
    }
    gitcmd::run(gitcmd::user().args(["remote", "add", remote, &format!("hush::{url}")]))?;
    if fresh {
        println!("Made a new key: {}", path.display());
        println!("BACK IT UP NOW (git hush key show). If you lose it, nobody can recover your repo.");
    } else {
        println!("Using your key: {}", path.display());
    }
    println!("Ready. Push with: git push -u {remote} HEAD");
    Ok(())
}

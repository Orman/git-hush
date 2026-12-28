# git-hush

Encrypt your whole repo before it reaches GitHub, GitLab or any other git host.
You keep using `git push`, `git pull` and `git clone`. The host only stores encrypted files.

> **Status: early.** The encryption comes from [age](https://age-encryption.org), but this tool
> has not had an outside security review. Keep a second copy of anything you can't lose.

## Install

You need git 2.31 or newer.

**Install with Rust for now** (ready-made downloads are coming soon):

    cargo install --git https://github.com/Orman/git-hush

**Mac and Linux (not available yet):**

    curl -fsSL https://raw.githubusercontent.com/Orman/git-hush/main/install.sh | sh

**Windows:** download the zip from [Releases](https://github.com/Orman/git-hush/releases/latest),
and put both `.exe` files in a folder that is on your PATH.

**With Rust 1.89 or newer:**

    cargo install --git https://github.com/Orman/git-hush

Check it with `git hush help`.

## Use

Create an **empty** repo on your host (no README, no license), then inside your project:

    git hush setup https://github.com/you/repo.git
    git push -u origin HEAD

`setup` makes a key the first time. **Back it up right away** with `git hush key show`.
If you lose the key, nobody can recover your repo.

On another machine, or for a teammate:

    git hush key import
    git clone hush::https://github.com/you/repo.git

SSH URLs work too: `hush::git@github.com:you/repo.git`

## Encrypted and normal repos together

Encryption is per remote. Repos that don't use a `hush::` URL are not touched, and there is
nothing to switch on or off. One repo can have both kinds:

    git remote add public https://github.com/you/public.git
    git hush status

    encrypted      origin  hush::https://github.com/you/repo.git
    NOT encrypted  public  https://github.com/you/public.git

## What the host can and can't see

| Hidden | Still visible |
|---|---|
| Code and file names | Your account and the repo's name |
| Branch and tag names | When you push |
| Commit messages, authors and dates | Roughly how much you push |

The tool also refuses to continue if the host changes a file, or serves an older version than
this machine has already seen. A brand new clone has nothing to compare with, so it can't tell
if it was given an old version, or another repo locked with the same key.

## What you give up

- The host can't read the code, so no web diffs, pull request reviews, code search or CI on it.
- Everyone with the key can read everything. To remove someone, make a new key and a new repo.
- Anything you pushed unencrypted before stays unencrypted there.
- Force-pushing or deleting a branch hides the old data but doesn't remove it from the host.
- A second, encrypted copy is kept in `.git/hush`, so repos take about twice the space locally.
- No shallow pushes, SHA-256 repos or Git LFS encryption yet. **LFS files are uploaded separately
  and are not encrypted by this tool.**

## More than one key

All repos use one key by default. To give a repo its own:

    git config hush.keyFile ~/keys/work.key
    git hush setup https://github.com/you/work.git

When cloning: `git clone -c hush.keyFile=~/keys/work.key hush::<url>`

## How it works

Git runs `git-remote-hush` for any URL that starts with `hush::`. On push it packs only the
new commits, encrypts them with age, splits them into parts under GitHub's 100 MB file limit,
and adds them as one commit on a branch named `hush`. An encrypted manifest lists the
branches, tags and packs, with a checksum for each part. That branch is never force-pushed, so
two people pushing at once can't overwrite each other.

There is no custom file format to be stuck with. To recover without this tool, check out the
`hush` branch, join a pack's parts in order and run `age -d`, using your key as the
passphrase. The result is a normal git pack.

## License

MIT

//! Reading and writing commits by running `git`, so that the user's own
//! settings, hooks and signing apply.

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    /// when the work was authored, in seconds since 1970
    pub time: i64,
    pub name: String,
    pub email: String,
    pub message: String,
}

/// Who a commit is by
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub name: String,
    pub email: String,
}

pub struct Repo {
    root: PathBuf,
}

impl Repo {
    /// Finds the repo that a directory is in
    pub fn discover(directory: &Path) -> Result<Self> {
        let found = Self {
            root: directory.to_path_buf(),
        };
        let root = found.git(["rev-parse", "--show-toplevel"])?;
        Ok(Self { root: root.into() })
    }

    /// The base of the working tree
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every commit on a branch, or on the current one, oldest first
    ///
    /// Falls back to the remote's copy of a branch, as in a fresh clone.
    pub fn commits(&self, branch: Option<&str>) -> Result<Vec<Commit>> {
        let tip = match branch {
            Some(branch) => self.find_branch(branch)?,
            None => match self.commit_hash("HEAD")? {
                Some(tip) => tip,
                None => return Ok(Vec::new()), // nothing committed yet
            },
        };
        let log = self.git([
            "log",
            "-z",
            "--no-show-signature",
            "--encoding=UTF-8",
            "--format=tformat:%H%x00%at%x00%an%x00%ae%x00%B",
            &tip,
            "--",
        ])?;

        let mut fields = log.split('\0');
        let mut commits = Vec::new();
        while let (Some(hash), Some(time), Some(name), Some(email), Some(message)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) {
            commits.push(Commit {
                hash: hash.to_string(),
                time: time
                    .parse()
                    .map_err(|_| Error::Git(format!("commit {hash} has no readable date")))?,
                name: name.to_string(),
                email: email.to_string(),
                message: message.trim_matches('\n').to_string(),
            });
        }
        // git lists the newest first. Reversing before the stable sort keeps
        // commits made within the same second in the order they were made.
        commits.reverse();
        commits.sort_by_key(|commit| commit.time);
        Ok(commits)
    }

    fn find_branch(&self, branch: &str) -> Result<String> {
        let mut remotes: Vec<String> = self.git(["remote"])?.lines().map(String::from).collect();
        remotes.sort_by_key(|remote| remote != "origin");
        let copies = remotes.iter().map(|remote| format!("{remote}/{branch}"));
        for name in std::iter::once(branch.to_string()).chain(copies) {
            if let Some(hash) = self.commit_hash(&name)? {
                return Ok(hash);
            }
        }
        Err(Error::Git(format!(
            "no branch called {branch} in {}",
            self.root.display()
        )))
    }

    fn commit_hash(&self, name: &str) -> Result<Option<String>> {
        if name.starts_with('-') {
            return Ok(None); // git would read it as an option
        }
        let commit = format!("{name}^{{commit}}");
        let output = self.run(["rev-parse", "--verify", "--quiet", &commit], None)?;
        Ok(output.status.success().then(|| text(&output.stdout)))
    }

    /// Whether part of the history is missing, as with `git clone --depth`
    pub fn is_shallow(&self) -> Result<bool> {
        Ok(self.git(["rev-parse", "--is-shallow-repository"])? == "true")
    }

    /// Who git would record as the author of a commit made now
    pub fn current_author(&self) -> Result<Author> {
        let ident = self.git(["var", "GIT_AUTHOR_IDENT"])?;
        // Ada <ada@example.com> 1767603600 +0000
        ident
            .rsplit_once('>')
            .and_then(|(author, _)| author.split_once('<'))
            .map(|(name, email)| Author {
                name: name.trim().to_string(),
                email: email.to_string(),
            })
            .ok_or_else(|| Error::Git(format!("could not read git's user: {ident}")))
    }

    /// Commits a file, along with anything already staged. Returns the
    /// commit's hash.
    pub fn commit(&self, file: &Path, message: &str) -> Result<String> {
        self.add(&[file.to_path_buf()])?;
        let args = ["commit", "--quiet", "--cleanup=verbatim", "--file=-"];
        check(self.run(args, Some(message))?)?;
        self.git(["rev-parse", "HEAD"])
    }

    /// Commits only these files, leaving anything else that is staged alone.
    /// Hooks and signing are skipped, as nobody wrote this commit.
    pub fn commit_only(&self, files: &[PathBuf], message: &str) -> Result<()> {
        self.add(files)?;
        let options = [
            "commit",
            "--quiet",
            "--no-verify",
            "--no-gpg-sign",
            "-m",
            message,
            "--",
        ];
        self.git(with_files(&options, files))?;
        Ok(())
    }

    fn add(&self, files: &[PathBuf]) -> Result<()> {
        self.git(with_files(&["add", "--force", "--"], files))?;
        Ok(())
    }

    /// The commit exactly as git stores it, or None if it isn't in this repo
    pub fn raw_commit(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let output = self.run(["cat-file", "commit", hash], None)?;
        Ok(output.status.success().then_some(output.stdout))
    }

    /// The first line of a commit's message
    pub fn subject(&self, hash: &str) -> Result<String> {
        self.git([
            "log",
            "-1",
            "--no-show-signature",
            "--format=%s",
            hash,
            "--",
        ])
    }

    fn git<A: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = A>) -> Result<String> {
        check(self.run(args, None)?)
    }

    fn run<A: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = A>,
        input: Option<&str>,
    ) -> Result<Output> {
        let failed = |error: std::io::Error| Error::Git(format!("could not run git: {error}"));
        let mut child = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            // git can refuse without reading its input. Its exit code says why.
            let _ = stdin.write_all(input.as_bytes());
        }
        child.wait_with_output().map_err(failed)
    }
}

fn with_files<'a>(args: &[&'a str], files: &'a [PathBuf]) -> Vec<&'a OsStr> {
    let args = args.iter().map(|arg| OsStr::new(*arg));
    args.chain(files.iter().map(|file| file.as_os_str()))
        .collect()
}

fn check(output: Output) -> Result<String> {
    if output.status.success() {
        return Ok(text(&output.stdout));
    }
    let said = [text(&output.stderr), text(&output.stdout)].join("\n");
    Err(Error::Git(match said.trim() {
        "" => format!("git failed with {}", output.status),
        said => said.to_string(),
    }))
}

fn text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_suffix('\n').unwrap_or(&text).to_string()
}

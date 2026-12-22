//! Which files Git considers changed, read by the installed `git` in the background.
use super::*;
use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// A status this slow is not worth the wait.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Later ones win when a folder contains several.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Status {
    Untracked,
    Added,
    Renamed,
    Modified,
    Conflict,
}

impl Status {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Untracked => "U",
            Self::Added => "A",
            Self::Renamed => "R",
            Self::Modified => "M",
            Self::Conflict => "!",
        }
    }
    pub fn color(self) -> u32 {
        match self {
            Self::Untracked | Self::Added => 0x2e9e5b,
            Self::Renamed => 0x438bed,
            Self::Modified => 0xd08a1d,
            Self::Conflict => 0xd9464f,
        }
    }
}

pub struct Repo {
    folder: PathBuf,
    /// Changes whenever something is staged, committed or checked out.
    pub data: PathBuf,
    pub branch: String,
    items: HashMap<PathBuf, Status>,
    /// Set if the folder itself is untracked, and everything in it too.
    all: Option<Status>,
}

impl Repo {
    pub fn status(&self, path: &Path) -> Option<Status> {
        self.all.or_else(|| self.items.get(path).copied())
    }
}

#[cfg(target_os = "macos")]
fn program() -> Option<&'static str> {
    // Without developer tools /usr/bin/git only asks to install them.
    [
        "/opt/homebrew/bin/git",
        "/usr/local/bin/git",
        "/Library/Developer/CommandLineTools/usr/bin/git",
        "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
    ]
    .into_iter()
    .find(|path| Path::new(path).is_file())
}

#[cfg(windows)]
fn program() -> Option<&'static str> {
    Some("git.exe")
}

fn run(folder: &Path, args: &[String]) -> Option<Vec<u8>> {
    let mut command = Command::new(program()?);
    command
        .arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        const NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;
    let mut output = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).ok().map(|_| bytes)
    });
    let start = Instant::now();
    let done = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if start.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let bytes = reader.join().ok()??;
    done.then_some(bytes)
}

/// A repository can name programs for Git to run. Merely looking at a folder,
/// perhaps one unpacked from a download, must never start them.
fn overrides(folder: &Path) -> Option<Vec<String>> {
    let list = ["config", "--show-scope", "--name-only", "-z", "--list"].map(String::from);
    let bytes = run(folder, &list)?;
    let mut args = vec!["-c".to_owned(), "core.fsmonitor=false".to_owned()];
    let text = String::from_utf8(bytes).ok()?;
    let mut fields = text.split('\0');
    while let (Some(scope), Some(key)) = (fields.next(), fields.next()) {
        let own = matches!(scope, "local" | "worktree");
        let filter = key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'));
        if let (true, Some((name, _))) = (own, filter) {
            // An equals sign would end the key early and leave the program in place.
            if name.contains('=') {
                return None;
            }
            for setting in ["clean=", "smudge=", "process=", "required=false"] {
                args.push("-c".into());
                args.push(format!("filter.{name}.{setting}"));
            }
        }
    }
    Some(args)
}

/// Where the repository keeps its data. A linked worktree has a file pointing there.
fn data(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    if git.is_dir() {
        return Some(git);
    }
    let text = std::fs::read_to_string(&git).ok()?;
    let path = text.strip_prefix("gitdir:")?.trim();
    Some(root.join(path).components().collect())
}

fn branch(line: &str) -> String {
    let line = line.strip_prefix("No commits yet on ").unwrap_or(line);
    let (names, counts) = line.split_once(" [").unwrap_or((line, ""));
    let mut label = names.split("...").next().unwrap_or(names).to_owned();
    if label == "HEAD (no branch)" {
        label = tr!("Detached HEAD").into();
    }
    for part in counts.trim_end_matches(']').split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            label.push_str(&format!(" ↑{n}"));
        } else if let Some(n) = part.strip_prefix("behind ") {
            label.push_str(&format!(" ↓{n}"));
        }
    }
    label
}

pub fn read(folder: &Path) -> Option<Repo> {
    let root = folder
        .ancestors()
        .find(|path| path.join(".git").symlink_metadata().is_ok())?;
    let data = data(root)?;
    // Inside .git itself there is nothing to report.
    if folder.starts_with(&data) {
        return None;
    }
    let mut args = overrides(folder)?;
    args.extend(
        [
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=normal",
            // Submodules have settings of their own, so do not look inside.
            "--ignore-submodules=dirty",
            "--",
            ".",
        ]
        .map(String::from),
    );
    let bytes = run(folder, &args)?;
    let mut repo = Repo {
        folder: folder.to_owned(),
        data,
        branch: String::new(),
        items: HashMap::new(),
        all: None,
    };
    let mut records = bytes.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        let Some((code, name)) = record.split_at_checked(3) else {
            continue;
        };
        if code == b"## " {
            repo.branch = branch(&String::from_utf8_lossy(name));
            continue;
        }
        let status = match (code[0], code[1]) {
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => Status::Conflict,
            (b'?', _) => Status::Untracked,
            (b'R' | b'C', _) => {
                // The old name follows as its own record.
                records.next();
                Status::Renamed
            }
            (b'A', _) => Status::Added,
            _ => Status::Modified,
        };
        #[cfg(unix)]
        let name: &std::ffi::OsStr = std::os::unix::ffi::OsStrExt::from_bytes(name);
        #[cfg(windows)]
        let name = String::from_utf8_lossy(name).into_owned();
        // Rebuilding drops the slash Git puts after a folder.
        let path: PathBuf = root.join(name).components().collect();
        if folder.starts_with(&path) {
            repo.all = Some(status);
            continue;
        }
        for path in path.ancestors().take_while(|path| *path != folder) {
            let known = repo.items.entry(path.to_owned()).or_insert(status);
            *known = status.max(*known);
        }
    }
    Some(repo)
}

impl Browser {
    /// The repository of the open folder, if its status is known.
    pub(super) fn repo(&self, tab: usize) -> Option<&Repo> {
        let page = &self.tabs[tab];
        page.git
            .as_ref()
            .filter(|repo| repo.folder == page.tab.path)
    }

    pub(super) fn read_git(&mut self, index: usize, cx: &mut Context<Self>) {
        let page = &mut self.tabs[index];
        if page.git_reading.is_some() {
            page.git_again = true;
            return;
        }
        let folder = page.tab.path.clone();
        page.git_reading = Some(folder.clone());
        page.git_again = false;
        let task = cx.background_executor().spawn({
            let folder = folder.clone();
            async move { read(&folder) }
        });
        cx.spawn(async move |weak, cx| {
            let repo = task.await;
            let _ = weak.update(cx, |this, cx| {
                let reading = |page: &Page| page.git_reading.as_ref() == Some(&folder);
                let Some(index) = this.tabs.iter().position(reading) else {
                    return;
                };
                let page = &mut this.tabs[index];
                page.git_reading = None;
                if page.tab.path == folder {
                    page.git = repo;
                }
                if page.git_again || page.tab.path != folder {
                    this.read_git(index, cx);
                }
                this.sync_watcher();
                cx.notify();
            });
        })
        .detach();
    }
}

#[core::prelude::v1::test]
fn changes_mark_their_folders_and_never_run_programs_from_the_repository() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let trap = root.join("trap");
    let git = |args: &[&str]| {
        let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
        run(&root, &args)
    };
    if git(&["init", "-b", "main"]).is_none() {
        return Ok(()); // No Git on this machine.
    }
    std::fs::create_dir_all(root.join("src/deep"))?;
    std::fs::write(root.join("src/deep/a.txt"), "one")?;
    std::fs::write(root.join(".gitattributes"), "*.txt filter=evil\n")?;
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.com",
        "commit",
        "-m",
        "x",
    ]);
    let program = format!("touch '{}'", trap.display());
    git(&["config", "filter.evil.clean", &program]);
    git(&["config", "core.fsmonitor", &program]);
    std::fs::write(root.join("src/deep/a.txt"), "changed")?;
    std::fs::write(root.join("new.txt"), "")?;
    let repo = read(&root).expect("a repository");
    assert_eq!(repo.branch, "main");
    assert_eq!(repo.status(&root.join("src")), Some(Status::Modified));
    assert_eq!(repo.status(&root.join("new.txt")), Some(Status::Untracked));
    assert_eq!(repo.status(&root.join(".gitattributes")), None);
    assert!(!trap.exists());
    Ok(())
}

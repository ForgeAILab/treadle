use super::Config;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

const MAX_OUTPUT: usize = 4_000_000;
const MAX_FILE: usize = 1_000_000;
const MAX_PATHS: usize = 200;
const MAX_HUNKS: usize = 1024;
/// Each Git command's limit. Tests use the shared wait budget, so a busy
/// machine slows a test without timing it out.
#[cfg(not(test))]
const DEADLINE: Duration = Duration::from_secs(2);
#[cfg(test)]
const DEADLINE: Duration = crate::test_wait::LIMIT;
static NEXT: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub base: String,
    pub head: String,
    pub dirty: u64,
}

#[derive(Clone, Debug)]
pub struct Probe {
    pub key: Key,
    path: PathBuf,
    base_ref: String,
    branch: String,
    dirty: Vec<String>,
}

#[derive(Debug)]
struct Objects(PathBuf);

impl Drop for Objects {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub key: Key,
    pub files: BTreeMap<String, Vec<Edit>>,
    pub dirty: bool,
    pub bytes: usize,
    pub revision: String,
    git: Git,
    _objects: Arc<Objects>,
}

impl Snapshot {
    pub fn regions(&self) -> Vec<(String, Option<String>)> {
        let mut regions = BTreeSet::new();
        for (path, edits) in &self.files {
            regions.insert((path.clone(), None));
            for edit in edits {
                if let Some(function) = &edit.function {
                    regions.insert((path.clone(), Some(function.clone())));
                }
            }
        }
        regions.into_iter().collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    old: u32,
    count: u32,
    new: u32,
    added: u32,
    function: Option<String>,
    removed: Vec<String>,
    inserted: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Unknown,
    Clean,
    Hunks,
    MergeTree,
}

pub fn candidate_overlap(left: &Snapshot, right: &Snapshot) -> Option<Overlap> {
    let paths: Vec<_> = left
        .files
        .keys()
        .filter(|path| right.files.contains_key(*path))
        .cloned()
        .collect();
    if paths.is_empty() {
        return None;
    }
    let risks = paths
        .iter()
        .map(|path| (path.clone(), Risk::Unknown))
        .collect();
    Some(Overlap {
        risk: Risk::Unknown,
        left: locations(left, &paths, &risks),
        right: locations(right, &paths, &risks),
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub path: String,
    pub function: Option<String>,
    pub line: u32,
    pub summary: String,
    pub risk: Risk,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overlap {
    pub risk: Risk,
    pub left: Vec<Location>,
    pub right: Vec<Location>,
}

#[derive(Clone, Debug)]
struct Git {
    path: PathBuf,
    objects: Option<PathBuf>,
    alternates: Vec<PathBuf>,
    index: Option<PathBuf>,
    filters: Vec<String>,
    config_stamp: u64,
    merge_default: Option<String>,
}

async fn limited(reader: impl AsyncRead + Unpin, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(bytes.len() <= limit, "overlap check output limit reached");
    Ok(bytes)
}

impl Git {
    fn at(path: &Path) -> Self {
        Self {
            path: path.into(),
            objects: None,
            alternates: Vec::new(),
            index: None,
            filters: Vec::new(),
            config_stamp: 0,
            merge_default: None,
        }
    }

    async fn prepare(path: &Path) -> Result<Self> {
        let mut git = Self::at(path);
        let output = git
            .run(&[
                "config",
                "--null",
                "--get-regexp",
                r"^(filter\..*\.(clean|process|required)|merge\.default)$",
            ])
            .await?;
        ensure!(
            matches!(output.status.code(), Some(0 | 1)),
            "cannot read Git filter configuration"
        );
        let mut stamp = DefaultHasher::new();
        output.stdout.hash(&mut stamp);
        git.config_stamp = stamp.finish();
        for record in names(&output.stdout)? {
            let (key, value) = record
                .split_once('\n')
                .context("invalid Git configuration entry")?;
            if key == "merge.default" {
                git.merge_default = Some(value.into());
            } else {
                git.filters.push(format!(
                    "{key}={}",
                    if key.ends_with(".required") {
                        "false"
                    } else {
                        ""
                    }
                ));
            }
        }
        Ok(git)
    }

    async fn run(&self, args: &[&str]) -> Result<Output> {
        let mut command = tokio::process::Command::new("git");
        command
            .args([
                "--literal-pathspecs",
                "-c",
                "core.quotePath=false",
                "-c",
                "core.fsmonitor=false",
            ])
            .current_dir(&self.path)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for filter in &self.filters {
            command.arg("-c").arg(filter);
        }
        command.args(args);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.as_std_mut().process_group(0);
        }
        if let Some(index) = &self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        if let Some(objects) = &self.objects {
            command.env("GIT_OBJECT_DIRECTORY", objects);
        }
        if !self.alternates.is_empty() {
            command.env(
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                std::env::join_paths(&self.alternates)?,
            );
        }
        let mut child = command.spawn()?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let result = tokio::time::timeout(DEADLINE, async {
            let (stdout, stderr) =
                tokio::try_join!(limited(stdout, MAX_OUTPUT), limited(stderr, 16_000))?;
            let status = child.wait().await?;
            Ok::<_, anyhow::Error>(Output {
                stdout,
                stderr,
                status,
            })
        })
        .await;
        match result {
            Ok(Ok(output)) => Ok(output),
            other => {
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    // The command owns this process group, including Git's helpers.
                    unsafe {
                        libc::kill(-(pid as i32), libc::SIGKILL);
                    }
                }
                let _ = child.kill().await;
                let _ = child.wait().await;
                match other {
                    Ok(Err(error)) => Err(error),
                    _ => bail!("overlap check timed out"),
                }
            }
        }
    }

    async fn bytes(&self, args: &[&str]) -> Result<Vec<u8>> {
        let output = self.run(args).await?;
        ensure!(
            output.status.success(),
            "Git overlap check failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(output.stdout)
    }

    async fn text(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8(self.bytes(args).await?)?
            .trim()
            .to_owned())
    }

    async fn check_attributes(&self, attribute: &str, paths: &[String]) -> Result<()> {
        if attribute == "merge"
            && let Some(driver) = &self.merge_default
        {
            ensure!(
                matches!(driver.as_str(), "text" | "binary" | "union"),
                "overlap check requires external default Git merge driver"
            );
        }
        let mut args = vec!["check-attr", "-z", attribute, "--"];
        args.extend(paths.iter().map(String::as_str));
        let values = names(&self.bytes(&args).await?)?;
        for entry in values.chunks_exact(3) {
            let built_in = matches!(entry[2].as_str(), "unspecified" | "unset")
                || attribute == "merge"
                    && matches!(entry[2].as_str(), "set" | "text" | "binary" | "union");
            ensure!(
                built_in,
                "overlap check requires external Git {attribute} driver for {}",
                entry[0]
            );
        }
        Ok(())
    }

    async fn patch(
        &self,
        base: &str,
        tip: &str,
        paths: &[String],
    ) -> Result<BTreeMap<String, Vec<Edit>>> {
        if base == tip || paths.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-color",
            "-U0",
            base,
            tip,
            "--",
        ];
        args.extend(paths.iter().map(String::as_str));
        parse_patch(&self.bytes(&args).await?)
    }
}

fn eligible(config: &Config, path: &str) -> bool {
    !path
        .split('/')
        .any(|part| matches!(part, ".treadle" | ".git"))
        && !crate::path_ownership::matches(&config.ignore, path)
}

fn names(bytes: &[u8]) -> Result<Vec<String>> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| Ok(std::str::from_utf8(path)?.to_owned()))
        .collect()
}

pub async fn probe(path: &Path, base_ref: &str, branch: &str, config: &Config) -> Result<Probe> {
    let path = path.canonicalize()?;
    let git = Git::prepare(&path).await?;
    ensure!(
        PathBuf::from(git.text(&["rev-parse", "--show-toplevel"]).await?).canonicalize()? == path,
        "path is not a workspace root"
    );
    ensure!(
        git.text(&["symbolic-ref", "--quiet", "HEAD"]).await? == format!("refs/heads/{branch}"),
        "workspace branch changed"
    );
    let head = git
        .text(&["rev-parse", "--verify", "HEAD^{commit}"])
        .await?;
    let base = git
        .text(&[
            "rev-parse",
            "--verify",
            &format!("refs/heads/{base_ref}^{{commit}}"),
        ])
        .await?;
    let status = git
        .bytes(&["status", "--porcelain=v1", "--untracked-files=all", "-z"])
        .await?;
    let mut records = status.split(|byte| *byte == 0);
    let mut dirty = BTreeSet::new();
    let mut hash = DefaultHasher::new();
    git.config_stamp.hash(&mut hash);
    while let Some(record) = records.next().filter(|record| !record.is_empty()) {
        ensure!(record.len() >= 4, "invalid Git status record");
        let code = &record[..2];
        ensure!(
            !code.contains(&b'U') && code != b"AA" && code != b"DD",
            "workspace has unresolved merge entries"
        );
        let file = std::str::from_utf8(&record[3..])?;
        if eligible(config, file) {
            (file, code).hash(&mut hash);
            dirty.insert(file.to_owned());
        }
        if code.contains(&b'R') || code.contains(&b'C') {
            let old = std::str::from_utf8(records.next().context("missing rename source")?)?;
            if eligible(config, old) {
                dirty.insert(old.to_owned());
            }
        }
    }
    ensure!(
        dirty.len() <= MAX_PATHS,
        "overlap check changed-path limit reached"
    );
    let mut total = 0;
    for file in &dirty {
        file.hash(&mut hash);
        let mut full = path.clone();
        let components: Vec<_> = Path::new(file).components().collect();
        for (index, component) in components.iter().enumerate() {
            let Component::Normal(component) = component else {
                bail!("invalid workspace path")
            };
            full.push(component);
            if index + 1 < components.len() {
                match std::fs::symlink_metadata(&full) {
                    Ok(metadata) => {
                        ensure!(!metadata.is_symlink(), "workspace path traverses a symlink")
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        match std::fs::symlink_metadata(&full) {
            Ok(metadata) => {
                metadata.len().hash(&mut hash);
                metadata.modified()?.hash(&mut hash);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    (
                        metadata.ctime(),
                        metadata.ctime_nsec(),
                        metadata.mode(),
                        metadata.ino(),
                    )
                        .hash(&mut hash);
                }
                let bytes = if metadata.is_symlink() {
                    std::fs::read_link(&full)?
                        .as_os_str()
                        .as_encoded_bytes()
                        .to_vec()
                } else {
                    ensure!(metadata.is_file(), "unsupported changed workspace entry");
                    ensure!(
                        metadata.len() <= MAX_FILE as u64,
                        "overlap check file-size limit reached: {file}"
                    );
                    use std::io::Read;
                    let mut bytes = Vec::new();
                    std::fs::File::open(&full)?
                        .take(MAX_FILE as u64 + 1)
                        .read_to_end(&mut bytes)?;
                    ensure!(
                        bytes.len() <= MAX_FILE,
                        "overlap check file-size limit reached: {file}"
                    );
                    bytes
                };
                total += bytes.len();
                ensure!(total <= MAX_OUTPUT, "overlap check content limit reached");
                bytes.hash(&mut hash);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0_u8.hash(&mut hash),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Probe {
        key: Key {
            base,
            head,
            dirty: hash.finish(),
        },
        path,
        base_ref: base_ref.into(),
        branch: branch.into(),
        dirty: dirty.into_iter().collect(),
    })
}

pub async fn capture(probe: &Probe, config: &Config) -> Result<Snapshot> {
    let mut git = Git::prepare(&probe.path).await?;
    let common_dir = PathBuf::from(
        git.text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .await?,
    );
    let objects = Arc::new(Objects(std::env::temp_dir().join(format!(
        "treadle-collision-{}-{}-{}",
        std::process::id(),
        crate::model::now_ms(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))));
    let mut directory = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory.create(&objects.0)?;
    let store = objects.0.join("objects");
    std::fs::create_dir(&store)?;
    git.objects = Some(store);
    git.alternates = vec![common_dir.join("objects")];
    git.index = Some(objects.0.join("index"));
    let mut revision = probe.key.head.clone();
    if !probe.dirty.is_empty() {
        git.check_attributes("filter", &probe.dirty).await?;
        git.bytes(&["read-tree", &probe.key.head]).await?;
        let mut args = vec!["ls-tree", "-r", "--name-only", "-z", &probe.key.head, "--"];
        args.extend(probe.dirty.iter().map(String::as_str));
        let tracked: BTreeSet<_> = names(&git.bytes(&args).await?)?.into_iter().collect();
        let mut args = vec!["add", "-f", "-A", "--"];
        args.extend(
            probe
                .dirty
                .iter()
                .filter(|path| {
                    tracked.contains(*path)
                        || std::fs::symlink_metadata(probe.path.join(path)).is_ok()
                })
                .map(String::as_str),
        );
        if args.len() > 4 {
            git.bytes(&args).await?;
        }
        let tree = git.text(&["write-tree"]).await?;
        revision = git
            .text(&[
                "-c",
                "user.name=Treadle collision snapshot",
                "-c",
                "user.email=collision@treadle.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit-tree",
                &tree,
                "-p",
                &probe.key.head,
                "-m",
                "Temporary collision snapshot",
            ])
            .await?;
    }
    let own_base = git
        .text(&["merge-base", &probe.key.base, &probe.key.head])
        .await?;
    let mut files = names(
        &git.bytes(&[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            &own_base,
            &revision,
        ])
        .await?,
    )?;
    files.retain(|file| eligible(config, file));
    ensure!(
        files.len() <= MAX_PATHS,
        "overlap check changed-path limit reached"
    );
    let mut edits = git.patch(&own_base, &revision, &files).await?;
    for file in files {
        edits.entry(file).or_default();
    }
    ensure!(
        self::probe(&probe.path, &probe.base_ref, &probe.branch, config)
            .await?
            .key
            == probe.key,
        "workspace changed during overlap capture"
    );
    let bytes = edits
        .iter()
        .map(|(path, changes)| {
            path.capacity()
                + 64
                + changes.capacity() * std::mem::size_of::<Edit>()
                + changes
                    .iter()
                    .map(|edit| {
                        (edit.removed.capacity() + edit.inserted.capacity())
                            * std::mem::size_of::<String>()
                            + edit
                                .removed
                                .iter()
                                .chain(&edit.inserted)
                                .map(String::capacity)
                                .sum::<usize>()
                            + edit.function.as_ref().map_or(0, String::capacity)
                    })
                    .sum::<usize>()
        })
        .sum();
    Ok(Snapshot {
        key: probe.key.clone(),
        files: edits,
        dirty: !probe.dirty.is_empty(),
        bytes,
        revision,
        git,
        _objects: objects,
    })
}

pub async fn compare(left: &Snapshot, right: &Snapshot) -> Result<Option<Overlap>> {
    let paths: Vec<_> = left
        .files
        .keys()
        .filter(|path| right.files.contains_key(*path))
        .cloned()
        .collect();
    if paths.is_empty() {
        return Ok(None);
    }
    let mut git = left.git.clone();
    git.alternates.extend(right.git.objects.iter().cloned());
    git.alternates.extend(right.git.alternates.iter().cloned());
    git.check_attributes("merge", &paths).await?;
    right.git.check_attributes("merge", &paths).await?;
    let output = git
        .run(&[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "-z",
            "--messages",
            &left.revision,
            &right.revision,
        ])
        .await?;
    ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "Git overlap merge check failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let conflicts: BTreeSet<_> = if output.status.success() {
        BTreeSet::new()
    } else {
        output
            .stdout
            .split(|byte| *byte == 0)
            .skip(1)
            .take_while(|part| !part.is_empty())
            .map(|path| String::from_utf8(path.to_vec()))
            .collect::<std::result::Result<_, _>>()?
    };
    let risk = if paths.iter().any(|path| conflicts.contains(path)) {
        Risk::MergeTree
    } else {
        Risk::Clean
    };
    let risks = paths
        .iter()
        .map(|path| {
            (
                path.clone(),
                if conflicts.contains(path) {
                    Risk::MergeTree
                } else {
                    Risk::Clean
                },
            )
        })
        .collect();
    Ok(Some(Overlap {
        risk,
        left: locations(left, &paths, &risks),
        right: locations(right, &paths, &risks),
    }))
}

fn locations(
    snapshot: &Snapshot,
    paths: &[String],
    risks: &BTreeMap<String, Risk>,
) -> Vec<Location> {
    paths
        .iter()
        .flat_map(|path| {
            let edits = &snapshot.files[path];
            if edits.is_empty() {
                return vec![Location {
                    path: path.clone(),
                    function: None,
                    line: 0,
                    summary: "Binary, mode or path change".into(),
                    risk: risks[path],
                }];
            }
            edits
                .iter()
                .map(|edit| {
                    let excerpt = |lines: &[String]| {
                        lines
                            .iter()
                            .filter(|line| !line.trim().is_empty())
                            .take(2)
                            .map(|line| line.trim().chars().take(160).collect::<String>())
                            .collect::<Vec<_>>()
                            .join("; ")
                    };
                    Location {
                        path: path.clone(),
                        function: edit.function.clone(),
                        line: edit.new.max(1),
                        summary: format!(
                            "+{}/-{}; removed: {}; added: {}",
                            edit.added,
                            edit.count,
                            excerpt(&edit.removed),
                            excerpt(&edit.inserted)
                        ),
                        risk: risks[path],
                    }
                })
                .collect()
        })
        .collect()
}

fn unquote(path: &str) -> Result<String> {
    if !path.starts_with('"') {
        return Ok(path.into());
    }
    let mut output = Vec::new();
    let mut bytes = path.trim_matches('"').bytes().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            output.push(byte);
            continue;
        }
        let escaped = bytes.next().context("truncated Git path escape")?;
        if matches!(escaped, b'0'..=b'7') {
            let mut value = u16::from(escaped - b'0');
            for _ in 0..2 {
                let byte = bytes.next().context("truncated octal path escape")?;
                ensure!(matches!(byte, b'0'..=b'7'), "invalid octal path escape");
                value = value * 8 + u16::from(byte - b'0');
            }
            output.push(u8::try_from(value)?);
        } else {
            output.push(match escaped {
                b't' => b'\t',
                b'n' => b'\n',
                b'r' => b'\r',
                b'b' => 8,
                b'f' => 12,
                b'v' => 11,
                b'a' => 7,
                other => other,
            });
        }
    }
    Ok(String::from_utf8(output)?)
}

fn parse_patch(bytes: &[u8]) -> Result<BTreeMap<String, Vec<Edit>>> {
    let text = std::str::from_utf8(bytes)?;
    let mut result: BTreeMap<String, Vec<Edit>> = BTreeMap::new();
    let header = regex::Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$")?;
    let function = regex::Regex::new(
        r"^\s*(?:(?:pub(?:\([^)]*\))?|async|unsafe|const|export|default)\s+)*(?:fn|def|function|func)\s+(?:r#)?([\p{L}_]\w*)\s*[<(]",
    )?;
    let mut old = String::new();
    let mut path = String::new();
    let mut in_hunk = false;
    let mut hunks = 0;
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            path.clear();
            in_hunk = false;
        }
        if !in_hunk && let Some(value) = line.strip_prefix("--- ") {
            old = unquote(value)?.strip_prefix("a/").unwrap_or("").into();
        }
        if !in_hunk && let Some(value) = line.strip_prefix("+++ ") {
            let value = unquote(value)?;
            path = if value == "/dev/null" {
                old.clone()
            } else {
                value.strip_prefix("b/").unwrap_or("").into()
            };
        }
        if let Some(capture) = header.captures(line) {
            hunks += 1;
            ensure!(hunks <= MAX_HUNKS, "overlap check hunk limit reached");
            in_hunk = true;
            ensure!(!path.is_empty(), "patch has no path");
            result.entry(path.clone()).or_default().push(Edit {
                old: capture[1].parse()?,
                count: capture.get(2).map_or(Ok(1), |v| v.as_str().parse())?,
                new: capture[3].parse()?,
                added: capture.get(4).map_or(Ok(1), |v| v.as_str().parse())?,
                function: function
                    .captures(&capture[5])
                    .filter(|name| name[1].chars().take(129).count() <= 128)
                    .map(|name| name[1].to_owned()),
                removed: Vec::new(),
                inserted: Vec::new(),
            });
        } else if let Some(edit) = result.get_mut(&path).and_then(|edits| edits.last_mut()) {
            if let Some(value) = line.strip_prefix('-') {
                edit.removed.push(value.into());
            }
            if let Some(value) = line.strip_prefix('+') {
                edit.inserted.push(value.into());
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests;

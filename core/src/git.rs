use std::{
    ffi::OsString,
    io::Read,
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepo {
    pub git_dir: PathBuf,
    pub work_tree: PathBuf,
}

impl GitRepo {
    pub fn new(git_dir: impl Into<PathBuf>, work_tree: impl Into<PathBuf>) -> Self {
        Self {
            git_dir: git_dir.into(),
            work_tree: work_tree.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: ExitStatus,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.status.success()
    }
    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

#[derive(Debug, Error)]
pub enum GitError {
    #[error("could not start git: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("git command timed out after {0:?}")]
    Timeout(Duration),
    #[error("git command cancelled")]
    Cancelled,
    #[error("git exited with status {code}: {stderr}")]
    Failed { code: String, stderr: String },
    #[error("invalid git output: {0}")]
    Parse(String),
}

#[derive(Debug, Clone)]
pub struct GitRunner {
    executable: PathBuf,
    dry_run: bool,
}

impl Default for GitRunner {
    fn default() -> Self {
        Self::new("git", false)
    }
}

impl GitRunner {
    pub fn new(executable: impl Into<PathBuf>, dry_run: bool) -> Self {
        Self {
            executable: executable.into(),
            dry_run,
        }
    }

    pub fn executable(&self) -> &std::path::Path {
        &self.executable
    }

    pub fn version(&self) -> Result<GitOutput, GitError> {
        self.run(&["--version"], Duration::from_secs(5), None)
    }

    pub fn run(
        &self,
        args: &[&str],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<GitOutput, GitError> {
        self.run_os(
            args.iter().map(OsString::from).collect(),
            None,
            timeout,
            cancel,
            None,
        )
    }

    pub fn run_in(
        &self,
        repo: &GitRepo,
        args: &[&str],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<GitOutput, GitError> {
        self.run_os(
            args.iter().map(OsString::from).collect(),
            Some(repo),
            timeout,
            cancel,
            None,
        )
    }

    /// Runs a command while forwarding stderr progress records to `on_progress`.
    /// The callback is invoked off the UI thread by the caller's worker task.
    pub fn run_streaming<F>(
        &self,
        repo: Option<&GitRepo>,
        args: &[&str],
        timeout: Duration,
        cancel: Option<&AtomicBool>,
        mut on_progress: F,
    ) -> Result<GitOutput, GitError>
    where
        F: FnMut(String),
    {
        self.run_os(
            args.iter().map(OsString::from).collect(),
            repo,
            timeout,
            cancel,
            Some(&mut on_progress),
        )
    }

    fn run_os(
        &self,
        args: Vec<OsString>,
        repo: Option<&GitRepo>,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
        mut progress: Option<&mut dyn FnMut(String)>,
    ) -> Result<GitOutput, GitError> {
        let mut command = Command::new(&self.executable);
        command.arg("--no-pager");
        if let Some(repo) = repo {
            command.arg(format!("--git-dir={}", repo.git_dir.display()));
            command.arg(format!("--work-tree={}", repo.work_tree.display()));
        }
        command
            .args(&args)
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0");
        let rendered = command_line(&self.executable, repo, &args);
        info!(command = %rendered, "running git command");
        if self.dry_run {
            println!("{rendered}");
            return Ok(GitOutput {
                stdout: Vec::new(),
                stderr: Vec::new(),
                status: success_status()?,
            });
        }
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
        let out_tx = tx.clone();
        let out_thread = thread::spawn(move || read_stream(stdout, false, out_tx));
        let err_thread = thread::spawn(move || read_stream(stderr, true, tx));
        let started = Instant::now();
        let mut out = Vec::new();
        let mut err = Vec::new();
        loop {
            while let Ok((is_stderr, chunk)) = rx.try_recv() {
                if is_stderr {
                    if let Some(callback) = progress.as_deref_mut() {
                        for line in split_progress(&chunk) {
                            callback(line);
                        }
                    }
                    err.extend_from_slice(&chunk);
                } else {
                    out.extend_from_slice(&chunk);
                }
            }
            if let Some(flag) = cancel {
                if flag.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(GitError::Cancelled);
                }
            }
            if started.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_thread.join();
                let _ = err_thread.join();
                return Err(GitError::Timeout(timeout));
            }
            if let Some(status) = child.try_wait()? {
                let _ = out_thread.join();
                let _ = err_thread.join();
                while let Ok((is_stderr, chunk)) = rx.try_recv() {
                    if is_stderr {
                        if let Some(callback) = progress.as_deref_mut() {
                            for line in split_progress(&chunk) {
                                callback(line);
                            }
                        }
                        err.extend_from_slice(&chunk);
                    } else {
                        out.extend_from_slice(&chunk);
                    }
                }
                return Ok(GitOutput {
                    stdout: out,
                    stderr: err,
                    status,
                });
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn run_checked(
        &self,
        repo: Option<&GitRepo>,
        args: &[&str],
        timeout: Duration,
    ) -> Result<GitOutput, GitError> {
        let result = match repo {
            Some(repo) => self.run_in(repo, args, timeout, None)?,
            None => self.run(args, timeout, None)?,
        };
        if result.success() {
            Ok(result)
        } else {
            Err(GitError::Failed {
                code: result
                    .status
                    .code()
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "signal".into()),
                stderr: redact_text(&result.stderr_lossy()),
            })
        }
    }
}

fn read_stream<R: Read + Send + 'static>(
    mut reader: R,
    is_stderr: bool,
    tx: mpsc::Sender<(bool, Vec<u8>)>,
) {
    let mut buffer = [0_u8; 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(length) => {
                if tx.send((is_stderr, buffer[..length].to_vec())).is_err() {
                    break;
                }
            }
        }
    }
}

fn split_progress(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split(['\r', '\n'])
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

fn command_line(executable: &std::path::Path, repo: Option<&GitRepo>, args: &[OsString]) -> String {
    let mut parts = vec![executable.display().to_string(), "--no-pager".into()];
    if let Some(repo) = repo {
        parts.push(format!("--git-dir={}", repo.git_dir.display()));
        parts.push(format!("--work-tree={}", repo.work_tree.display()));
    }
    let mut redact_next = false;
    for arg in args {
        let value = arg.to_string_lossy();
        if redact_next {
            parts.push("[REDACTED]".into());
            redact_next = false;
            continue;
        }
        let lower = value.to_ascii_lowercase();
        if lower == "--token" || lower == "--password" || lower == "--oauth-token" {
            parts.push(value.into_owned());
            redact_next = true;
        } else if lower.contains("token=")
            || lower.contains("password=")
            || lower.contains("authorization:")
            || lower.starts_with("https://") && lower.contains('@')
            || ["ghp_", "gho_", "ghs_", "ghr_", "github_pat_"]
                .iter()
                .any(|prefix| lower.starts_with(prefix))
        {
            parts.push("[REDACTED]".into());
        } else {
            parts.push(shell_quote(&value));
        }
    }
    parts.join(" ")
}

fn redact_text(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for (index, word) in input.split_whitespace().enumerate() {
        if index > 0 {
            output.push(' ');
        }
        let lower = word.to_ascii_lowercase();
        if lower.contains("token=")
            || lower.contains("password=")
            || lower.contains("authorization:")
            || ["ghp_", "gho_", "ghs_", "ghr_", "github_pat_"]
                .iter()
                .any(|prefix| lower.contains(prefix))
            || lower.contains("https://") && lower.contains('@')
        {
            output.push_str("[REDACTED]");
        } else {
            output.push_str(word);
        }
    }
    output
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-._/:=@".contains(c))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn success_status() -> Result<ExitStatus, GitError> {
    use std::os::unix::process::ExitStatusExt;
    Ok(ExitStatus::from_raw(0))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusSummary {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub entries: Vec<StatusEntry>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    pub kind: char,
    pub path: String,
    pub original_path: Option<String>,
}

/// Parses `git status --porcelain=v2 -z --branch`; filenames remain byte-safe via lossy decoding.
pub fn parse_status_v2(data: &[u8]) -> Result<StatusSummary, GitError> {
    let records: Vec<&[u8]> = data.split(|b| *b == 0).filter(|r| !r.is_empty()).collect();
    let mut summary = StatusSummary::default();
    let mut i = 0;
    while i < records.len() {
        let rec = records[i];
        if rec.starts_with(b"# branch.head ") {
            summary.branch = Some(String::from_utf8_lossy(&rec[14..]).into_owned());
        } else if rec.starts_with(b"# branch.upstream ") {
            summary.upstream = Some(String::from_utf8_lossy(&rec[18..]).into_owned());
        } else if rec.starts_with(b"# branch.ab ") {
            let text = String::from_utf8_lossy(&rec[12..]);
            for part in text.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    summary.ahead = n.parse().unwrap_or(0);
                }
                if let Some(n) = part.strip_prefix('-') {
                    summary.behind = n.parse().unwrap_or(0);
                }
            }
        } else if rec.starts_with(b"1 ") || rec.starts_with(b"2 ") || rec.starts_with(b"u ") {
            let fields: Vec<&[u8]> = rec
                .splitn(
                    if rec.starts_with(b"2 ") {
                        10
                    } else if rec.starts_with(b"u ") {
                        11
                    } else {
                        9
                    },
                    |b| *b == b' ',
                )
                .collect();
            if let Some(path) = fields.last() {
                let kind = match rec[0] {
                    b'1' => '1',
                    b'2' => '2',
                    _ => 'u',
                };
                let original_path = if kind == '2' {
                    i += 1;
                    records
                        .get(i)
                        .map(|p| String::from_utf8_lossy(p).into_owned())
                } else {
                    None
                };
                summary.entries.push(StatusEntry {
                    kind,
                    path: String::from_utf8_lossy(path).into_owned(),
                    original_path,
                });
            }
        } else if rec.starts_with(b"? ") || rec.starts_with(b"! ") {
            summary.entries.push(StatusEntry {
                kind: rec[0] as char,
                path: String::from_utf8_lossy(&rec[2..]).into_owned(),
                original_path: None,
            });
        } else if !rec.starts_with(b"# ") {
            return Err(GitError::Parse(format!(
                "unrecognized porcelain-v2 record: {}",
                String::from_utf8_lossy(rec)
            )));
        }
        i += 1;
    }
    Ok(summary)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRecord {
    pub object_id: String,
    pub name: String,
    pub upstream: String,
    pub subject: String,
}
/// Parse line records emitted by `for-each-ref --format=%(objectname)%09%(refname:short)%09%(upstream:short)%09%(subject)`.
pub fn parse_for_each_ref(data: &[u8]) -> Result<Vec<RefRecord>, GitError> {
    String::from_utf8_lossy(data)
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let f: Vec<&str> = line.splitn(4, '\t').collect();
            if f.len() != 4 {
                return Err(GitError::Parse("malformed for-each-ref record".into()));
            }
            Ok(RefRecord {
                object_id: f[0].into(),
                name: f[1].into(),
                upstream: f[2].into(),
                subject: f[3].into(),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRecord {
    pub hash: String,
    pub author: String,
    pub timestamp: i64,
    pub subject: String,
}
/// Parse `git log --format=%H%x1f%an%x1f%at%x1f%s -z` output.
pub fn parse_log(data: &[u8]) -> Result<Vec<LogRecord>, GitError> {
    data.split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .map(|record| {
            let fields: Vec<&[u8]> = record.splitn(4, |b| *b == 0x1f).collect();
            if fields.len() != 4 {
                return Err(GitError::Parse("malformed git log record".into()));
            }
            let timestamp = String::from_utf8_lossy(fields[2])
                .parse()
                .map_err(|_| GitError::Parse("invalid git log timestamp".into()))?;
            Ok(LogRecord {
                hash: String::from_utf8_lossy(fields[0]).into_owned(),
                author: String::from_utf8_lossy(fields[1]).into_owned(),
                timestamp,
                subject: String::from_utf8_lossy(fields[3]).into_owned(),
            })
        })
        .collect()
}

pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let version = text
        .trim()
        .strip_prefix("git version ")?
        .split_whitespace()
        .next()?;
    let mut parts = version.split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts
            .next()
            .unwrap_or("0")
            .split('-')
            .next()?
            .parse()
            .ok()?,
    ))
}

pub fn supports_required_git(text: &str) -> bool {
    parse_version(text).is_some_and(|v| v >= (2, 30, 0))
}

pub fn explain_failure(_error: &GitError) {
    warn!("git operation failed; details withheld from logs");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_v2_branch_and_files() {
        let bytes = b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0? untracked.txt\0";
        let status = parse_status_v2(bytes).unwrap();
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.ahead, status.behind), (2, 1));
        assert_eq!(status.entries[0].path, "untracked.txt");
    }

    #[test]
    fn parses_refs_and_log_custom_records() {
        let refs = parse_for_each_ref(b"abc\tmain\torigin/main\tFirst commit\n").unwrap();
        assert_eq!(refs[0].name, "main");
        let log = parse_log(b"abc\x1fAda\x1f1700000000\x1fHello\0").unwrap();
        assert_eq!(log[0].author, "Ada");
        assert_eq!(log[0].timestamp, 1700000000);
    }

    #[test]
    fn checks_git_minimum_version() {
        assert!(supports_required_git("git version 2.30.0"));
        assert!(!supports_required_git("git version 2.29.9"));
        assert!(supports_required_git("git version 2.46.1.windows.1"));
    }

    #[test]
    fn stderr_redaction_hides_credential_material() {
        let safe = redact_text("fatal https://user:secret@github.com/o/r token=abc123");
        assert!(!safe.contains("secret"));
        assert!(!safe.contains("abc123"));
    }

    #[test]
    fn command_redaction_does_not_echo_token_value() {
        let args = vec![
            OsString::from("push"),
            OsString::from("--token"),
            OsString::from("private-value"),
        ];
        let rendered = command_line(std::path::Path::new("git"), None, &args);
        assert!(!rendered.contains("private-value"));
    }
}

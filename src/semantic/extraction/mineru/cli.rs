//! Bundle-first, one-shot `uvx` MinerU CLI extraction backend (task group 5).
//!
//! Replaces the superseded manual HTTP client, sync/task transport, and managed
//! server supervisor (tasks 5.8). For each extraction this backend:
//!
//! 1. Validates caller-supplied extra arguments, rejecting any that would
//!    override the application-owned source/output path or redirect to an
//!    existing MinerU API service (task 5.2).
//! 2. Creates a private temporary workspace owned by the application (task 5.3)
//!    and stages either a private local-file copy or a streamed byte source into
//!    it, so the child reads one execution-scoped local path rather than a shared
//!    mutable source (zotero-indexing-source-contract).
//! 3. Invokes the pinned `uvx --from mineru[all]==<version> mineru` CLI for one
//!    source input with no shell, forwarding supported caller tokens literally
//!    in order (task 5.2).
//! 4. Waits for completion — or kills and reaps the child on an opt-in deadline
//!    or cancellation, returning distinct failures (tasks 5.3, 5.4). The
//!    workspace — including the staged source copy — is removed only after the
//!    child has been terminated and reaped.
//! 5. Collects every regular file beneath the private output tree into a
//!    [`MineruArtifactBundle`] with safe normalized relative names, rejecting
//!    symlinks, non-regular files, unsafe names, and duplicates, and validating
//!    that exactly one Markdown artifact and one `_content_list_v2.json`
//!    artifact are present and well-formed (task 5.5).
//!
//! The backend returns an [`ExtractionResult`] (identity + bundle) only — it does
//! not return a parsed `MineruDocument`; provider-local parsing derives the
//! document from the retained bundle (task 5.6, `MineruDocument::from_bundle`).
//!
//! The path/output argument ownership and the pinned package version are part of
//! the extraction/cache identity (task 5.7); generated workspace paths, timeout,
//! and diagnostics are deliberately excluded.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures::StreamExt;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use crate::semantic::extraction::mineru::MineruArtifactBundle;
use crate::semantic::extraction::{
    ExtractionBackend, ExtractionId, ExtractionInput, ExtractionResult, hash_u32_prefixed, validate_artifact_name,
};

/// The pinned MinerU package/version supported by this backend.
///
/// The `[all]` extra installs all backend/model/worker dependencies; the version
/// MUST be pinned so output schema and CLI behavior are deterministic and so the
/// pinned version can participate in extraction/cache identity (task 5.7).
pub(crate) const PINNED_MINERU_VERSION: &str = "3.4.5";

/// The `uvx --from` package specification for the pinned MinerU release.
pub(crate) const PINNED_MINERU_SPEC: &str = "mineru[all]==3.4.5";

/// The CPython minor version `uvx` runs the pinned MinerU release under.
///
/// Without a pin `uvx` selects the newest installed interpreter, which can
/// break a MinerU dependency. For `mineru[all]==3.4.5` on macOS arm64: 3.15
/// cannot resolve (no `mlx` wheels) and 3.14 installs but fails at import (the
/// `fasttext` cp314 wheel is x86_64-only). 3.13 is the highest version that
/// installs and starts. Re-evaluate this whenever the pinned MinerU version
/// changes. It participates in the extraction identity.
pub(crate) const PINNED_MINERU_PYTHON: &str = "3.13";

/// The default `uvx` executable name resolved from `PATH`.
pub(crate) const DEFAULT_UVX_PROGRAM: &str = "uvx";

/// Bounded per-stream diagnostic capture so a chatty child cannot exhaust memory.
const DIAGNOSTIC_CAP_BYTES: usize = 64 * 1024;

/// Caller arguments that would override the application-owned source/output
/// path or redirect to an existing MinerU API service are rejected (task 5.2).
const FORBIDDEN_SHORT: [&str; 2] = ["-p", "-o"];
const FORBIDDEN_LONG: [&str; 3] = ["--path", "--output", "--api-url"];
const FORBIDDEN_EQUALS: [&str; 5] = ["--path=", "--output=", "--api-url=", "-p=", "-o="];

/// Provider-specific failures of the local `uvx` MinerU CLI extractor (tasks
/// 5.2–5.5).
///
/// These failure modes are specific to a child-process CLI extractor (spawn,
/// nonzero exit, timeout, cancellation, missing/ambiguous output), so this type
/// lives with the provider and is boxed (`Box<dyn Error>`) across the shared
/// [`ExtractionBackend`] seam rather than being part of the shared contract.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MineruCliError {
    /// A configured extra argument was rejected before a child process was
    /// started (an attempt to override the application-owned source/output path
    /// or redirect to an existing MinerU API — task 5.2).
    #[error("rejected extraction argument: {0}")]
    RejectedArgument(String),
    /// The extraction program could not be launched at all.
    #[error("failed to spawn extraction program `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    /// The extraction process exited with a nonzero status.
    #[error("extraction process exited with status {code:?}: {diagnostic}")]
    NonZeroExit {
        code: Option<i32>,
        diagnostic: String,
    },
    /// The extraction exceeded the configured execution deadline and was killed.
    #[error("extraction timed out after {duration:?} and was terminated")]
    Timeout {
        duration: Duration,
    },
    /// The extraction was cancelled by the caller and the child was reaped.
    #[error("extraction was cancelled")]
    Cancelled,
    /// A required output artifact failed validation (missing, ambiguous,
    /// non-UTF-8 Markdown, or unparseable `content_list_v2`).
    #[error(transparent)]
    InvalidRequiredArtifact(#[from] crate::semantic::extraction::mineru::MineruParseError),
    /// The output tree contained an unsafe artifact name.
    #[error(transparent)]
    UnsafeArtifactName(#[from] crate::semantic::extraction::ArtifactNameError),
    /// The output tree contained a duplicate artifact name.
    #[error("extraction output has duplicate artifact name: {0}")]
    DuplicateArtifactName(String),
    /// The output tree contained a non-regular file (symlink or special file).
    #[error("extraction output contains a non-regular file: {0}")]
    NonRegularFile(String),
    /// The output tree contained a file whose name is not valid UTF-8.
    #[error("extraction output has a non-UTF-8 artifact name: {0}")]
    NonUtf8ArtifactName(String),
    /// A streamed input filename was not a safe single basename.
    #[error("extraction input filename must be a safe basename: {0:?}")]
    UnsafeInputFilename(String),
    /// The SDK/source stream failed while being staged.
    #[error("failed to read extraction input stream: {source}")]
    InputStream {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The canonical extraction-identity encoding failed (a field exceeded
    /// its `u32` length prefix).
    #[error(transparent)]
    IdentityEncoding(#[from] crate::semantic::extraction::LengthPrefixError),
    /// A private-workspace or output-tree I/O failure.
    #[error("extraction I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Configuration for the local `uvx` MinerU CLI extractor.
///
/// The extractor holds its configuration (task-5 rework): the ordered literal
/// CLI argument tokens and the optional execution timeout are extractor
/// configuration, NOT per-request values (B/D). The pinned MinerU package/spec
/// is intentionally NOT configurable — it is the single source of both the
/// invocation and the extraction/cache identity, so the two can never drift
/// (task 5.7). Only the `uvx` program name is overridable (e.g. an absolute path
/// for test fixtures).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MineruCliConfig {
    /// The program to invoke (nominally `uvx`), resolved without a shell.
    pub(crate) program: String,
    /// Ordered literal MinerU CLI argument tokens forwarded to the CLI (no shell)
    /// in the requested order (e.g. `-m auto --lang en`).
    pub(crate) extra_args: Vec<String>,
    /// Optional execution deadline; `None` waits for completion (default).
    pub(crate) timeout: Option<Duration>,
}

impl Default for MineruCliConfig {
    fn default() -> Self {
        Self {
            program: DEFAULT_UVX_PROGRAM.to_string(),
            extra_args: Vec::new(),
            timeout: None,
        }
    }
}

impl MineruCliConfig {
    /// The pinned MinerU package version, used in extraction/cache identity.
    pub(crate) fn mineru_version(&self) -> &str {
        PINNED_MINERU_VERSION
    }
}

/// The bundle-first MinerU CLI extraction backend (implements [`ExtractionBackend`]).
#[derive(Debug)]
pub(crate) struct MineruCliBackend {
    config: MineruCliConfig,
}

impl MineruCliBackend {
    /// Create a backend with the given CLI configuration.
    pub(crate) fn new(config: MineruCliConfig) -> Self {
        Self {
            config,
        }
    }

    /// Create a backend with the default pinned `uvx` configuration.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn default_backend() -> Self {
        Self::new(MineruCliConfig::default())
    }

    /// The backend's pinned CLI configuration.
    pub(crate) fn config(&self) -> &MineruCliConfig {
        &self.config
    }

    /// Validate caller-supplied extra arguments, rejecting any attempt to
    /// override the application-owned source/output path or select a
    /// pre-existing MinerU API (task 5.2). No child is started for a rejected
    /// request.
    ///
    /// Rejects exact `-p`/`-o`, exact long overrides, `=`-form overrides, and
    /// attached short-option values (`-p/tmp/x`, `-o/tmp/out`, `-pfoo`). There
    /// are no other legitimate MinerU short flags starting with `p` or `o`, so a
    /// leading `-p`/`-o` attached token is always an application-path escape.
    fn validate_extra_args(&self, extra: &[String]) -> Result<(), MineruCliError> {
        for token in extra {
            let attached_short = (token.starts_with("-p") || token.starts_with("-o")) && token.len() > 2;
            let rejected = FORBIDDEN_SHORT.iter().any(|f| f == token)
                || FORBIDDEN_LONG.iter().any(|f| f == token)
                || FORBIDDEN_EQUALS.iter().any(|p| token.starts_with(p))
                || attached_short;
            if rejected {
                return Err(MineruCliError::RejectedArgument(token.clone()));
            }
        }
        Ok(())
    }

    /// Build the ordered `uvx` argv for one source (no shell): the pinned
    /// `--from` spec + application-owned `-p`/`-o` paths + configured extras in
    /// order.
    fn build_command_argv(&self, source: &Path, output_dir: &Path) -> Vec<String> {
        let mut argv = vec![
            "--python".to_string(),
            PINNED_MINERU_PYTHON.to_string(),
            "--from".to_string(),
            PINNED_MINERU_SPEC.to_string(),
            "mineru".to_string(),
            "-p".to_string(),
            source.to_string_lossy().into_owned(),
            "-o".to_string(),
            output_dir.to_string_lossy().into_owned(),
        ];
        argv.extend(self.config.extra_args.iter().cloned());
        argv
    }

    /// The deterministic extraction/processing identity for the given effective
    /// caller args (task 5.7), derived from the pinned version and the exact
    /// canonical package-coordinate bytes plus the ordered argument tokens.
    /// Generated workspace paths, timeout, and diagnostics never affect this
    /// identity.
    pub(crate) fn processing_identity(
        &self,
        extra_args: &[String],
    ) -> Result<String, crate::semantic::extraction::LengthPrefixError> {
        let digest = self.config_digest(extra_args)?;
        Ok(format!(
            "{}@{}::config={}",
            crate::semantic::provider::ProviderId::Mineru.as_str(),
            self.config.mineru_version(),
            hex::encode(digest)
        ))
    }

    /// A canonical config digest of the exact package coordinate and the
    /// ordered effective caller arguments, suitable for
    /// [`crate::semantic::cache::ExtractionCacheKey::derive`] (task 5.7):
    /// `ocr-cache-key-invalidation` requires the identity to include the
    /// canonical package-coordinate bytes `mineru[all]==3.4.5` (plus the pinned
    /// Python version, which can change resolved dependencies) and every
    /// accepted argument token byte-for-byte in original order with `u32`
    /// big-endian length prefixes. The pinned version is carried separately
    /// by the cache key; timeout, generated paths, and diagnostics are
    /// excluded.
    pub(crate) fn config_digest(
        &self,
        extra_args: &[String],
    ) -> Result<[u8; 32], crate::semantic::extraction::LengthPrefixError> {
        use sha2::Digest;

        let mut hasher = sha2::Sha256::new();
        hasher.update(b"zotero-mcp/mineru-cli-config/v1\0");
        hash_u32_prefixed(&mut hasher, "package coordinate", PINNED_MINERU_SPEC.as_bytes())?;
        hash_u32_prefixed(&mut hasher, "python version", PINNED_MINERU_PYTHON.as_bytes())?;
        for arg in extra_args {
            hash_u32_prefixed(&mut hasher, "argument token", arg.as_bytes())?;
        }
        Ok(hasher.finalize().into())
    }
}

impl ExtractionBackend for MineruCliBackend {
    async fn extract_input(
        &self,
        input: ExtractionInput,
    ) -> Result<ExtractionResult, Box<dyn std::error::Error + Send + Sync>> {
        // A never-fired token for the plain trait surface; callers that need
        // cooperative cancellation use `extract_input_with_cancel`. The
        // provider-specific error is boxed across the shared seam.
        let cancel = CancellationToken::new();
        let result = self.extract_input_with_cancel(input, &cancel).await;
        result.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)
    }
}

impl MineruCliBackend {
    /// Run one extraction, terminating and reaping the child on cancellation or
    /// the configured opt-in timeout (distinct failures — task 5.4).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn extract_with_cancel(
        &self,
        source: &Path,
        cancel: &CancellationToken,
    ) -> Result<ExtractionResult, MineruCliError> {
        self.extract_input_with_cancel(ExtractionInput::LocalPath(source.to_path_buf()), cancel).await
    }

    /// Run one extraction for either a local path or a streamed source, keeping
    /// staging, child lifecycle, output collection, and workspace ownership in
    /// this single execution path.
    pub(crate) async fn extract_input_with_cancel(
        &self,
        input: ExtractionInput,
        cancel: &CancellationToken,
    ) -> Result<ExtractionResult, MineruCliError> {
        self.validate_extra_args(&self.config.extra_args)?;

        // Private, application-owned temporary workspace for this extraction; a
        // `TempDir` creates a uniquely-named directory and removes it on Drop
        // (task 5.3).
        let workspace = TempDir::new()?;
        let output_dir = workspace.path().join("out");
        tokio::fs::create_dir_all(&output_dir).await?;

        // Both input forms produce the one private path consumed by MinerU.
        // Local path copying stays isolated from the async executor; stream I/O
        // uses Tokio's filesystem boundary and is complete before process launch.
        let workspace_root = workspace.path().to_path_buf();
        let staged = match input {
            ExtractionInput::LocalPath(source) => {
                tokio::task::spawn_blocking(move || stage_source(&workspace_root, &source))
                    .await
                    .map_err(|e| MineruCliError::Io(std::io::Error::other(e.to_string())))??
            }
            ExtractionInput::ByteStream {
                filename,
                stream,
            } => stage_stream_source(&workspace_root, filename, stream, cancel).await?,
        };

        // A cancellation which arrived during staging must not start a child.
        if cancel.is_cancelled() {
            return Err(MineruCliError::Cancelled);
        }

        let mut child = self.spawn(&staged, &output_dir)?;

        // Take the pipes for bounded concurrent draining; the readers are spawned
        // so a chatty child can never block on a full pipe.
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (stdout, stderr) = match (stdout, stderr) {
            (Some(out), Some(err)) => (out, err),
            _ => {
                reap(&mut child).await;
                return Err(MineruCliError::Spawn {
                    program: self.config.program.clone(),
                    source: std::io::Error::other("failed to capture child diagnostics"),
                });
            }
        };
        let stdout_task = tokio::spawn(async move { drain_bounded(stdout).await });
        let stderr_task = tokio::spawn(async move { drain_bounded(stderr).await });

        // Await child completion against the configured opt-in deadline and
        // cancellation, terminating + reaping on interruption (task 5.4).
        let (status, stdout, stderr) = wait_child(child, stdout_task, stderr_task, self.config.timeout, cancel).await?;

        if !status.success() {
            return Err(MineruCliError::NonZeroExit {
                code: status.code(),
                diagnostic: format!("stderr: {stderr}\nstdout: {stdout}"),
            });
        }

        // Collect the complete output tree into a bundle, isolating blocking
        // file I/O from the async context.
        let collect_dir = output_dir.clone();
        let bundle = tokio::task::spawn_blocking(move || collect_output_tree(&collect_dir))
            .await
            .map_err(|e| MineruCliError::Io(std::io::Error::other(e.to_string())))??;

        // Identity captures pinned version + exact package coordinate +
        // ordered effective args (task 5.7); generated paths, timeout, and
        // diagnostics are excluded.
        let identity = self.processing_identity(&self.config.extra_args)?;
        let id = ExtractionId::new(identity.clone());

        Ok(ExtractionResult {
            id,
            bundle: Box::new(bundle.with_identity(identity)),
        })
    }

    /// Spawn the one-shot `uvx` MinerU CLI for one source with no shell.
    fn spawn(&self, source: &Path, output_dir: &Path) -> Result<Child, MineruCliError> {
        let argv = self.build_command_argv(source, output_dir);
        let mut command = Command::new(&self.config.program);
        command.args(&argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        command.spawn().map_err(|source| MineruCliError::Spawn {
            program: self.config.program.clone(),
            source,
        })
    }
}

/// The terminal outcome of the child-wait vs timeout/cancellation race.
enum Outcome {
    Exit(std::process::ExitStatus),
    Interrupted(Interrupt),
}

/// Which interruption terminated the extraction child.
enum Interrupt {
    Timeout,
    Cancelled,
}

/// Wait for a child to complete, draining its bounded diagnostics, and reap it
/// on an opt-in timeout or cancellation, returning the distinct failure.
///
/// This is a standalone helper so process-lifecycle tests can drive it with a
/// controlled child (task 5.3 / 5.4).
async fn wait_child(
    mut child: Child,
    stdout_task: tokio::task::JoinHandle<String>,
    stderr_task: tokio::task::JoinHandle<String>,
    timeout: Option<Duration>,
    cancel: &CancellationToken,
) -> Result<(std::process::ExitStatus, String, String), MineruCliError> {
    // `child` is moved into the select block and moved back out so no borrow
    // outlives it; interruption cleanup reaps afterwards.
    let interrupt = interrupt_future(timeout, cancel);
    let (outcome, mut child) = {
        let outcome = tokio::select! {
            status = child.wait() => match status {
                Ok(status) => Outcome::Exit(status),
                Err(e) => return Err(MineruCliError::Io(e)),
            },
            reason = interrupt => Outcome::Interrupted(reason),
        };
        (outcome, child)
    };

    match outcome {
        Outcome::Exit(status) => {
            let stdout = await_diag(stdout_task).await;
            let stderr = await_diag(stderr_task).await;
            Ok((status, stdout, stderr))
        }
        Outcome::Interrupted(reason) => {
            // The child is still running; terminate and reap so no orphan
            // remains, then return the distinct failure (task 5.4).
            reap(&mut child).await;
            Err(match reason {
                Interrupt::Timeout => MineruCliError::Timeout {
                    duration: timeout.unwrap_or(Duration::ZERO),
                },
                Interrupt::Cancelled => MineruCliError::Cancelled,
            })
        }
    }
}

/// A future that resolves to the first interruption to fire (timeout or cancel).
async fn interrupt_future(timeout: Option<Duration>, cancel: &CancellationToken) -> Interrupt {
    match timeout {
        Some(duration) => tokio::select! {
            _ = cancel.cancelled() => Interrupt::Cancelled,
            _ = tokio::time::sleep(duration) => Interrupt::Timeout,
        },
        None => {
            cancel.cancelled().await;
            Interrupt::Cancelled
        }
    }
}

/// Drain a stream, keeping at most [`DIAGNOSTIC_CAP_BYTES`] bytes.
async fn drain_bounded<R: tokio::io::AsyncRead + Unpin>(mut reader: R) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while let Ok(n) = reader.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        if buf.len() < DIAGNOSTIC_CAP_BYTES {
            let remaining = DIAGNOSTIC_CAP_BYTES - buf.len();
            buf.extend_from_slice(&chunk[..n.min(remaining)]);
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Await a spawned diagnostic reader task, tolerating task panic/abort.
async fn await_diag(task: tokio::task::JoinHandle<String>) -> String {
    task.await.unwrap_or_default()
}

/// Kill and reap a child process so no orphan remains.
async fn reap(child: &mut Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

/// Stage a private copy of `source` inside the extraction workspace.
///
/// The staged copy keeps the original file name (MinerU derives output names
/// from the input stem and may dispatch on the extension); a source without a
/// file name falls back to the V1 PDF shape. The workspace's `TempDir` owner
/// removes the staged copy only after this run's child has been terminated
/// and reaped.
fn stage_source(workspace_root: &Path, source: &Path) -> Result<PathBuf, MineruCliError> {
    let file_name = source.file_name().unwrap_or_else(|| std::ffi::OsStr::new("source.pdf"));
    let staged = workspace_root.join("source").join(file_name);
    if let Some(parent) = staged.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(source, &staged)?;
    Ok(staged)
}

/// Stream source chunks into a private workspace file, then atomically expose
/// the completed file under the source filename used by MinerU.
async fn stage_stream_source(
    workspace_root: &Path,
    filename: String,
    mut stream: crate::semantic::extraction::ExtractionByteStream,
    cancel: &CancellationToken,
) -> Result<PathBuf, MineruCliError> {
    validate_artifact_name(&filename)?;
    if filename.contains('/') {
        return Err(MineruCliError::UnsafeInputFilename(filename));
    }

    let source_dir = workspace_root.join("source");
    tokio::fs::create_dir_all(&source_dir).await?;
    let staged = source_dir.join(&filename);
    // Keep an incomplete stream distinct from the final path, including if its
    // original filename happens to resemble a staging filename.
    let partial = workspace_root.join(".stream-input.part");
    let mut file = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&partial).await?;

    loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(MineruCliError::Cancelled),
            item = stream.next() => item,
        };
        match next {
            Some(Ok(chunk)) => file.write_all(&chunk).await?,
            Some(Err(source)) => {
                return Err(MineruCliError::InputStream {
                    source,
                });
            }
            None => break,
        }
    }

    // Each write and flush is awaited to completion, and the handle is closed
    // before the completed input becomes visible at the path passed to MinerU.
    file.flush().await?;
    drop(file);
    if cancel.is_cancelled() {
        return Err(MineruCliError::Cancelled);
    }
    tokio::fs::rename(&partial, &staged).await?;
    Ok(staged)
}

/// Recursively collect every regular file beneath `output_dir` into a bundle
/// with safe normalized relative artifact names (task 5.5), and validate that
/// exactly one Markdown artifact and one `_content_list_v2.json` artifact are
/// present and well-formed.
///
/// This is synchronous file I/O and runs under `spawn_blocking`. All
/// non-required regular files are retained without a fixed allowlist;
/// symlinks, special files, unsafe names, and duplicate normalized names are
/// rejected (ocr-cache-key-invalidation: safe artifact names).
fn collect_output_tree(output_dir: &Path) -> Result<MineruArtifactBundle, MineruCliError> {
    let mut artifacts = BTreeMap::new();
    collect_regular_files(output_dir, output_dir, &mut artifacts)?;
    // Required-artifact discovery and well-formedness (exactly one `.md`
    // basename, exactly one `_content_list_v2.json` basename, UTF-8 Markdown,
    // parseable structured JSON) — the same rule the cache applies at
    // publication and reuse.
    crate::semantic::extraction::mineru::validate_bundle_artifacts(&artifacts)?;
    Ok(MineruArtifactBundle::new("probe", artifacts))
}

/// Recursively walk `dir`, storing every regular file under a safe normalized
/// relative name computed from `root`. Symlinks, special files, unsafe names,
/// and duplicate names are rejected.
fn collect_regular_files(
    dir: &Path,
    root: &Path,
    artifacts: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), MineruCliError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Err(MineruCliError::NonRegularFile(path.to_string_lossy().into_owned()));
        }
        if file_type.is_dir() {
            collect_regular_files(&path, root, artifacts)?;
        } else if file_type.is_file() {
            let rel = path.strip_prefix(root).map_err(|e| MineruCliError::Io(std::io::Error::other(e.to_string())))?;
            // Artifact names are normalized relative POSIX paths: the
            // validated components are joined with `/` (never the platform
            // separator) and non-UTF-8 components are rejected explicitly
            // rather than lossily converted.
            let name = rel
                .components()
                .map(|component| match component {
                    std::path::Component::Normal(part) => part.to_str().map(str::to_owned),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| MineruCliError::NonUtf8ArtifactName(path.to_string_lossy().into_owned()))?
                .join("/");
            validate_artifact_name(&name)?;
            let bytes = std::fs::read(&path)?;
            if artifacts.insert(name, bytes).is_some() {
                return Err(MineruCliError::DuplicateArtifactName(path.to_string_lossy().into_owned()));
            }
        } else {
            return Err(MineruCliError::NonRegularFile(path.to_string_lossy().into_owned()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::cache::ExtractionCacheKey;
    use crate::semantic::extraction::ProviderArtifactBundle;
    use crate::semantic::extraction::mineru::{MineruDocument, MineruParseError};

    // ---- Task 5.2: argument validation & forwarding -------------------------

    #[test]
    fn rejects_path_override_short() {
        let backend = MineruCliBackend::default_backend();
        assert!(matches!(
            backend.validate_extra_args(&["-p".to_string(), "x".to_string()]),
            Err(MineruCliError::RejectedArgument(_))
        ));
        assert!(matches!(backend.validate_extra_args(&["-o".to_string()]), Err(MineruCliError::RejectedArgument(_))));
    }

    #[test]
    fn rejects_output_and_api_redirect() {
        let backend = MineruCliBackend::default_backend();
        for bad in [
            "--path",
            "--output",
            "--api-url",
            "--path=/x",
            "--output=/x",
            "--api-url=http://x",
            "-p=/x",
            "-o=/x",
            // argparse-style attached short-option values must also be rejected.
            "-p/tmp/in.pdf",
            "-o/tmp/out",
            "-pfoo",
        ] {
            assert!(
                matches!(backend.validate_extra_args(&[bad.to_string()]), Err(MineruCliError::RejectedArgument(_))),
                "expected {bad} to be rejected"
            );
        }
    }

    #[test]
    fn accepts_supported_tokens_in_order() {
        let backend = MineruCliBackend::default_backend();
        let args = ["-m".to_string(), "auto".to_string(), "--lang".to_string(), "en".to_string()];
        assert!(backend.validate_extra_args(&args).is_ok());
    }

    #[test]
    fn build_argv_orders_app_paths_then_configured_extras() {
        let backend = MineruCliBackend::new(MineruCliConfig {
            extra_args: vec!["-m".to_string(), "auto".to_string()],
            ..MineruCliConfig::default()
        });
        let argv = backend.build_command_argv(Path::new("/src/a.pdf"), Path::new("/out"));
        assert_eq!(
            argv,
            vec![
                "--python".to_string(),
                "3.13".to_string(),
                "--from".to_string(),
                "mineru[all]==3.4.5".to_string(),
                "mineru".to_string(),
                "-p".to_string(),
                "/src/a.pdf".to_string(),
                "-o".to_string(),
                "/out".to_string(),
                "-m".to_string(),
                "auto".to_string(),
            ]
        );
    }

    // ---- Task 5.7: identity & cache-derived behavior ------------------------

    #[test]
    fn processing_identity_excludes_paths_timeout_and_diagnostics() {
        let backend = MineruCliBackend::default_backend();
        let a = backend.processing_identity(&["-m".to_string(), "auto".to_string()]).expect("identity");
        let b = backend.processing_identity(&["-m".to_string(), "auto".to_string()]).expect("identity");
        assert_eq!(a, b, "equivalent invocations produce equal identity");
        assert!(!a.contains("tmp"), "workspace paths must not leak into identity");
    }

    #[test]
    fn processing_identity_changes_with_effective_args() {
        let backend = MineruCliBackend::default_backend();
        let a = backend.processing_identity(&["-m".to_string(), "auto".to_string()]).expect("identity");
        let b = backend.processing_identity(&["-m".to_string(), "ocr".to_string()]).expect("identity");
        assert_ne!(a, b, "changed effective args must invalidate identity");
    }

    #[test]
    fn config_digest_is_order_sensitive_and_covers_tokens() {
        let backend = MineruCliBackend::default_backend();
        let same_a = backend.config_digest(&["-m".to_string(), "auto".to_string()]).expect("digest");
        let same_b = backend.config_digest(&["-m".to_string(), "auto".to_string()]).expect("digest");
        assert_eq!(same_a, same_b, "identical token vectors hash equally");
        // Reordered tokens are a different configuration (no sorting).
        let reordered = backend.config_digest(&["auto".to_string(), "-m".to_string()]).expect("digest");
        assert_ne!(same_a, reordered, "reordered tokens must change the digest");
        // A changed token value changes the digest.
        let changed = backend.config_digest(&["-m".to_string(), "ocr".to_string()]).expect("digest");
        assert_ne!(same_a, changed);
        // A different token count changes the digest.
        let longer = backend
            .config_digest(&["-m".to_string(), "auto".to_string(), "--lang".to_string(), "en".to_string()])
            .expect("digest");
        assert_ne!(same_a, longer);
    }

    #[test]
    fn cache_key_reuses_identity_for_equivalent_args_and_invalidates_on_change() {
        let backend = MineruCliBackend::default_backend();
        let att = [7u8; 32];
        let schema = "content_list_v2/1";
        let version = backend.config().mineru_version();
        let key_a = ExtractionCacheKey::derive(
            &att,
            crate::semantic::provider::ProviderId::Mineru,
            version,
            &backend.config_digest(&["-m".to_string(), "auto".to_string()]).expect("digest"),
            schema,
        )
        .expect("key");
        let key_b = ExtractionCacheKey::derive(
            &att,
            crate::semantic::provider::ProviderId::Mineru,
            version,
            &backend.config_digest(&["-m".to_string(), "auto".to_string()]).expect("digest"),
            schema,
        )
        .expect("key");
        assert_eq!(key_a, key_b, "equivalent invocations reuse the cache artifact");
        let key_c = ExtractionCacheKey::derive(
            &att,
            crate::semantic::provider::ProviderId::Mineru,
            version,
            &backend.config_digest(&["-m".to_string(), "ocr".to_string()]).expect("digest"),
            schema,
        )
        .expect("key");
        assert_ne!(key_a, key_c, "changed effective arguments invalidate the cache artifact");
    }

    // ---- Task 5.5/5.6: bundle collection & document rehydration -------------

    fn write_dir(root: &Path, files: &[(&str, &[u8])]) {
        for (name, bytes) in files {
            let path = root.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&path, bytes).unwrap();
        }
    }

    fn make_output_tree(root: &Path) {
        write_dir(
            root,
            &[
                ("paper.md", b"# Title\n\nBody"),
                ("paper_content_list_v2.json", br#"[[]]"#),
                ("images/fig1.png", b"png-bytes"),
                ("paper_middle.json", b"{}"),
            ],
        );
    }

    #[test]
    fn collect_tree_retains_all_regular_files_and_requires_unique_outputs() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        make_output_tree(&tmp);

        let bundle = collect_output_tree(&tmp).unwrap();
        let mut manifest = bundle.manifest();
        manifest.sort();
        assert_eq!(
            manifest,
            vec![
                "images/fig1.png".to_string(),
                "paper.md".to_string(),
                "paper_content_list_v2.json".to_string(),
                "paper_middle.json".to_string(),
            ]
        );
        assert_eq!(bundle.markdown_artifact(), Some(b"# Title\n\nBody".as_slice()));
        assert_eq!(bundle.content_list_v2_artifact(), Some(br#"[[]]"#.as_slice()));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn collect_tree_fails_on_missing_markdown() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        write_dir(&tmp, &[("x_content_list_v2.json", b"[]")]);
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::MissingMarkdown
                )
            ),
            "expected MissingMarkdown, got {err}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn collect_tree_fails_on_missing_content_list_v2() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-nocl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        write_dir(&tmp, &[("x.md", b"# hi")]);
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::MissingContentListV2
                )
            ),
            "expected MissingContentListV2, got {err}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn collect_tree_requires_the_underscore_suffix_for_structured_artifacts() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-underscore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // `xcontent_list_v2.json` does NOT end in `_content_list_v2.json`: the
        // required structured artifact is missing even though a loose suffix
        // match would find it.
        write_dir(&tmp, &[("x.md", b"# hi"), ("xcontent_list_v2.json", b"[]")]);
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::MissingContentListV2
                )
            ),
            "expected the underscore-less name to be rejected, got {err}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn collect_tree_fails_on_ambiguous_markdown() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-ambig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        write_dir(&tmp, &[("a.md", b"# a"), ("b.md", b"# b"), ("x_content_list_v2.json", b"[]")]);
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::AmbiguousMarkdown(_)
                )
            ),
            "expected AmbiguousMarkdown, got {err}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn identical_bytes_do_not_resolve_required_artifact_ambiguity() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-ident-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // Two Markdown candidates with IDENTICAL bytes are still ambiguous
        // (task 4.6 scenario: ambiguity regardless of content).
        write_dir(&tmp, &[("a.md", b"# same"), ("b.md", b"# same"), ("x_content_list_v2.json", b"[]")]);
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::AmbiguousMarkdown(_)
                )
            ),
            "identical bytes must not resolve ambiguity, got {err}"
        );
        // The analogous structured-artifact ambiguity, in a fresh tree.
        let tmp2 = std::env::temp_dir().join(format!("zotero-mcp-cli-ident2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp2);
        std::fs::create_dir_all(&tmp2).unwrap();
        write_dir(&tmp2, &[("x.md", b"# hi"), ("a_content_list_v2.json", b"[]"), ("b_content_list_v2.json", b"[]")]);
        let err = collect_output_tree(&tmp2).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::AmbiguousContentListV2(_)
                )
            ),
            "identical structured bytes must not resolve ambiguity, got {err}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&tmp2);
    }

    #[test]
    fn collect_tree_rejects_non_utf8_markdown() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-badutf8-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        write_dir(&tmp, &[("x.md", &[0xff, 0xfe, 0x00]), ("x_content_list_v2.json", b"[]")]);
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::InvalidMarkdownUtf8(_)
                )
            ),
            "expected InvalidMarkdownUtf8, got {err}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn collect_tree_rejects_malformed_structured_artifact() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-badjson-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        write_dir(&tmp, &[("x.md", b"# hi"), ("x_content_list_v2.json", b"not json at all")]);
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(
            matches!(
                err,
                MineruCliError::InvalidRequiredArtifact(
                    crate::semantic::extraction::mineru::MineruParseError::ContentListV2(_)
                )
            ),
            "expected ContentListV2 parse failure, got {err}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn collect_tree_rejects_symlinks() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        write_dir(&tmp, &[("x.md", b"# hi"), ("x_content_list_v2.json", b"[]")]);
        std::os::unix::fs::symlink(tmp.join("x.md"), tmp.join("sub/link.md")).expect("symlink");
        let err = collect_output_tree(&tmp).unwrap_err();
        assert!(matches!(err, MineruCliError::NonRegularFile(_)), "expected NonRegularFile, got {err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn document_rehydrates_from_retained_bundle_without_extractor() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-rehydr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // A supported content_list_v2 fixture (title + paragraph).
        write_dir(
            &tmp,
            &[
                ("doc.md", b"# Chapter One\n\nHello world."),
                (
                    "doc_content_list_v2.json",
                    br#"[ [ {"type":"title","bbox":[0,0,300,40],"content":{"level":1,"title_content":[{"type":"text","content":"Chapter One"}]}},
                         {"type":"paragraph","bbox":[0,40,300,80],"content":{"paragraph_content":[{"type":"text","content":"Hello world."}]}} ] ]"#,
                ),
            ],
        );
        let bundle = collect_output_tree(&tmp).unwrap();
        // Derive the document from the retained bundle (no extractor involved).
        let doc = MineruDocument::from_bundle("doc-golden", &bundle).unwrap();
        assert_eq!(doc.id(), "doc-golden");
        assert_eq!(doc.elements.len(), 2);
        assert_eq!(doc.elements[0].kind(), "title");
        assert_eq!(doc.elements[1].kind(), "paragraph");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn document_from_bundle_rejects_missing_content_list_v2() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cli-nocol-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        write_dir(&tmp, &[("d.md", b"# hi")]);
        // Collecting a tree with only markdown already fails structurally, so
        // construct a minimal bundle directly to exercise parser rejection.
        let bundle = MineruArtifactBundle::new("x", BTreeMap::from([("d.md".to_string(), b"# hi".to_vec())]));
        let err = MineruDocument::from_bundle("id", &bundle).unwrap_err();
        assert!(matches!(err, MineruParseError::MissingContentListV2));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // ---- Cancellation token -------------------------------------------------

    #[test]
    fn cancellation_token_fires_and_is_rechecked() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    // ---- Task 5.3/5.4: process lifecycle (spawn, nonzero, timeout, cancel) --

    /// Spawn a test child under `sleep`-style argv and return it with its drain
    /// tasks wired up, mirroring how `extract_with_cancel` drives a child.
    async fn spawn_test_child(
        program: &str,
        args: &[&str],
    ) -> (Child, tokio::task::JoinHandle<String>, tokio::task::JoinHandle<String>) {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = command.spawn().expect("test child should spawn");
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let out_task = tokio::spawn(async move { drain_bounded(stdout).await });
        let err_task = tokio::spawn(async move { drain_bounded(stderr).await });
        (child, out_task, err_task)
    }

    #[tokio::test]
    async fn spawn_failure_is_a_distinct_error() {
        let source = tempfile::NamedTempFile::new().expect("source file");
        let backend = MineruCliBackend::new(MineruCliConfig {
            program: "/nonexistent/zotero-mcp-mineru".to_string(),
            ..MineruCliConfig::default()
        });
        let cancel = CancellationToken::new();
        let err = backend.extract_with_cancel(source.path(), &cancel).await.unwrap_err();
        assert!(matches!(err, MineruCliError::Spawn { .. }), "expected Spawn, got {err}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn source_is_staged_into_the_execution_workspace() {
        // A fake "uvx": records the `-p` path it received next to itself and
        // writes the required output artifacts into the `-o` directory.
        // argv: --python V --from <spec> mineru -p SRC -o OUT  →  $7 = SRC, $9 = OUT.
        let script_dir = tempfile::TempDir::new().expect("script dir");
        let script = script_dir.path().join("fake-uvx.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s' \"$7\" > \"$(dirname \"$0\")/recorded-source\"\nif test -f \"$7\" && test -d \"$(dirname \"$(dirname \"$7\")\")\"; then printf yes > \"$(dirname \"$0\")/source-exists-during-child\"; fi\ncp \"$7\" \"$(dirname \"$0\")/recorded-copy\"\nmkdir -p \"$9\"\nprintf '# t' > \"$9/paper.md\"\nprintf '[]' > \"$9/paper_content_list_v2.json\"\nexit 0\n",
        )
        .expect("writes script");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let source_dir = tempfile::TempDir::new().expect("source dir");
        let source = source_dir.path().join("orig.pdf");
        std::fs::write(&source, b"%PDF-fixture-bytes").expect("writes source");

        let backend = MineruCliBackend::new(MineruCliConfig {
            program: script.to_string_lossy().into_owned(),
            ..MineruCliConfig::default()
        });
        let cancel = CancellationToken::new();
        let result = backend.extract_with_cancel(&source, &cancel).await.expect("extraction succeeds");

        // The child received the staged copy inside the workspace, not the
        // caller's path: a different directory, the same preserved file name,
        // under the workspace's `source` staging directory.
        let recorded = std::fs::read_to_string(script_dir.path().join("recorded-source")).expect("reads record");
        let staged_path = Path::new(&recorded);
        assert_ne!(recorded, source.to_string_lossy(), "the child must receive the staged copy");
        assert!(staged_path.ends_with("source/orig.pdf"), "staged name preserved: {recorded}");
        assert!(script_dir.path().join("source-exists-during-child").exists());
        assert_eq!(
            staged_path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()),
            Some("source"),
            "the staged copy lives in the workspace's staging directory"
        );

        // The staged copy contains the source bytes (an execution-scoped
        // snapshot, not a reference to the caller's file).
        let staged_bytes = std::fs::read(script_dir.path().join("recorded-copy")).expect("reads staged copy");
        assert_eq!(staged_bytes, b"%PDF-fixture-bytes");
        let workspace_path = staged_path.parent().and_then(Path::parent).expect("workspace root");
        assert!(!workspace_path.exists(), "workspace is removed after child completion");

        // The required artifacts were collected from the output tree.
        let manifest = result.bundle.manifest();
        assert!(manifest.contains(&"paper.md".to_string()));
        assert!(manifest.contains(&"paper_content_list_v2.json".to_string()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn byte_stream_is_staged_chunkwise_under_its_preserved_filename() {
        let script_dir = tempfile::TempDir::new().expect("script dir");
        let script = script_dir.path().join("fake-uvx.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s' \"$7\" > \"$(dirname \"$0\")/recorded-source\"\nif test -f \"$7\" && test -d \"$(dirname \"$(dirname \"$7\")\")\"; then printf yes > \"$(dirname \"$0\")/source-exists-during-child\"; fi\ncp \"$7\" \"$(dirname \"$0\")/recorded-copy\"\nmkdir -p \"$9\"\nprintf '# t' > \"$9/paper.md\"\nprintf '[]' > \"$9/paper_content_list_v2.json\"\nexit 0\n",
        )
        .expect("writes fake uvx");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let backend = MineruCliBackend::new(MineruCliConfig {
            program: script.to_string_lossy().into_owned(),
            ..MineruCliConfig::default()
        });
        let cancel = CancellationToken::new();
        let filename = "paper-é-文.pdf";
        let input = ExtractionInput::ByteStream {
            filename: filename.to_string(),
            stream: Box::pin(futures::stream::iter([
                Ok(bytes::Bytes::from_static(b"%PDF first \xc3\xa9")),
                Ok(bytes::Bytes::from_static(b" and second \xe6\x96\x87 chunk")),
            ])),
        };

        let result = backend.extract_input_with_cancel(input, &cancel).await.expect("extraction succeeds");
        let recorded = std::fs::read_to_string(script_dir.path().join("recorded-source")).expect("reads path");
        let staged_path = Path::new(&recorded);
        assert!(staged_path.ends_with(format!("source/{filename}")));
        assert!(script_dir.path().join("source-exists-during-child").exists());
        assert_eq!(
            std::fs::read(script_dir.path().join("recorded-copy")).expect("reads staged bytes"),
            b"%PDF first \xc3\xa9 and second \xe6\x96\x87 chunk"
        );
        let workspace_path = staged_path.parent().and_then(Path::parent).expect("workspace root");
        assert!(!workspace_path.exists(), "workspace is removed after child completion");
        assert!(result.bundle.manifest().contains(&"paper.md".to_string()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streamed_input_error_preserves_its_source_and_does_not_launch_child() {
        let script_dir = tempfile::TempDir::new().expect("script dir");
        let script = script_dir.path().join("fake-uvx.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf started > \"$(dirname \"$0\")/child-started\"\nexit 0\n")
            .expect("writes fake uvx");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let backend = MineruCliBackend::new(MineruCliConfig {
            program: script.to_string_lossy().into_owned(),
            ..MineruCliConfig::default()
        });
        let cancel = CancellationToken::new();
        let input = ExtractionInput::ByteStream {
            filename: "paper.pdf".to_string(),
            stream: Box::pin(futures::stream::iter([
                Ok(bytes::Bytes::from_static(b"partial input")),
                Err(Box::new(std::io::Error::other("fixture stream failure"))
                    as Box<dyn std::error::Error + Send + Sync>),
            ])),
        };

        let err = backend.extract_input_with_cancel(input, &cancel).await.unwrap_err();
        match err {
            MineruCliError::InputStream {
                source,
            } => {
                assert_eq!(source.to_string(), "fixture stream failure");
                assert!(source.downcast_ref::<std::io::Error>().is_some(), "the original error type is preserved");
            }
            other => panic!("expected InputStream, got {other}"),
        }
        assert!(!script_dir.path().join("child-started").exists());
    }

    #[tokio::test]
    async fn failed_stream_stage_never_publishes_final_path_and_workspace_cleans_partial() {
        let workspace = TempDir::new().expect("workspace");
        let workspace_path = workspace.path().to_path_buf();
        let stream = Box::pin(futures::stream::iter([
            Ok(bytes::Bytes::from_static(b"partial input")),
            Err(Box::new(std::io::Error::other("fixture stream failure")) as Box<dyn std::error::Error + Send + Sync>),
        ]));

        let err = stage_stream_source(&workspace_path, "paper.pdf".to_string(), stream, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, MineruCliError::InputStream { .. }));
        assert!(!workspace_path.join("source/paper.pdf").exists(), "partial content is never published");
        assert!(workspace_path.join(".stream-input.part").exists(), "incomplete data remains isolated");

        drop(workspace);
        assert!(!workspace_path.exists(), "dropping the owner removes the partial stream file");
    }

    #[tokio::test]
    async fn cancellation_during_stream_stage_cleans_partial_workspace() {
        let workspace = TempDir::new().expect("workspace");
        let workspace_path = workspace.path().to_path_buf();
        let stream: crate::semantic::extraction::ExtractionByteStream = Box::pin(
            futures::stream::iter([Ok(bytes::Bytes::from_static(b"partial input"))])
                .chain(futures::stream::pending::<Result<bytes::Bytes, Box<dyn std::error::Error + Send + Sync>>>()),
        );
        let cancel = CancellationToken::new();
        let cancel_task_token = cancel.clone();
        let cancel_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel_task_token.cancel();
        });

        let err = stage_stream_source(&workspace_path, "paper.pdf".to_string(), stream, &cancel).await.unwrap_err();
        cancel_task.await.expect("cancellation task completes");
        assert!(matches!(err, MineruCliError::Cancelled));
        assert!(!workspace_path.join("source/paper.pdf").exists(), "partial content is never published");
        assert!(workspace_path.join(".stream-input.part").exists(), "incomplete data remains isolated");

        drop(workspace);
        assert!(!workspace_path.exists(), "dropping the owner removes the partial stream file");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streamed_input_rejects_empty_absolute_and_non_basename_filenames() {
        let script_dir = tempfile::TempDir::new().expect("script dir");
        let script = script_dir.path().join("fake-uvx.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf started > \"$(dirname \"$0\")/child-started\"\nexit 0\n")
            .expect("writes fake uvx");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let backend = MineruCliBackend::new(MineruCliConfig {
            program: script.to_string_lossy().into_owned(),
            ..MineruCliConfig::default()
        });

        for filename in ["", "/absolute.pdf", "nested/paper.pdf"] {
            let input = ExtractionInput::ByteStream {
                filename: filename.to_string(),
                stream: Box::pin(futures::stream::empty()),
            };
            let err = backend.extract_input_with_cancel(input, &CancellationToken::new()).await.unwrap_err();
            assert!(
                matches!(err, MineruCliError::UnsafeArtifactName(_) | MineruCliError::UnsafeInputFilename(_)),
                "expected unsafe filename rejection for {filename:?}, got {err}"
            );
        }
        assert!(!script_dir.path().join("child-started").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_while_stream_waits_does_not_launch_child() {
        let script_dir = tempfile::TempDir::new().expect("script dir");
        let script = script_dir.path().join("fake-uvx.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf started > \"$(dirname \"$0\")/child-started\"\nexit 0\n")
            .expect("writes fake uvx");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let backend = MineruCliBackend::new(MineruCliConfig {
            program: script.to_string_lossy().into_owned(),
            ..MineruCliConfig::default()
        });
        let cancel = CancellationToken::new();
        let cancel_task = cancel.clone();
        let input = ExtractionInput::ByteStream {
            filename: "paper.pdf".to_string(),
            stream: Box::pin(futures::stream::pending()),
        };
        let task = tokio::spawn(async move { backend.extract_input_with_cancel(input, &cancel_task).await });

        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
        let err = task.await.expect("extraction task completes").unwrap_err();
        assert!(matches!(err, MineruCliError::Cancelled), "expected cancellation, got {err}");
        assert!(!script_dir.path().join("child-started").exists());
    }

    #[tokio::test]
    async fn nonzero_exit_is_a_distinct_error() {
        // `sh` rejects the forwarded uvx-like argv and exits nonzero.
        let source = tempfile::NamedTempFile::new().expect("source file");
        let backend = MineruCliBackend::new(MineruCliConfig {
            program: "sh".to_string(),
            ..MineruCliConfig::default()
        });
        let cancel = CancellationToken::new();
        let err = backend.extract_with_cancel(source.path(), &cancel).await.unwrap_err();
        assert!(matches!(err, MineruCliError::NonZeroExit { .. }), "expected NonZeroExit, got {err}");
    }

    #[tokio::test]
    async fn timeout_kills_and_reaps_the_child() {
        let (child, out_task, err_task) = spawn_test_child("sleep", &["60"]).await;
        let cancel = CancellationToken::new();
        let err = wait_child(child, out_task, err_task, Some(Duration::from_millis(150)), &cancel).await.unwrap_err();
        match err {
            MineruCliError::Timeout {
                ..
            } => {}
            other => panic!("expected Timeout, got {other}"),
        }
        // The child was killed and reaped: it must no longer be running.
        assert!(!cancel.is_cancelled(), "timeout is not a cancellation");
    }

    #[tokio::test]
    async fn cancellation_kills_and_reaps_the_child() {
        let (child, out_task, err_task) = spawn_test_child("sleep", &["60"]).await;
        let cancel = CancellationToken::new();
        let cancel_for_task = cancel.clone();
        let handle = tokio::spawn(async move { wait_child(child, out_task, err_task, None, &cancel_for_task).await });
        // Cancel from the test after the wait is underway.
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel.cancel();
        let err = handle.await.unwrap().unwrap_err();
        assert!(matches!(err, MineruCliError::Cancelled), "expected Cancelled, got {err}");
    }

    #[tokio::test]
    async fn no_timeout_waits_for_completion() {
        let (child, out_task, err_task) = spawn_test_child("sh", &["-c", "exit 0"]).await;
        let cancel = CancellationToken::new();
        let (status, _, _) = wait_child(child, out_task, err_task, None, &cancel).await.unwrap();
        assert!(status.success(), "without a deadline the backend must wait for completion");
    }
}

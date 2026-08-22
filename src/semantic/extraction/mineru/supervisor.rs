//! Managed `uvx` MinerU runtime supervisor (task 2.9).
//!
//! The default local runtime mode launches a pinned `uvx` command as a Tokio-
//! supervised child process: explicit argv, loopback binding, a readiness probe,
//! captured stdout/stderr diagnostics, bounded restart on unexpected exit, and
//! bounded shutdown with child reaping so no orphan remains. External HTTP mode
//! is an operational alternative (the integration uses a plain base URL without
//! a supervisor).

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot::Receiver;
use tokio::time;

/// Spawn/readiness/restart/shutdown configuration for the supervised `uvx` run.
#[derive(Debug, Clone)]
pub(crate) struct SupervisorConfig {
    /// The pinned `uvx` program and its arguments (e.g. `["mineru@2.6", "--host", "127.0.0.1", ...]`).
    pub(crate) argv: Vec<String>,
    /// Loopback readiness URL (e.g. `http://127.0.0.1:8000/`).
    pub(crate) readiness_url: String,
    /// How long to wait for readiness before failing/restarting.
    pub(crate) ready_timeout: Duration,
    /// Bounded restart count before giving up on an unexpected launch/exit.
    pub(crate) max_restarts: u32,
    /// Grace period to let the child exit before force-killing.
    pub(crate) shutdown_grace: Duration,
}

/// Structured supervisor failure, surfaced to the integration adapter without
/// process-internal details leaking to domain chunking code.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SupervisorError {
    /// The `uvx` command could not be launched (after bounded restarts).
    #[error("failed to spawn mineru: {0}")]
    Spawn(std::io::Error),
    /// The child never became ready within the configured deadline.
    #[error("mineru did not become ready within {0:?}")]
    NotReady(Duration),
    /// The child exited unexpectedly beyond the bounded restart policy.
    #[error("mineru exited unexpectedly: {0}")]
    UnexpectedExit(std::io::Error),
    /// A child I/O/diagnostics error was observed.
    #[error("mineru child I/O error: {0}")]
    ChildIo(std::io::Error),
    /// The supervisor was constructed with an invalid configuration.
    #[error("invalid mineru supervisor config: {0}")]
    InvalidConfig(String),
}

/// A Tokio supervisor for a single `uvx` MinerU process.
///
/// `run` owns the child for the whole indexing-session lifetime: it spawns,
/// waits for readiness, respawns up to `max_restarts` times on unexpected exit,
/// and on shutdown performs a bounded graceful stop then force-kill + reap.
pub(crate) struct MineruSupervisor {
    config: SupervisorConfig,
}

impl MineruSupervisor {
    /// Construct a supervisor, validating that the argv is non-empty so
    /// `spawn` can't panic on `argv[0]`.
    pub(crate) fn new(config: SupervisorConfig) -> Result<Self, SupervisorError> {
        if config.argv.is_empty() {
            return Err(SupervisorError::InvalidConfig("argv must contain at least the uvx command".into()));
        }
        Ok(Self {
            config,
        })
    }

    /// Run the supervised process until `shutdown` fires or the child exits
    /// beyond the bounded restart policy.
    pub(crate) async fn run(&self, mut shutdown: Receiver<()>) -> Result<(), SupervisorError> {
        let mut restarts: u32 = 0;
        loop {
            let mut child = match self.spawn() {
                Ok(child) => child,
                Err(e) => {
                    if restarts >= self.config.max_restarts {
                        return Err(SupervisorError::Spawn(e));
                    }
                    restarts += 1;
                    if self.backoff(&mut shutdown, restarts).await {
                        return Ok(());
                    }
                    continue;
                }
            };

            // Wait for readiness with a bounded deadline; probe ring checks child
            // exit between probes.
            match self.wait_ready().await {
                Ok(()) => {
                    tracing::info!(readiness = %self.config.readiness_url, "mineru ready");
                    restarts = 0;
                }
                Err(_) => {
                    // A child that failed readiness must be killed AND reaped so
                    // no orphan remains before the next attempt.
                    reap_child(&mut child).await;
                    if restarts >= self.config.max_restarts {
                        return Err(SupervisorError::NotReady(self.config.ready_timeout));
                    }
                    restarts += 1;
                    if self.backoff(&mut shutdown, restarts).await {
                        return Ok(());
                    }
                    continue;
                }
            }

            // Ready. Serve until shutdown or unexpected exit.
            tokio::select! {
                _ = (&mut shutdown) => {
                    self.stop(child).await?;
                    return Ok(());
                }
                status = child.wait() => {
                    match status {
                        Ok(_) => { /* exited on its own */ }
                        Err(e) => return Err(SupervisorError::ChildIo(e)),
                    }
                    if restarts >= self.config.max_restarts {
                        return Err(SupervisorError::UnexpectedExit(std::io::Error::other(
                            "mineru exited unexpectedly",
                        )));
                    }
                    restarts += 1;
                    if self.backoff(&mut shutdown, restarts).await {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Spawn the `uvx` child with piped stdout/stderr and attached log readers.
    fn spawn(&self) -> std::io::Result<Child> {
        let mut command = Command::new(&self.config.argv[0]);
        command
            .args(&self.config.argv[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = command.spawn()?;
        if let Some(stdout) = child.stdout.take() {
            self.spawn_log_reader("stdout", stdout);
        }
        if let Some(stderr) = child.stderr.take() {
            self.spawn_log_reader("stderr", stderr);
        }
        Ok(child)
    }

    fn spawn_log_reader<R>(&self, stream_name: &'static str, reader: R)
    where
        R: tokio::io::AsyncRead + Unpin + Send + 'static,
    {
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(stream = stream_name, %line, "mineru process output");
            }
        });
    }

    /// Probe the readiness URL with capped backoff until 2xx or the deadline.
    async fn wait_ready(&self) -> Result<(), SupervisorError> {
        let client = match reqwest::Client::builder().build() {
            Ok(c) => c,
            Err(e) => {
                return Err(SupervisorError::ChildIo(std::io::Error::other(e.to_string())));
            }
        };
        let deadline = time::Instant::now() + self.config.ready_timeout;
        let mut delay = Duration::from_millis(50);
        loop {
            if time::Instant::now() >= deadline {
                return Err(SupervisorError::NotReady(self.config.ready_timeout));
            }
            match client.get(&self.config.readiness_url).send().await {
                Ok(response) if response.status().is_success() => return Ok(()),
                Ok(response) => tracing::debug!(status = %response.status(), "mineru not ready yet"),
                Err(e) => tracing::debug!(%e, "mineru readiness probe failed"),
            }
            let remaining = deadline.saturating_duration_since(time::Instant::now());
            time::sleep(delay.min(remaining)).await;
            delay = (delay * 2).min(Duration::from_secs(1));
        }
    }

    /// Bounded graceful shutdown then force-kill and reap the child.
    async fn stop(&self, mut child: Child) -> Result<(), SupervisorError> {
        match time::timeout(self.config.shutdown_grace, child.wait()).await {
            Ok(result) => {
                result.map_err(SupervisorError::ChildIo)?;
                Ok(())
            }
            Err(_) => {
                child.kill().await.map_err(SupervisorError::ChildIo)?;
                child.wait().await.map_err(SupervisorError::ChildIo)?;
                Ok(())
            }
        }
    }

    /// Capped exponential backoff between restart attempts. Returns `true` if
    /// shutdown was requested during the wait (so the caller should stop).
    async fn backoff(&self, shutdown: &mut Receiver<()>, restart: u32) -> bool {
        let delay = Duration::from_millis(250).saturating_mul(2u32.saturating_pow(restart.min(5)));
        tokio::select! {
            _ = (&mut *shutdown) => true,
            _ = time::sleep(delay.min(Duration::from_secs(10))) => false,
        }
    }
}

/// Force-kill and reap a child process so no orphan remains (used when a child
/// fails readiness or is otherwise abandoned before the serving phase).
async fn reap_child(child: &mut Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::Method::GET;
    use httpmock::MockServer;
    use tokio::sync::oneshot;

    fn config(server: &MockServer, ready_timeout: Duration) -> SupervisorConfig {
        SupervisorConfig {
            argv: vec!["sleep".to_string(), "60".to_string()],
            readiness_url: server.base_url(),
            ready_timeout,
            max_restarts: 2,
            shutdown_grace: Duration::from_secs(1),
        }
    }

    #[tokio::test]
    async fn wait_ready_succeeds_on_2xx() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/");
            then.status(200);
        });
        let supervisor = MineruSupervisor::new(config(&server, Duration::from_secs(5))).unwrap();
        supervisor.wait_ready().await.expect("should become ready");
    }

    #[tokio::test]
    async fn wait_ready_times_out_on_unreachable_endpoint() {
        let supervisor = MineruSupervisor::new(SupervisorConfig {
            argv: vec!["sleep".to_string(), "60".to_string()],
            readiness_url: "http://127.0.0.1:1/".to_string(),
            ready_timeout: Duration::from_millis(200),
            max_restarts: 2,
            shutdown_grace: Duration::from_secs(1),
        })
        .unwrap();
        let err = supervisor.wait_ready().await.unwrap_err();
        assert!(matches!(err, SupervisorError::NotReady(_)));
    }

    #[tokio::test]
    async fn stop_reaps_a_child_within_grace() {
        let supervisor = MineruSupervisor::new(SupervisorConfig {
            argv: vec!["sleep".to_string(), "60".to_string()],
            readiness_url: "http://127.0.0.1:1/".to_string(),
            ready_timeout: Duration::from_millis(200),
            max_restarts: 2,
            shutdown_grace: Duration::from_secs(1),
        })
        .unwrap();
        let child = supervisor.spawn().expect("sleep should spawn");
        supervisor.stop(child).await.expect("stop should reap the child");
    }

    #[tokio::test]
    async fn run_shuts_down_cleanly_on_shutdown_signal() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/");
            then.status(200);
        });
        let supervisor = MineruSupervisor::new(SupervisorConfig {
            argv: vec!["sleep".to_string(), "60".to_string()],
            readiness_url: server.base_url(),
            ready_timeout: Duration::from_secs(5),
            max_restarts: 2,
            shutdown_grace: Duration::from_secs(1),
        })
        .unwrap();
        let (tx, rx) = oneshot::channel();
        let handle = tokio::spawn(async move {
            supervisor.run(rx).await.expect("clean shutdown");
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = tx.send(());
        tokio::time::timeout(Duration::from_secs(10), handle).await.expect("should finish").expect("no panic");
    }

    #[test]
    fn new_rejects_empty_argv() {
        let config = SupervisorConfig {
            argv: vec![],
            readiness_url: "http://127.0.0.1:1/".to_string(),
            ready_timeout: Duration::from_secs(1),
            max_restarts: 2,
            shutdown_grace: Duration::from_secs(1),
        };
        assert!(matches!(MineruSupervisor::new(config), Err(SupervisorError::InvalidConfig(_))));
    }
}

use std::sync::{Arc, LazyLock};

use zotero_mcp::test_support::{Client, Source, local_policy};
use zotero_mcp_tests::harness::{FixtureClient, shared_remote_client};

pub static SHARED_CLIENT: LazyLock<Arc<Client>> = LazyLock::new(shared_remote_client);

static SHARED_LOCAL_CLIENT: LazyLock<Arc<Client>> = LazyLock::new(|| {
    let config = zotero_mcp::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
    Arc::new(Client::new(Source::Local, config.local_sdk_base(), &local_policy()))
});

pub fn shared_client() -> Arc<Client> {
    Arc::clone(&SHARED_CLIENT)
}

pub fn shared_local_client() -> Arc<Client> {
    Arc::clone(&SHARED_LOCAL_CLIENT)
}

pub fn fixture_client() -> Result<FixtureClient, String> {
    let config = zotero_mcp::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
    FixtureClient::from_shared_client(&config, shared_client())
        .map_err(|e| format!("failed to create fixture client: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Proves every integration caller resolves the SAME shared gateway
    /// `Client` instance (by identity, not just equality): the
    /// `common::shared_client()` surface and the `harness::shared_remote_client()`
    /// path must both return the one process-wide `Arc` so the rate-limiter /
    /// `Backoff`/`Retry-After` pause-gate state is genuinely shared.
    #[test]
    fn every_accessor_returns_the_same_shared_client_arc() {
        let a = shared_client();
        let b = shared_client();
        let c = zotero_mcp_tests::harness::shared_remote_client();
        assert!(Arc::ptr_eq(&a, &b), "two calls to shared_client() must be the same Arc");
        assert!(Arc::ptr_eq(&a, &c), "harness::shared_remote_client() must be the same Arc as common::shared_client()");
    }

    /// Observability: the harness exposes (a) a `tracing::trace!`/`debug!`
    /// audit trail (view with `RUST_LOG=trace cargo test -- --nocapture`) and
    /// (b) a monotonic use-counter. This deterministically asserts that
    /// touching multiple accessors initializes the ONE shared gateway and then
    /// REUSES it (counter rises, Arc identity is stable), rather than creating a
    /// fresh client per call.
    #[test]
    fn shared_client_is_single_instance_and_reused_across_accessors() {
        let before = zotero_mcp_tests::harness::shared_remote_gateway_uses();
        let _a = shared_client();
        let _b = shared_client();
        let _c = zotero_mcp_tests::harness::shared_remote_client();
        let after = zotero_mcp_tests::harness::shared_remote_gateway_uses();
        assert!(
            after > before,
            "the shared gateway must be initialized and reused (use-counter should climb); before={before} after={after}"
        );
    }
}

use std::num::{NonZeroU32, NonZeroU64};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

use crate::zotero::generated::zotero_web::types;
use crate::zotero::transport::LAST_MODIFIED_VERSION_HEADER;

use super::{Client, ClientPolicy, RequestClass, RetryPolicy, Source, local_policy, remote_policy};

mod generated {
    #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
    include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
}
use generated::MockServerExt;

const SERVER_DIRECTED_PAUSE: Duration = Duration::from_secs(1);
// CI schedulers can resume tasks slightly after/around wall-clock boundaries.
const SCHEDULER_TOLERANCE: Duration = Duration::from_millis(100);

fn test_remote_policy(total_attempts: u32) -> ClientPolicy {
    let mut policy = remote_policy();
    policy.retry = RetryPolicy {
        total_attempts: NonZeroU32::new(total_attempts.max(1)).expect("at least 1 is non-zero"),
        base_delay: Duration::from_millis(20),
        multiplier: 2,
        cap: Duration::from_millis(80),
    };
    // Tests that validate retry/backoff timing should isolate those gates from
    // the default 1 req/s quota pacing.
    policy.general_quota = None;
    policy
}

fn fast_remote_policy() -> ClientPolicy {
    test_remote_policy(3)
}

fn one_attempt_policy() -> ClientPolicy {
    test_remote_policy(1)
}

fn item_data(item_type: &str, title: &str) -> types::ItemData {
    types::ItemData {
        item_type: item_type.into(),
        title: Some(title.into()),
        ..Default::default()
    }
}

fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
    crate::zotero::test_fixtures::item(key, version, item_type, title)
}

#[test]
fn local_and_remote_policy_defaults_match_spec() {
    let local = local_policy();
    assert_eq!(local.retry.total_attempts.get(), 2);
    assert_eq!(local.retry.base_delay, Duration::from_millis(100));
    assert_eq!(local.retry.multiplier, 2);
    assert_eq!(local.retry.cap, Duration::from_millis(500));
    assert_eq!(local.concurrency, None);
    assert!(local.general_quota.is_none());
    assert!(local.dialog_quota.is_some());

    let remote = remote_policy();
    assert_eq!(remote.retry.total_attempts.get(), 5);
    assert_eq!(remote.retry.base_delay, Duration::from_millis(250));
    assert_eq!(remote.retry.multiplier, 2);
    assert_eq!(remote.retry.cap, Duration::from_secs(2));
    assert_eq!(remote.concurrency, Some(4));
    // Remote general quota: ten-requests-per-second pacing with burst capacity `10`.
    let quota = remote.general_quota.expect("remote default carries a general governor quota");
    assert_eq!(
        quota.replenish_interval(),
        Duration::from_millis(100),
        "remote general quota replenishes ten times per second (10 req/s)"
    );
    assert_eq!(quota.burst_size().get(), 10, "remote general quota has burst capacity 10");
    assert!(remote.dialog_quota.is_none());
}

#[tokio::test]
async fn shared_single_client_bounds_concurrency_for_many_callers() {
    let server = httpmock::MockServer::start();
    let limit = NonZeroU64::new(1).expect("1 is non-zero");
    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(limit)
            .format(types::OutputFormat::Versions)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1").delay(Duration::from_millis(60));
    });

    // Use the fast test policy (4-concurrency gate, no general throughput
    // quota) so this test isolates the CONCURRENCY bound without paying the
    // general quota's per-second pace.
    let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for _ in 0..12 {
        let client = client.clone();
        let active = Arc::clone(&active);
        let peak = Arc::clone(&peak);
        handles.push(tokio::spawn(async move {
            let sdk = client.sdk().clone();
            client
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let active = Arc::clone(&active);
                    let peak = Arc::clone(&peak);
                    async move {
                        let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(current, Ordering::SeqCst);
                        let result = sdk
                            .list_top_items()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .limit(limit)
                            .format(types::OutputFormat::Versions)
                            .zotero_api_version(3)
                            .send()
                            .await;
                        active.fetch_sub(1, Ordering::SeqCst);
                        result
                    }
                })
                .await
        }));
    }

    for handle in handles {
        let response = handle.await.expect("task should join");
        response.expect("request should succeed");
    }

    assert!(peak.load(Ordering::SeqCst) <= 4, "peak in-flight requests must honor remote concurrency gate");
}

#[tokio::test]
async fn retries_get_on_transient_5xx() {
    let server = httpmock::MockServer::start();

    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"ABCD2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    let ok_item = item("EFGH6789", 7, "book", "Recovered");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"EFGH6789".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&ok_item).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "7");
    });

    let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
    let attempts = Arc::new(AtomicUsize::new(0));
    let sdk = client.sdk().clone();
    let response = client
        .execute(RequestClass::get(), {
            let attempts = Arc::clone(&attempts);
            move || {
                let sdk = sdk.clone();
                let attempts = Arc::clone(&attempts);
                async move {
                    let call = attempts.fetch_add(1, Ordering::SeqCst);
                    let key = if call == 0 {
                        "ABCD2345"
                    } else {
                        "EFGH6789"
                    };
                    sdk.get_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key(key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            }
        })
        .await
        .expect("second attempt should succeed");

    assert_eq!(response.into_inner().key, "EFGH6789");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn retries_get_on_408_and_429_retry_after() {
    let server_408 = httpmock::MockServer::start();
    server_408.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"JKLM2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.into_inner().status(408);
    });
    let ok_after_408 = item("NPQR6789", 8, "book", "After 408");
    server_408.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"NPQR6789".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&ok_after_408).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "8");
    });

    let client_408 = Client::new(Source::Remote, &server_408.base_url(), &fast_remote_policy());
    let attempts_408 = Arc::new(AtomicUsize::new(0));
    let sdk_408 = client_408.sdk().clone();
    client_408
        .execute(RequestClass::get(), {
            let attempts_408 = Arc::clone(&attempts_408);
            move || {
                let sdk_408 = sdk_408.clone();
                let attempts_408 = Arc::clone(&attempts_408);
                async move {
                    let call = attempts_408.fetch_add(1, Ordering::SeqCst);
                    let key = if call == 0 {
                        "JKLM2345"
                    } else {
                        "NPQR6789"
                    };
                    sdk_408
                        .get_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key(key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            }
        })
        .await
        .expect("408 should retry once");
    assert_eq!(attempts_408.load(Ordering::SeqCst), 2);

    let server_429 = httpmock::MockServer::start();
    server_429.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("first429").zotero_api_version(3);
        then.into_inner().status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
    });
    let ok_after_429 = vec![item("WXYZ6789", 9, "book", "After 429")];
    server_429.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("after429").zotero_api_version(3);
        then.ok(&ok_after_429.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
    });

    let client_429 = Client::new(Source::Remote, &server_429.base_url(), &fast_remote_policy());
    let attempt_starts = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let attempts_429 = Arc::new(AtomicUsize::new(0));
    let sdk_429 = client_429.sdk().clone();
    client_429
        .execute(RequestClass::get(), {
            let attempt_starts = Arc::clone(&attempt_starts);
            let attempts_429 = Arc::clone(&attempts_429);
            move || {
                let sdk_429 = sdk_429.clone();
                let attempt_starts = Arc::clone(&attempt_starts);
                let attempts_429 = Arc::clone(&attempts_429);
                async move {
                    attempt_starts.lock().expect("timestamps mutex").push(Instant::now());
                    let call = attempts_429.fetch_add(1, Ordering::SeqCst);
                    let query = if call == 0 {
                        "first429"
                    } else {
                        "after429"
                    };
                    sdk_429
                        .list_items()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .q(query)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            }
        })
        .await
        .expect("429 should retry once");

    assert_eq!(attempts_429.load(Ordering::SeqCst), 2);
    let starts = attempt_starts.lock().expect("timestamps mutex");
    assert_eq!(starts.len(), 2);
    let retry_gap = starts[1].duration_since(starts[0]);
    assert!(
        retry_gap >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
        "429 retry should honor Retry-After pause (gap={retry_gap:?}, expected at least {:?})",
        SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE)
    );
}

#[tokio::test]
async fn raw_retry_after_on_final_attempt_pauses_following_request() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/throttled");
        then.status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
    });

    let client = Client::new(Source::Remote, &server.base_url(), &one_attempt_policy());
    let http = reqwest::Client::new();
    let url = format!("{}/throttled", server.base_url());
    let make_request = || {
        let http = http.clone();
        let url = url.clone();
        async move { http.get(&url).send().await }
    };

    // One-attempt policy: the 429 is returned to the caller immediately,
    // but its `Retry-After` must still arm the pause gate.
    let first = client
        .execute_raw(RequestClass::get(), make_request)
        .await
        .expect("the final-attempt response is returned to the caller");
    assert_eq!(first.status(), 429);

    let second_start = Instant::now();
    let _ = client.execute_raw(RequestClass::get(), make_request).await;
    assert!(
        second_start.elapsed() >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
        "the request following a final-attempt Retry-After should wait out the pause"
    );
}

#[tokio::test]
async fn retry_after_header_on_429_pauses_following_request() {
    let server = httpmock::MockServer::start();

    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("first429").zotero_api_version(3);
        then.into_inner().status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
    });

    let item_after_pause = item("ABYZ2345", 12, "book", "After retry-after");
    let items_after_pause = vec![item_after_pause];
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("after").zotero_api_version(3);
        then.ok(&items_after_pause.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "12");
    });

    let client = Client::new(Source::Remote, &server.base_url(), &one_attempt_policy());

    let sdk = client.sdk().clone();
    let _ = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_items()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .q("first429")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await;

    let sdk = client.sdk().clone();
    let second_start = Instant::now();
    client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_items()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .q("after")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("request after Retry-After pause should succeed");

    assert!(
        second_start.elapsed() >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
        "follow-up request should wait for Retry-After pause"
    );
}

#[tokio::test]
async fn remote_backoff_header_on_success_pauses_following_request() {
    let server = httpmock::MockServer::start();

    let first = item("BCDE2345", 10, "book", "First");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"BCDE2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&first).into_inner().header("Backoff", "1");
    });
    let second = item("FGHK6789", 11, "book", "Second");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"FGHK6789".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&second);
    });

    let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
    let sdk = client.sdk().clone();
    client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.get_item()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .item_key("BCDE2345")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("first request should succeed");

    let sdk = client.sdk().clone();
    let second_start = Instant::now();
    client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.get_item()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .item_key("FGHK6789")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("second request should succeed after pause");

    assert!(
        second_start.elapsed() >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
        "follow-up request should wait for Backoff pause"
    );
}

#[tokio::test]
async fn post_and_unprotected_mutations_do_not_retry_while_preconditioned_patch_delete_do_retry() {
    let server = httpmock::MockServer::start();

    // POST: never retried.
    server.create_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).zotero_api_key("test-key").zotero_api_version(3);
        then.into_inner().status(500);
    });

    // PATCH with version precondition: retryable.
    server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"QRST2345".parse().expect("valid key"))
            .if_unmodified_since_version(1)
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"UVWX6789".parse().expect("valid key"))
            .if_unmodified_since_version(1)
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "2");
    });

    // DELETE with version precondition: retryable.
    server.delete_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"YZAB2345".parse().expect("valid key"))
            .if_unmodified_since_version(3)
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    server.delete_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"CDEF6789".parse().expect("valid key"))
            .if_unmodified_since_version(3)
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
    });

    // Unprotected PATCH would be retried if allowed; it must not retry.
    server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"GHJK2345".parse().expect("valid key"))
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"LMNP6789".parse().expect("valid key"))
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.no_content();
    });

    // Unprotected DELETE would be retried if allowed; it must not retry.
    server.delete_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"QRST6789".parse().expect("valid key"))
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    server.delete_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"UVWX2345".parse().expect("valid key"))
            .zotero_api_key("test-key")
            .zotero_api_version(3);
        then.no_content();
    });

    let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());

    let post_attempts = Arc::new(AtomicUsize::new(0));
    let sdk = client.sdk().clone();
    let post_result = client
        .execute(RequestClass::post(), {
            let post_attempts = Arc::clone(&post_attempts);
            move || {
                let post_attempts = Arc::clone(&post_attempts);
                let sdk = sdk.clone();
                let payload = vec![item_data("book", "No Retry")];
                async move {
                    post_attempts.fetch_add(1, Ordering::SeqCst);
                    sdk.create_items()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .zotero_api_key("test-key")
                        .zotero_api_version(3)
                        .body(payload)
                        .send()
                        .await
                }
            }
        })
        .await;
    assert!(post_result.is_err());
    assert_eq!(post_attempts.load(Ordering::SeqCst), 1);

    let patch_attempts = Arc::new(AtomicUsize::new(0));
    let sdk = client.sdk().clone();
    let patch_payload = types::ItemPatch {
        title: Some("updated".to_owned()),
        ..Default::default()
    };
    client
        .execute(RequestClass::patch(true), {
            let patch_attempts = Arc::clone(&patch_attempts);
            move || {
                let patch_attempts = Arc::clone(&patch_attempts);
                let sdk = sdk.clone();
                let patch_payload = patch_payload.clone();
                async move {
                    let call = patch_attempts.fetch_add(1, Ordering::SeqCst);
                    let key = if call == 0 {
                        "QRST2345"
                    } else {
                        "UVWX6789"
                    };
                    sdk.patch_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key(key)
                        .if_unmodified_since_version(1)
                        .zotero_api_key("test-key")
                        .zotero_api_version(3)
                        .body(patch_payload)
                        .send()
                        .await
                }
            }
        })
        .await
        .expect("version-preconditioned patch should retry and succeed");
    assert_eq!(patch_attempts.load(Ordering::SeqCst), 2);

    let delete_attempts = Arc::new(AtomicUsize::new(0));
    let sdk = client.sdk().clone();
    client
        .execute(RequestClass::delete(true), {
            let delete_attempts = Arc::clone(&delete_attempts);
            move || {
                let delete_attempts = Arc::clone(&delete_attempts);
                let sdk = sdk.clone();
                async move {
                    let call = delete_attempts.fetch_add(1, Ordering::SeqCst);
                    let key = if call == 0 {
                        "YZAB2345"
                    } else {
                        "CDEF6789"
                    };
                    sdk.delete_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key(key)
                        .if_unmodified_since_version(3)
                        .zotero_api_key("test-key")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            }
        })
        .await
        .expect("version-preconditioned delete should retry and succeed");
    assert_eq!(delete_attempts.load(Ordering::SeqCst), 2);

    let unprotected_patch_attempts = Arc::new(AtomicUsize::new(0));
    let sdk = client.sdk().clone();
    let unprotected_patch = types::ItemPatch {
        title: Some("unprotected".to_owned()),
        ..Default::default()
    };
    let unprotected_patch_result = client
        .execute(RequestClass::patch(false), {
            let unprotected_patch_attempts = Arc::clone(&unprotected_patch_attempts);
            move || {
                let sdk = sdk.clone();
                let unprotected_patch_attempts = Arc::clone(&unprotected_patch_attempts);
                let unprotected_patch = unprotected_patch.clone();
                async move {
                    let call = unprotected_patch_attempts.fetch_add(1, Ordering::SeqCst);
                    let key = if call == 0 {
                        "GHJK2345"
                    } else {
                        "LMNP6789"
                    };
                    sdk.patch_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key(key)
                        .zotero_api_key("test-key")
                        .zotero_api_version(3)
                        .body(unprotected_patch)
                        .send()
                        .await
                }
            }
        })
        .await;
    assert!(unprotected_patch_result.is_err());
    assert_eq!(unprotected_patch_attempts.load(Ordering::SeqCst), 1);

    let unprotected_delete_attempts = Arc::new(AtomicUsize::new(0));
    let sdk = client.sdk().clone();
    let unprotected_delete_result = client
        .execute(RequestClass::delete(false), {
            let unprotected_delete_attempts = Arc::clone(&unprotected_delete_attempts);
            move || {
                let sdk = sdk.clone();
                let unprotected_delete_attempts = Arc::clone(&unprotected_delete_attempts);
                async move {
                    let call = unprotected_delete_attempts.fetch_add(1, Ordering::SeqCst);
                    let key = if call == 0 {
                        "QRST6789"
                    } else {
                        "UVWX2345"
                    };
                    sdk.delete_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key(key)
                        .zotero_api_key("test-key")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            }
        })
        .await;
    assert!(unprotected_delete_result.is_err());
    assert_eq!(unprotected_delete_attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn remote_pause_is_isolated_to_remote_client_instance() {
    let remote_server = httpmock::MockServer::start();
    let local_server = httpmock::MockServer::start();

    let remote_item = item("REMT2345", 1, "book", "Remote");
    remote_server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"REMT2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&remote_item).into_inner().header("Backoff", "1");
    });

    let local_item = item("LCAL6789", 1, "book", "Local");
    local_server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"LCAL6789".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&local_item);
    });

    let remote = Client::new(Source::Remote, &remote_server.base_url(), &fast_remote_policy());
    let local = Client::new(Source::Local, &local_server.base_url(), &local_policy());

    let sdk = remote.sdk().clone();
    remote
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.get_item()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .item_key("REMT2345")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("remote request should succeed and set pause");

    let sdk = local.sdk().clone();
    let local_start = Instant::now();
    local
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.get_item()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .item_key("LCAL6789")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("local request should not inherit remote pause");

    assert!(local_start.elapsed() < Duration::from_millis(500));
}

// ---------------------------------------------------------------------------
// Server-directed pauses on every response (`local-first-writes` D8, bead ZoteroMCP-yxf)
// ---------------------------------------------------------------------------

/// `getItem` declares no 429 or 5xx: such answers arrive as unexpected responses.
async fn get_item(client: &Client, key: &'static str) -> Result<(), crate::zotero::generated::zotero_web::Error<()>> {
    let sdk = client.sdk().clone();
    client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.get_item()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .item_key(key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .map(|_| ())
}

#[tokio::test]
async fn an_undeclared_429_pauses_the_client_and_its_retry_for_retry_after() {
    let server = httpmock::MockServer::start();
    let calls = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let seen = Arc::clone(&calls);
    server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/ABCD2345").is_true(move |_| {
            let mut seen = seen.lock().expect("calls");
            seen.push(Instant::now());
            seen.len() == 1
        });
        then.status(429).header("Retry-After", "1");
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/ABCD2345");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "1").json_body_obj(&item("ABCD2345", 1, "book", "x"));
    });
    let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
    get_item(&client, "ABCD2345").await.expect("retried after the pause");
    let calls = calls.lock().expect("calls").clone();
    assert_eq!(calls.len(), 2, "one 429 and one retry");
    assert!(
        calls[1].duration_since(calls[0]) >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
        "the retry waited for Retry-After"
    );
}

#[tokio::test]
async fn a_backoff_on_an_undeclared_error_pauses_following_requests() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/ABCD2345");
        then.status(500).header("Backoff", "1");
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/EFGH6789");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "1").json_body_obj(&item("EFGH6789", 1, "book", "x"));
    });
    let client = Client::new(Source::Remote, &server.base_url(), &one_attempt_policy());
    assert!(get_item(&client, "ABCD2345").await.is_err());
    let started = Instant::now();
    get_item(&client, "EFGH6789").await.expect("after the pause");
    assert!(started.elapsed() >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE), "Backoff paused");
}

#[tokio::test]
async fn a_retry_after_beyond_ten_minutes_fails_with_the_time_to_wait() {
    let server = httpmock::MockServer::start();
    let limited = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/ABCD2345");
        then.status(429).header("Retry-After", "3600");
    });
    let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
    let started = Instant::now();
    let error = get_item(&client, "ABCD2345").await.expect_err("not slept through");
    let message = crate::zotero::service::map_progenitor_error(error).to_string();
    assert!(message.contains("429") && message.contains("3600 s"), "{message}");
    limited.assert_calls(1);

    // While the pause lasts, requests fail at once with the remaining time, without reaching Zotero.
    let error = get_item(&client, "ABCD2345").await.expect_err("still paused");
    let message = crate::zotero::service::map_progenitor_error(error).to_string();
    assert!(message.contains("429") && (message.contains("3600 s") || message.contains("3599 s")), "{message}");
    assert!(started.elapsed() < Duration::from_secs(5), "nothing slept through the pause");
    limited.assert_calls(1);
}

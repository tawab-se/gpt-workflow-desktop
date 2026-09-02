//! When to try a provider request again, and for how long.
//!
//! Two different failures reach a provider call, and they deserve different
//! patience.
//!
//! A provider that answers with 429 or a 5xx is up and saying "not now", so a
//! bounded handful of attempts either succeeds or establishes that the problem
//! is not transient.
//!
//! A request that never reaches the provider at all — a dropped connection,
//! DNS failing, a laptop that suspended, a captive portal — used to fail on the
//! first attempt, because `.send().await?` propagated before any retry was
//! considered. But a network outage is the one failure where waiting genuinely
//! works: connectivity comes back on a human timescale, and the turn's prompt
//! is still in hand, so retrying costs nothing but time. These get five
//! minutes.
//!
//! Retrying is safe here because a request that never arrived cannot have been
//! charged for or acted on. A response that started and then broke is a
//! different matter and is *not* retried by this module — the provider has
//! already billed those tokens, and re-sending would pay twice for work that
//! partially happened.
//!
//! Cancellation is not handled here. The orchestrator wraps every provider call
//! in a biased `select!` against the turn's cancellation token, so Stop
//! interrupts a wait in progress rather than being queued behind it.

use std::time::Duration;

/// Attempts for a provider that answered but declined — 429 or 5xx.
///
/// Five, sharing the same backoff as a network retry: 500ms, 1s, 2s, 4s, so a
/// rate limit is waited out over about eight seconds rather than two. A busy
/// provider often needs longer than three quick tries, and the alternative is
/// handing the user an error for something that would have cleared itself.
///
/// Still bounded rather than time-based, unlike a network outage: the provider
/// is reachable and answering, so a request that is refused five times is
/// being refused for a reason more waiting will not change.
pub const MAX_STATUS_RETRIES: u32 = 5;

/// How long to keep retrying a request that could not reach the provider.
///
/// Five minutes covers the outages that resolve themselves — a dropped Wi-Fi
/// association, a VPN reconnecting, a machine waking from sleep — without
/// leaving a turn apparently alive for a network that is simply gone.
pub const NETWORK_RETRY_BUDGET: Duration = Duration::from_secs(300);

/// How long one attempt may take before it counts as failed.
///
/// Streaming a long proposal legitimately takes minutes, so this cannot be a
/// whole-request timeout. It bounds the wait for the *first byte* instead: a
/// connection that opens and then says nothing is the case that used to hang
/// forever, because `reqwest::Client::new()` sets no timeout at all and a
/// request that never errors never reaches a retry.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
pub const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(90);

/// A client that fails rather than hanging.
///
/// Deliberately no `.timeout()`: that caps the whole request, and a model
/// streaming a large file would be cut off mid-response — paid for and
/// discarded. `read_timeout` applies between bytes, so a live stream keeps
/// resetting it while a dead one does not.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(FIRST_BYTE_TIMEOUT)
        .build()
        // A builder failure here is a TLS backend problem, not a runtime
        // condition worth propagating through every provider call.
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// The first wait after a failure, doubling from there.
const INITIAL_BACKOFF: Duration = Duration::from_millis(500);

/// The longest single wait. Capped so the last minutes of the budget are not
/// spent inside one sleep: a network that returns should be noticed promptly,
/// not at the end of a two-minute backoff.
const MAX_BACKOFF: Duration = Duration::from_secs(15);

/// How long to wait before attempt `attempt + 1`, given `attempt` has failed.
///
/// Exponential, then flat at `MAX_BACKOFF`. The doubling keeps a brief blip
/// cheap; the cap keeps a long outage responsive.
pub fn backoff(attempt: u32) -> Duration {
    let doubled = INITIAL_BACKOFF
        .checked_mul(2u32.saturating_pow(attempt.saturating_sub(1)))
        .unwrap_or(MAX_BACKOFF);
    doubled.min(MAX_BACKOFF)
}

/// Whether a transport failure is worth waiting out.
///
/// A request that never reached the provider is retried. One that failed for a
/// reason more time cannot fix — a malformed URL, a body that could not be
/// serialised, a TLS certificate the machine rejects — is not: those fail the
/// same way in five minutes, and pretending otherwise leaves the user watching
/// a spinner instead of reading the error.
pub fn is_network_failure(error: &reqwest::Error) -> bool {
    // Only these three. Every caller applies this to the result of `.send()`,
    // which resolves before any of the response body has been read — so a
    // body or decode error here is not a dropped stream but a failure to get
    // the response at all, and classifying those separately would be
    // describing a case that cannot occur at this point.
    //
    // A stream that breaks *after* the response arrives is handled by the
    // consumer, not retried: those tokens are already billed.
    error.is_connect() || error.is_timeout() || error.is_request()
}

/// What to tell the user while a network failure is being waited out.
///
/// Named by cause rather than as one generic "connection problem", because the
/// three have different answers: a name that will not resolve is usually DNS
/// or a captive portal, a refused connection is usually a proxy or firewall,
/// and a timeout is usually a link that is up but not passing traffic. Someone
/// watching this is deciding whether to check their Wi-Fi or wait, and the
/// distinction is what tells them which.
///
/// `attempt` and the elapsed time are included so the message shows progress:
/// a silent five-minute wait is indistinguishable from a hang.
pub fn network_status(error: &reqwest::Error, attempt: u32, elapsed: Duration) -> String {
    // `is_connect` covers a refused socket and a failed name lookup alike, and
    // those have different answers for the user — so the source chain is read
    // to tell them apart. reqwest exposes no predicate for it, but its inner
    // errors describe themselves as "dns error" and "tcp connect error".
    let detail = error_chain(error);
    let cause = if detail.contains("dns error") || detail.contains("failed to lookup address") {
        "the provider's address could not be looked up — DNS is not responding"
    } else if detail.contains("connection refused") {
        "the connection was refused — a proxy or firewall may be blocking it"
    } else if error.is_timeout() || detail.contains("timed out") {
        "the connection timed out"
    } else if error.is_connect() {
        "the provider could not be reached — the network appears to be down"
    } else {
        "the request could not be sent"
    };

    let remaining = NETWORK_RETRY_BUDGET.saturating_sub(elapsed).as_secs();
    format!(
        "Retrying: {cause}. Attempt {attempt}, trying for up to {} more seconds.",
        remaining
    )
}

/// Every message in an error's source chain, lowercased.
///
/// The specific cause of a connect failure lives in the inner error rather
/// than on `reqwest::Error` itself, and there is no predicate for it.
fn error_chain(error: &reqwest::Error) -> String {
    let mut text = String::new();
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = source {
        text.push_str(&current.to_string().to_lowercase());
        text.push(' ');
        source = current.source();
    }
    text
}

/// Whether the wait so far leaves room for another attempt.
pub fn within_budget(elapsed: Duration) -> bool {
    elapsed < NETWORK_RETRY_BUDGET
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_then_settles_at_the_cap() {
        assert_eq!(backoff(1), Duration::from_millis(500));
        assert_eq!(backoff(2), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(2));
        assert_eq!(backoff(4), Duration::from_secs(4));
        assert_eq!(backoff(5), Duration::from_secs(8));
        assert_eq!(backoff(6), MAX_BACKOFF);
        assert_eq!(backoff(7), MAX_BACKOFF);
    }

    /// A large attempt count must not overflow into a nonsensical wait — the
    /// loop is bounded by time, not by attempts, so this is reachable.
    #[test]
    fn a_very_late_attempt_still_waits_the_cap() {
        assert_eq!(backoff(64), MAX_BACKOFF);
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF);
    }

    /// A rate limit is the common case for this path, so how long five
    /// attempts actually waits is worth stating rather than inferring from a
    /// constant.
    #[test]
    fn five_status_attempts_wait_about_eight_seconds() {
        let total: Duration = (1..MAX_STATUS_RETRIES).map(backoff).sum();
        assert_eq!(MAX_STATUS_RETRIES, 5);
        assert_eq!(total, Duration::from_millis(7_500));
    }

    /// The budget is what ends a network retry, so the boundary matters.
    #[test]
    fn the_budget_runs_out_at_five_minutes() {
        assert!(within_budget(Duration::from_secs(0)));
        assert!(within_budget(Duration::from_secs(299)));
        assert!(!within_budget(NETWORK_RETRY_BUDGET));
        assert!(!within_budget(Duration::from_secs(301)));
    }

    /// Roughly how many attempts five minutes buys, as a guard against a
    /// backoff change quietly turning the budget into two attempts.
    #[test]
    fn the_budget_allows_a_useful_number_of_attempts() {
        let mut elapsed = Duration::ZERO;
        let mut attempts = 0u32;
        while within_budget(elapsed) {
            attempts += 1;
            elapsed += backoff(attempts);
        }
        assert!(
            (20..=40).contains(&attempts),
            "five minutes should buy 20-40 attempts, got {attempts}",
        );
    }
}

/// Against a real socket, because the classification decides whether the app
/// waits five minutes or gives up immediately — and `reqwest`'s error
/// predicates are easy to get subtly wrong by reading the docs alone.
#[cfg(test)]
mod transport_tests {
    use super::*;

    #[tokio::test]
    async fn a_refused_connection_is_worth_retrying() {
        // A port nothing is listening on: bind to learn a free one, then drop.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let error = client()
            .post(format!("http://127.0.0.1:{port}/v1/responses"))
            .json(&serde_json::json!({}))
            .send()
            .await
            .expect_err("nothing is listening");
        assert!(
            is_network_failure(&error),
            "a refused connection must be retried, got {error:?}",
        );
    }

    /// A name that cannot resolve is the dropped-Wi-Fi case: DNS is the first
    /// thing to fail, and it must be waited out rather than reported.
    #[tokio::test]
    async fn an_unresolvable_host_is_worth_retrying() {
        let error = client()
            .post("http://this-host-does-not-exist.invalid/v1/responses")
            .json(&serde_json::json!({}))
            .send()
            .await
            .expect_err("`.invalid` never resolves");
        assert!(
            is_network_failure(&error),
            "a DNS failure must be retried, got {error:?}",
        );
    }

    /// The client must not cap the whole request: a long proposal streams for
    /// minutes, and cutting it off would discard tokens already paid for.
    #[test]
    fn the_client_bounds_silence_rather_than_total_duration() {
        // Asserted through the constants the builder is given, since reqwest
        // exposes no getter for them.
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(20));
        assert_eq!(FIRST_BYTE_TIMEOUT, Duration::from_secs(90));
        assert!(
            FIRST_BYTE_TIMEOUT < NETWORK_RETRY_BUDGET,
            "one silent attempt must not consume the whole retry budget",
        );
    }
}

/// The wording matters as much as the retry: this is what the user reads for
/// up to five minutes, so it has to say the cause and show progress.
#[cfg(test)]
mod status_tests {
    use super::*;

    async fn connect_failure() -> reqwest::Error {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        client()
            .post(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .expect_err("nothing is listening")
    }

    #[tokio::test]
    async fn an_unreachable_provider_says_so_and_names_the_cause() {
        let error = connect_failure().await;
        let text = network_status(&error, 1, Duration::from_secs(0));
        assert!(text.starts_with("Retrying:"), "{text}");
        assert!(
            text.contains("refused"),
            "a refused socket must say so, not just 'a problem': {text}",
        );
        assert!(text.contains("Attempt 1"), "{text}");
    }

    /// The two `is_connect` causes have different answers for the user — check
    /// DNS, or check a proxy — so they must not read identically.
    #[tokio::test]
    async fn dns_and_refused_are_told_apart() {
        let refused = connect_failure().await;
        let dns = client()
            .post("http://this-host-does-not-exist.invalid/")
            .send()
            .await
            .expect_err("`.invalid` never resolves");

        let refused_text = network_status(&refused, 1, Duration::ZERO);
        let dns_text = network_status(&dns, 1, Duration::ZERO);
        assert!(refused_text.contains("refused"), "{refused_text}");
        assert!(dns_text.contains("DNS"), "{dns_text}");
        assert_ne!(refused_text, dns_text);
    }

    /// A five-minute wait with no visible progress is indistinguishable from a
    /// hang, so the remaining budget is counted down.
    #[tokio::test]
    async fn the_message_counts_down_the_remaining_budget() {
        let error = connect_failure().await;
        let early = network_status(&error, 2, Duration::from_secs(10));
        let late = network_status(&error, 20, Duration::from_secs(280));
        assert!(early.contains("290 more seconds"), "{early}");
        assert!(late.contains("20 more seconds"), "{late}");
        assert!(late.contains("Attempt 20"), "{late}");
    }

    /// Past the budget the countdown must not wrap around into a huge number.
    #[tokio::test]
    async fn an_overrun_budget_reads_as_zero_rather_than_wrapping() {
        let error = connect_failure().await;
        let text = network_status(&error, 30, Duration::from_secs(600));
        assert!(text.contains("0 more seconds"), "{text}");
    }
}

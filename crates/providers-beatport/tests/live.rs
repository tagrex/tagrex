//! Live check of Beatport (#1037). It goes to the real API, so it is ignored in
//! the normal test suite. Run it with a current access token of a signed-in
//! account:
//!
//! ```text
//! BEATPORT_ACCESS_TOKEN=xxxxx cargo test -p tagrex-providers-beatport --test live --no-fail-fast -- --ignored --nocapture
//! ```
//!
//! The sign-in needs the public client id that the API documentation page
//! carries (see `src/auth.rs`). That part needs no token, so it is checked on
//! every run: when the page stops giving the id, no one can sign in.
//!
//! The catalogue answers only a signed-in account, and the sign-in is a
//! browser window. An access token is valid for some hours, so without
//! `BEATPORT_ACCESS_TOKEN` the release fetch and the search are skipped with a
//! notice, and a token that the API refuses gives a notice to renew it, not a
//! failure. The check never renews a token: a renewal replaces the refresh
//! token, which would sign the app out. See `crates/providers-discogs/tests/canary/mod.rs` for all
//! the sources.

#[path = "../../providers-discogs/tests/canary/mod.rs"]
mod canary;

use canary::{pause, secret, with_retry, Canary, Field, KnownRelease, KnownSearch};
use tagrex_core::provider::{MetadataProvider, ReleaseId, SearchQuery};
use tagrex_providers_beatport::{auth, BeatportProvider};

/// A release with its label, catalogue number, genres and BPM and key on its
/// tracks, as the store states them for every release.
const RELEASE: KnownRelease = KnownRelease {
    id: "7673396",
    title: "Ride My Tempo",
    artist: None,
    fields: &[
        Field::Year,
        Field::Label,
        Field::CatalogNumber,
        Field::Genre,
        Field::TrackBpm,
        Field::TrackKey,
        Field::Cover,
    ],
};

const SEARCH: KnownSearch = KnownSearch {
    text: "Ride My Tempo",
    title: "Ride My Tempo",
    id: None,
};

/// A number that the text search of the store does not find (#1044).
const NUMBER: KnownSearch = KnownSearch {
    text: "00EC3ADB5X",
    title: "Ethereal Pulses",
    id: Some("4628648"),
};

#[test]
#[ignore = "goes to the real Beatport API; run with --ignored"]
fn beatport_still_returns_the_mapped_fields() {
    let mut canary = Canary::new("Beatport").with_expiring_credential("BEATPORT_ACCESS_TOKEN");

    // The id is not printed: the log needs only whether it came back.
    let client_id =
        auth::agent(None).and_then(|agent| with_retry(|| auth::fetch_client_id(&agent)));
    match client_id {
        Ok(id) if !id.trim().is_empty() => {}
        Ok(_) => canary.fail("sign-in page", "the client id is empty"),
        Err(err) => canary.fail("sign-in page", format!("no client id: {err}")),
    }

    let Some(token) = secret("BEATPORT_ACCESS_TOKEN") else {
        canary.skip(
            "the release fetch and the search",
            "BEATPORT_ACCESS_TOKEN",
            "Beatport answers only a signed-in account.",
        );
        canary.finish();
        return;
    };
    pause();
    let provider = BeatportProvider::new(token);

    let release = with_retry(|| provider.fetch_release(&ReleaseId(RELEASE.id.to_string())));
    canary.release(&RELEASE, release);
    pause();

    let query = SearchQuery {
        album: Some(SEARCH.text.to_string()),
        per_page: 10,
        ..SearchQuery::default()
    };
    canary.search(&SEARCH, with_retry(|| provider.search(&query)));
    pause();

    let query = SearchQuery {
        catalog_number: Some(NUMBER.text.to_string()),
        per_page: 10,
        ..SearchQuery::default()
    };
    canary.search(&NUMBER, with_retry(|| provider.search(&query)));
    canary.finish();
}

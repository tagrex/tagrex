//! Live check of Soundeo (#1037). It reads the real site, so it is ignored in
//! the normal test suite. Run it with:
//!
//! ```text
//! cargo test -p tagrex-providers-soundeo --test live --no-fail-fast -- --ignored --nocapture
//! ```
//!
//! Soundeo needs no token. The site states no BPM or key, so the provider maps
//! none and the check asks for none. See
//! `crates/providers-discogs/tests/canary/mod.rs` for all the sources.

#[path = "../../providers-discogs/tests/canary/mod.rs"]
mod canary;

use canary::{pause, with_retry, Canary, Field, KnownRelease, KnownSearch};
use tagrex_core::provider::{MetadataProvider, ReleaseId, SearchQuery};
use tagrex_providers_soundeo::SoundeoProvider;

/// The album of 2007, with its label, barcode, styles and cover.
const RELEASE: KnownRelease = KnownRelease {
    id: "https://soundeo.com/release/burial-untrue-83689.html",
    title: "Untrue",
    artist: Some("Burial"),
    fields: &[
        Field::Year,
        Field::Label,
        Field::CatalogNumber,
        Field::Genre,
        Field::Cover,
    ],
};

const SEARCH: KnownSearch = KnownSearch {
    text: "Burial Untrue",
    title: "Untrue",
    id: Some("https://soundeo.com/release/burial-untrue-83689.html"),
};

#[test]
#[ignore = "reads the real Soundeo site; run with --ignored"]
fn soundeo_still_returns_the_mapped_fields() {
    let mut canary = Canary::new("Soundeo");
    let provider = SoundeoProvider::new();

    let release = with_retry(|| provider.fetch_release(&ReleaseId(RELEASE.id.to_string())));
    canary.release(&RELEASE, release);
    pause();

    let query = SearchQuery {
        album: Some(SEARCH.text.to_string()),
        per_page: 10,
        ..SearchQuery::default()
    };
    canary.search(&SEARCH, with_retry(|| provider.search(&query)));
    canary.finish();
}

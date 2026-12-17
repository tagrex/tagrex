//! Live check of Bandcamp (#1037). It reads the real site, so it is ignored in
//! the normal test suite. Run it with:
//!
//! ```text
//! cargo test -p tagrex-providers-bandcamp --test live --no-fail-fast -- --ignored --nocapture
//! ```
//!
//! Bandcamp needs no token. The page states no label, catalogue number, BPM or
//! key, so the provider maps none and the check asks for none. See
//! `crates/providers-discogs/tests/canary/mod.rs` for all the sources.

#[path = "../../providers-discogs/tests/canary/mod.rs"]
mod canary;

use canary::{pause, with_retry, Canary, Field, KnownRelease, KnownSearch};
use tagrex_core::provider::{MetadataProvider, ReleaseId, SearchQuery};
use tagrex_providers_bandcamp::BandcampProvider;

/// An album of 2007 on the artist's own page, with tags and cover art.
const RELEASE: KnownRelease = KnownRelease {
    id: "https://burial.bandcamp.com/album/untrue",
    title: "Untrue",
    artist: Some("Burial"),
    fields: &[Field::Year, Field::Genre, Field::Cover],
};

const SEARCH: KnownSearch = KnownSearch {
    text: "Burial Untrue",
    title: "Untrue",
    id: Some("https://burial.bandcamp.com/album/untrue"),
};

#[test]
#[ignore = "reads the real Bandcamp site; run with --ignored"]
fn bandcamp_still_returns_the_mapped_fields() {
    let mut canary = Canary::new("Bandcamp");
    let provider = BandcampProvider::new();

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

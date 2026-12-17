//! Live check of MusicBrainz (#1037). It goes to the real API, so it is ignored
//! in the normal test suite. Run it with:
//!
//! ```text
//! cargo test -p tagrex-providers-musicbrainz --test live --no-fail-fast -- --ignored --nocapture
//! ```
//!
//! MusicBrainz needs no token. It asks for at most one request a second, so the
//! check waits between its two requests. See
//! `crates/providers-discogs/tests/canary/mod.rs` for all the sources.

#[path = "../../providers-discogs/tests/canary/mod.rs"]
mod canary;

use canary::{pause, with_retry, Canary, Field, KnownRelease, KnownSearch};
use tagrex_core::provider::{MetadataProvider, ReleaseId, SearchQuery};
use tagrex_providers_musicbrainz::MusicBrainzProvider;

/// The French CD of 1997: two labels with catalogue numbers, genres and a front
/// cover in the Cover Art Archive.
const RELEASE: KnownRelease = KnownRelease {
    id: "647d7016-2683-42c6-b027-83114a7c3eec",
    title: "Homework",
    artist: Some("Daft Punk"),
    fields: &[
        Field::Year,
        Field::Label,
        Field::CatalogNumber,
        Field::Genre,
        Field::Cover,
    ],
};

const SEARCH: KnownSearch = KnownSearch {
    text: "Daft Punk Homework",
    title: "Homework",
    id: None,
};

#[test]
#[ignore = "goes to the real MusicBrainz API; run with --ignored"]
fn musicbrainz_still_returns_the_mapped_fields() {
    let mut canary = Canary::new("MusicBrainz");
    let provider = MusicBrainzProvider::new();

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

//! Live check of Discogs (#1037). It goes to the real API, so it is ignored in
//! the normal test suite. Run it with a personal token:
//!
//! ```text
//! DISCOGS_TOKEN=xxxxx cargo test -p tagrex-providers-discogs --test live --no-fail-fast -- --ignored --nocapture
//! ```
//!
//! The issue asks for a token only for the search, but Discogs answers no
//! request without a token, not even a release fetch (HTTP 401). So without
//! `DISCOGS_TOKEN` the whole check is skipped with a notice that says so. See `canary/mod.rs` for all the sources.

mod canary;

use canary::{pause, secret, with_retry, Canary, Field, KnownRelease, KnownSearch};
use tagrex_core::provider::{MetadataProvider, ReleaseId, SearchQuery};
use tagrex_providers_discogs::DiscogsProvider;

/// The first release in the database: an old, complete entry with a label, a
/// catalogue number, a genre, a style and images.
const RELEASE: KnownRelease = KnownRelease {
    id: "1",
    title: "Stockholm",
    artist: Some("The Persuader"),
    fields: &[
        Field::Year,
        Field::Label,
        Field::CatalogNumber,
        Field::Genre,
        Field::Cover,
    ],
};

const SEARCH: KnownSearch = KnownSearch {
    text: "The Persuader Stockholm",
    title: "Stockholm",
    id: None,
};

#[test]
#[ignore = "goes to the real Discogs API; run with --ignored"]
fn discogs_still_returns_the_mapped_fields() {
    let mut canary = Canary::new("Discogs");
    let Some(token) = secret("DISCOGS_TOKEN") else {
        canary.skip(
            "the release fetch and the search",
            "DISCOGS_TOKEN",
            "Discogs answers no request without a token, not even a release fetch.",
        );
        return;
    };
    let provider = DiscogsProvider::new(token);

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

/// The checks themselves, with no network.
mod checks {
    use super::canary::*;
    use tagrex_core::provider::{
        ProviderError, Release, ReleaseCandidate, ReleaseId, ReleaseLabel, ReleaseTrack,
    };

    fn track(position: &str, title: &str) -> ReleaseTrack {
        ReleaseTrack {
            position: position.to_string(),
            disc: None,
            artist: None,
            title: title.to_string(),
            duration_secs: None,
            isrc: None,
            bpm: None,
            key: None,
            section: None,
            composers: Vec::new(),
            lyricists: Vec::new(),
            remixers: Vec::new(),
        }
    }

    fn release() -> Release {
        Release {
            id: ReleaseId("1".to_string()),
            artist: "The Artist".to_string(),
            title: "The Title".to_string(),
            year: Some(1999),
            genres: vec!["Electronic".to_string()],
            styles: Vec::new(),
            tracks: vec![track("A", "One"), track("B", "Two")],
            labels: vec![ReleaseLabel {
                name: "Label".to_string(),
                catalog_number: Some("CAT 1".to_string()),
            }],
            country: None,
            format: None,
            disc_total: None,
            url: None,
            cover_image_url: Some("https://example.com/cover.jpg".to_string()),
            images: Vec::new(),
            original_date: None,
            release_types: Vec::new(),
            compilation: false,
            master_id: None,
        }
    }

    const KNOWN: KnownRelease = KnownRelease {
        id: "1",
        title: "title",
        artist: Some("artist"),
        fields: &[
            Field::Year,
            Field::Label,
            Field::CatalogNumber,
            Field::Genre,
            Field::Cover,
        ],
    };

    #[test]
    fn a_complete_release_has_no_problems() {
        assert_eq!(release_problems(&KNOWN, &release()), Vec::<String>::new());
    }

    #[test]
    fn each_missing_field_is_named() {
        let mut bare = release();
        bare.year = None;
        bare.labels.clear();
        bare.genres.clear();
        bare.cover_image_url = Some("http://example.com/cover.jpg".to_string());
        bare.tracks[1].position = " ".to_string();
        bare.tracks[0].title = String::new();
        assert_eq!(
            release_problems(&KNOWN, &bare),
            [
                "no title on track 1",
                "no position on track 2",
                "no year",
                "no label",
                "no catalogue number",
                "no genre or style",
                "no cover image address",
            ]
        );
    }

    #[test]
    fn a_label_without_a_catalogue_number_is_no_catalogue_number() {
        let mut release = release();
        release.labels[0].catalog_number = Some(" ".to_string());
        assert_eq!(release_problems(&KNOWN, &release), ["no catalogue number"]);
    }

    #[test]
    fn a_style_counts_as_a_genre_and_bpm_and_key_need_one_track() {
        let mut release = release();
        release.genres.clear();
        release.styles = vec!["Deep House".to_string()];
        let known = KnownRelease {
            fields: &[Field::Genre, Field::TrackBpm, Field::TrackKey],
            ..KNOWN
        };
        assert_eq!(
            release_problems(&known, &release),
            ["no track BPM", "no track key"]
        );
        release.tracks[1].bpm = Some(124);
        release.tracks[1].key = Some("Am".to_string());
        assert!(release_problems(&known, &release).is_empty());
    }

    #[test]
    fn a_wrong_title_or_artist_and_an_empty_tracklist_are_named() {
        let mut release = release();
        release.title = "Another".to_string();
        release.artist = " ".to_string();
        release.tracks.clear();
        assert_eq!(
            release_problems(&KNOWN, &release),
            [
                "title \"Another\" does not contain \"title\"",
                "no artist",
                "no tracklist",
            ]
        );
    }

    #[test]
    fn a_missing_field_message_names_the_source_and_the_release() {
        let mut bare = release();
        bare.year = None;
        let mut canary = Canary::new("Source");
        canary.release(&KNOWN, Ok(bare));
        canary.release(&KNOWN, Err(ProviderError::NotFound));
        let panic = std::panic::catch_unwind(move || canary.finish()).unwrap_err();
        let message = panic.downcast_ref::<String>().unwrap();
        assert!(message.contains("Source, release 1: no year"), "{message}");
        assert!(
            message.contains("Source, release 1: the fetch failed: release not found"),
            "{message}"
        );
    }

    fn hit(id: &str, title: &str) -> ReleaseCandidate {
        ReleaseCandidate::from_release(&Release {
            id: ReleaseId(id.to_string()),
            title: title.to_string(),
            ..release()
        })
    }

    #[test]
    fn a_search_must_find_the_title_and_the_known_release() {
        let known = KnownSearch {
            text: "query",
            title: "wanted",
            id: Some("7"),
        };
        assert_eq!(search_problems(&known, &[]), ["no hits"]);
        assert_eq!(
            search_problems(&known, &[hit("8", "Other")]),
            [
                "no hit with a title that contains \"wanted\"",
                "the release 7 is not among the hits",
            ]
        );
        assert!(search_problems(&known, &[hit("8", "Other"), hit("7", "The Wanted")]).is_empty());
    }

    #[test]
    fn an_error_other_than_a_rate_limit_is_not_tried_again() {
        let mut calls = 0;
        let result: Result<(), _> = with_retry(|| {
            calls += 1;
            Err(ProviderError::NotFound)
        });
        assert!(matches!(result, Err(ProviderError::NotFound)));
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_refused_expiring_credential_is_a_notice_not_a_failure() {
        let auth = || ProviderError::Auth("HTTP 401".to_string());
        let mut canary = Canary::new("Source").with_expiring_credential("SOURCE_TOKEN");
        canary.release(&KNOWN, Err(auth()));
        canary.search(
            &KnownSearch {
                text: "query",
                title: "wanted",
                id: None,
            },
            Err(auth()),
        );
        assert!(canary.problems().is_empty(), "{:?}", canary.problems());
        // Any other error of the same source still fails it.
        canary.release(&KNOWN, Err(ProviderError::NotFound));
        assert_eq!(
            canary.problems(),
            ["Source, release 1: the fetch failed: release not found"]
        );
    }

    #[test]
    fn a_refused_credential_that_does_not_expire_is_a_failure() {
        let mut canary = Canary::new("Source");
        canary.release(&KNOWN, Err(ProviderError::Auth("HTTP 401".to_string())));
        assert_eq!(
            canary.problems(),
            ["Source, release 1: the fetch failed: authentication failed: HTTP 401"]
        );
    }

    #[test]
    fn a_workflow_message_keeps_remote_text_on_one_line() {
        assert_eq!(
            workflow_escape("100% done\r\n::error::forged"),
            "100%25 done%0D%0A::error::forged"
        );
    }
}

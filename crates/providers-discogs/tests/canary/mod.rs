//! Live checks of the online sources (#1037), shared by the `tests/live.rs` of
//! each provider crate.
//!
//! Each check looks up one known, old and complete release through the
//! provider's own code, by its id or page address, and runs one search. It
//! fails when a field that TagRex maps stops coming back. The message names the
//! source, the release and the field.
//!
//! The checks go to the real sites, so they are `#[ignore]` and never run in
//! `cargo test --workspace`. The workflow `.github/workflows/canary.yml` runs
//! them once a week. Run all of them locally with one command:
//!
//! ```text
//! cargo test -p tagrex-providers-discogs -p tagrex-providers-musicbrainz -p tagrex-providers-beatport -p tagrex-providers-bandcamp -p tagrex-providers-soundeo --test live --no-fail-fast -- --ignored --nocapture
//! ```
//!
//! `--no-fail-fast` runs the check of every source, also after one failed. To
//! run the check of one source, give only its package.
//!
//! Discogs answers no request without a token, not even a release fetch, so its
//! whole check needs a personal token in `DISCOGS_TOKEN`. Beatport answers only
//! a signed-in account: its release fetch and search need a current access
//! token in `BEATPORT_ACCESS_TOKEN`. Without the variable, those parts are
//! skipped with a notice. Beatport's sign-in page is checked always, as it needs
//! no token. A Beatport token that the API refuses (they expire in hours) gives
//! a notice too, not a failure.
//!
//! This file is not a test target of its own. The other crates include it with
//! `#[path]`, so that every source is checked in the same way.

#![allow(dead_code)]

use std::time::Duration;

use tagrex_core::provider::{ProviderError, Release, ReleaseCandidate};

/// The fields after title, artist and tracklist that a source states. A
/// check asks only for the fields that its provider maps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Year,
    Label,
    CatalogNumber,
    /// A genre or a style.
    Genre,
    /// A BPM on at least one track.
    TrackBpm,
    /// A musical key on at least one track.
    TrackKey,
    /// An `https` address of the cover image.
    Cover,
}

impl Field {
    fn name(self) -> &'static str {
        match self {
            Field::Year => "year",
            Field::Label => "label",
            Field::CatalogNumber => "catalogue number",
            Field::Genre => "genre or style",
            Field::TrackBpm => "track BPM",
            Field::TrackKey => "track key",
            Field::Cover => "cover image address",
        }
    }
}

/// A known release and what it must come back with.
pub struct KnownRelease {
    /// The release id or page address that the provider fetches.
    pub id: &'static str,
    /// Text that the title contains, in any case.
    pub title: &'static str,
    /// Text that the artist contains, in any case. `None` only asks for an
    /// artist.
    pub artist: Option<&'static str>,
    pub fields: &'static [Field],
}

/// One search and the hit it must find.
pub struct KnownSearch {
    pub text: &'static str,
    /// Text that the title of at least one hit contains, in any case.
    pub title: &'static str,
    /// The id of the known release, when the search must find that release.
    pub id: Option<&'static str>,
}

/// The problems that the checks of one source found.
pub struct Canary {
    source: &'static str,
    problems: Vec<String>,
    /// The variable of a credential that expires on its own. When it is set,
    /// a refused credential is a notice, not a problem of the source.
    expiring: Option<&'static str>,
}

impl Canary {
    pub fn new(source: &'static str) -> Self {
        Self {
            source,
            problems: Vec::new(),
            expiring: None,
        }
    }

    /// Checks with a credential from `variable` that expires on its own: an
    /// authentication error then gives a notice to renew it, as the source
    /// itself did not change.
    pub fn with_expiring_credential(mut self, variable: &'static str) -> Self {
        self.expiring = Some(variable);
        self
    }

    /// Skip a check that needs a credential, with a notice in the log that
    /// says why. The notice names the variable, never its value.
    pub fn skip(&self, what: &str, variable: &str, why: &str) {
        notice(&format!(
            "{}: {what} skipped, {variable} is not set. {why}",
            self.source
        ));
    }

    /// Record a problem of a check that is not a release or a search. `at`
    /// names what was checked.
    pub fn fail(&mut self, at: &str, message: impl std::fmt::Display) {
        self.problem(format!("{}, {at}: {message}", self.source));
    }

    /// The problems found so far.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    fn problem(&mut self, message: String) {
        if on_actions() {
            println!(
                "::error title={} check::{}",
                self.source,
                workflow_escape(&message)
            );
        }
        self.problems.push(message);
    }

    /// Whether `err` is a refused credential that expires on its own. Gives
    /// the notice to renew it.
    fn expired(&self, what: &str, err: &ProviderError) -> bool {
        let (Some(variable), ProviderError::Auth(_)) = (self.expiring, err) else {
            return false;
        };
        notice(&format!(
            "{}: {what} skipped, the token has expired; renew {variable}",
            self.source
        ));
        true
    }

    /// Check a fetched release against what it must come back with.
    pub fn release(&mut self, known: &KnownRelease, result: Result<Release, ProviderError>) {
        let at = format!("{}, release {}", self.source, known.id);
        let release = match result {
            Ok(release) => release,
            Err(err) if self.expired("the release fetch", &err) => return,
            Err(err) => return self.problem(format!("{at}: the fetch failed: {err}")),
        };
        for problem in release_problems(known, &release) {
            self.problem(format!("{at}: {problem}"));
        }
    }

    /// Check the hits of a search.
    pub fn search(
        &mut self,
        known: &KnownSearch,
        result: Result<Vec<ReleaseCandidate>, ProviderError>,
    ) {
        let at = format!("{}, search \"{}\"", self.source, known.text);
        let hits = match result {
            Ok(hits) => hits,
            Err(err) if self.expired("the search", &err) => return,
            Err(err) => return self.problem(format!("{at}: the search failed: {err}")),
        };
        for problem in search_problems(known, &hits) {
            self.problem(format!("{at}: {problem}"));
        }
    }

    /// Fail the test when a check found a problem.
    pub fn finish(self) {
        if !self.problems.is_empty() {
            panic!(
                "{} check failed:\n  {}",
                self.source,
                self.problems.join("\n  ")
            );
        }
        println!("{}: all checks passed", self.source);
    }
}

fn contains(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// What a fetched release lacks, one line for each field.
pub fn release_problems(known: &KnownRelease, release: &Release) -> Vec<String> {
    let mut problems = Vec::new();
    if release.title.trim().is_empty() {
        problems.push("no title".to_string());
    } else if !contains(&release.title, known.title) {
        problems.push(format!(
            "title \"{}\" does not contain \"{}\"",
            release.title, known.title
        ));
    }
    if release.artist.trim().is_empty() {
        problems.push("no artist".to_string());
    } else if let Some(artist) = known.artist {
        if !contains(&release.artist, artist) {
            problems.push(format!(
                "artist \"{}\" does not contain \"{artist}\"",
                release.artist
            ));
        }
    }
    if release.tracks.is_empty() {
        problems.push("no tracklist".to_string());
    }
    for (index, track) in release.tracks.iter().enumerate() {
        if track.position.trim().is_empty() {
            problems.push(format!("no position on track {}", index + 1));
        }
        if track.title.trim().is_empty() {
            problems.push(format!("no title on track {}", index + 1));
        }
    }
    for field in known.fields {
        let present = match field {
            Field::Year => release.year.is_some(),
            Field::Label => release
                .labels
                .iter()
                .any(|label| !label.name.trim().is_empty()),
            Field::CatalogNumber => release.labels.iter().any(|label| {
                label
                    .catalog_number
                    .as_deref()
                    .is_some_and(|number| !number.trim().is_empty())
            }),
            Field::Genre => release
                .genres
                .iter()
                .chain(&release.styles)
                .any(|genre| !genre.trim().is_empty()),
            Field::TrackBpm => release.tracks.iter().any(|track| track.bpm.is_some()),
            Field::TrackKey => release
                .tracks
                .iter()
                .any(|track| track.key.as_deref().is_some_and(|key| !key.is_empty())),
            Field::Cover => release
                .cover_image_url
                .as_deref()
                .is_some_and(|url| url.starts_with("https://")),
        };
        if !present {
            problems.push(format!("no {}", field.name()));
        }
    }
    problems
}

/// What a search lacks: hits, the expected title, the known release.
pub fn search_problems(known: &KnownSearch, hits: &[ReleaseCandidate]) -> Vec<String> {
    if hits.is_empty() {
        return vec!["no hits".to_string()];
    }
    let mut problems = Vec::new();
    for (index, hit) in hits.iter().enumerate() {
        if hit.id.0.trim().is_empty() {
            problems.push(format!("no id on hit {}", index + 1));
        }
    }
    if !hits.iter().any(|hit| contains(&hit.title, known.title)) {
        problems.push(format!(
            "no hit with a title that contains \"{}\"",
            known.title
        ));
    }
    if let Some(id) = known.id {
        if !hits.iter().any(|hit| hit.id.0 == id) {
            problems.push(format!("the release {id} is not among the hits"));
        }
    }
    if !hits.iter().any(|hit| !hit.artist.trim().is_empty()) {
        problems.push("no hit with an artist".to_string());
    }
    problems
}

/// Call a source again after a rate limit or a network error, as the app does.
/// A busy server is not a changed site. Other errors return at once.
pub fn with_retry<T>(
    mut call: impl FnMut() -> Result<T, ProviderError>,
) -> Result<T, ProviderError> {
    const ATTEMPTS: u64 = 4;
    let mut attempt = 1;
    loop {
        let wait = match call() {
            Err(ProviderError::RateLimited { retry_after_secs }) if attempt < ATTEMPTS => {
                retry_after_secs.clamp(2, 30)
            }
            Err(ProviderError::Network(_)) if attempt < ATTEMPTS => 5,
            other => return other,
        };
        std::thread::sleep(Duration::from_secs(wait * attempt));
        attempt += 1;
    }
}

/// Wait between two requests to one source, to stay inside its rate limit.
pub fn pause() {
    std::thread::sleep(Duration::from_millis(1500));
}

/// A credential from the environment, or `None` when it is not set or empty.
pub fn secret(variable: &str) -> Option<String> {
    std::env::var(variable)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn on_actions() -> bool {
    std::env::var("GITHUB_ACTIONS").is_ok_and(|value| value == "true")
}

/// A message as a workflow command takes it. The text can come from a remote
/// site, and a line break in it would end the command and start a new one.
pub fn workflow_escape(message: &str) -> String {
    message
        .replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn notice(message: &str) {
    if on_actions() {
        println!("::notice title=Source check::{}", workflow_escape(message));
    } else {
        println!("notice: {message}");
    }
}

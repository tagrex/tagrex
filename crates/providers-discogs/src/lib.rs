//! Discogs metadata provider.
//!
//! Authentication: personal user token, entered by the user in settings, sent
//! as an `Authorization: Discogs token=…` header. Discogs also requires a
//! descriptive `User-Agent`; requests without one are rejected.
//!
//! Rate limit: 60 requests/minute for authenticated requests — plenty for
//! tagging, but 429 responses are honored and surfaced as
//! [`ProviderError::RateLimited`] with the `Retry-After` value.
//!
//! Known data quirk handled here: Discogs disambiguates artist names with a
//! numeric suffix, e.g. `Artist (3)`. That suffix is stripped through the core
//! transform pipeline ([`StripDiscogsSuffix`]) before the mapped data leaves
//! the provider.
//!
//! HTTP is blocking (`ureq`), matching the worker-thread model in
//! architecture.md. The response-mapping logic is factored into pure functions
//! so it can be unit-tested against fixture JSON with no network.

use serde_json::Value;
use tagrex_core::provider::{
    disc_from_position, FetchedImage, MetadataProvider, ProviderError, Release, ReleaseCandidate,
    ReleaseId, ReleaseImage, ReleaseLabel, ReleaseTrack, SearchQuery,
};
use tagrex_core::transform::{TransformChain, TransformStep};

const API_BASE: &str = "https://api.discogs.com";
const USER_AGENT: &str = concat!(
    "TagRex/",
    env!("CARGO_PKG_VERSION"),
    " +https://github.com/tagrex/tagrex"
);

#[derive(Clone)]
pub struct DiscogsProvider {
    agent: ureq::Agent,
    token: String,
}

impl DiscogsProvider {
    pub fn new(token: impl Into<String>) -> Self {
        Self::build(token, None).expect("no proxy can't fail")
    }

    /// Like [`new`](Self::new) but routing requests through an HTTP/SOCKS proxy
    /// when `proxy` is a non-empty URL (e.g. `http://host:port`). An invalid
    /// proxy URL is reported rather than silently ignored.
    pub fn with_proxy(
        token: impl Into<String>,
        proxy: Option<&str>,
    ) -> Result<Self, ProviderError> {
        Self::build(token, proxy.filter(|p| !p.trim().is_empty()))
    }

    fn build(token: impl Into<String>, proxy: Option<&str>) -> Result<Self, ProviderError> {
        // Status-as-error off: we want the response object for every status so
        // a 429 can be read for its Retry-After header rather than collapsing
        // into an opaque error.
        let mut builder = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(tagrex_core::provider::HTTP_CONNECT_TIMEOUT))
            .timeout_recv_response(Some(tagrex_core::provider::HTTP_RESPONSE_TIMEOUT))
            .timeout_global(Some(tagrex_core::provider::HTTP_TOTAL_TIMEOUT));
        if let Some(proxy) = proxy {
            let proxy = ureq::Proxy::new(proxy.trim())
                .map_err(|err| ProviderError::Network(format!("invalid proxy: {err}")))?;
            builder = builder.proxy(Some(proxy));
        }
        Ok(Self {
            agent: ureq::Agent::new_with_config(builder.build()),
            token: token.into(),
        })
    }

    fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<String, ProviderError> {
        let mut request = self
            .agent
            .get(url)
            .header("Authorization", &format!("Discogs token={}", self.token))
            .header("User-Agent", USER_AGENT);
        for (key, value) in query {
            request = request.query(*key, *value);
        }

        let mut response = request
            .call()
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok());
            return Err(status_to_error(status, retry_after));
        }

        response
            .body_mut()
            .read_to_string()
            .map_err(|err| ProviderError::Network(err.to_string()))
    }

    /// Download binary content (an image) from a Discogs URL, returning the
    /// bytes and the server-reported MIME type. Sends the same auth + User-Agent
    /// headers as [`get`](Self::get): Discogs serves release images from a CDN
    /// that rejects requests without them.
    ///
    /// Not on [`MetadataProvider`]: image fetching is Discogs-specific plumbing,
    /// and the app instantiates `DiscogsProvider` directly rather than through
    /// the trait object, so keeping it inherent avoids forcing it on every
    /// future provider.
    /// The year a master release states (#1003): when the music it gathers
    /// first came out, which a reissue's own year is not. Fetched on its own,
    /// at import time, so the background loading of the release cards does not
    /// send twice the requests. `None` when the master states no year.
    pub fn fetch_master_year(&self, master_id: &str) -> Result<Option<u16>, ProviderError> {
        let body = self.get(&format!("{API_BASE}/masters/{master_id}"), &[])?;
        let root: Value =
            serde_json::from_str(&body).map_err(|err| ProviderError::Other(err.to_string()))?;
        Ok(root.get("year").and_then(value_to_year))
    }

    pub fn fetch_image(&self, url: &str) -> Result<FetchedImage, ProviderError> {
        let mut request = self.agent.get(url).header("User-Agent", USER_AGENT);
        if is_discogs_https(url) {
            request = request.header("Authorization", &format!("Discogs token={}", self.token));
        }
        let mut response = request
            .call()
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok());
            return Err(status_to_error(status, retry_after));
        }

        // Prefer the server's Content-Type; fall back to JPEG, which is what
        // Discogs serves for essentially all release art.
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or(value).trim().to_string())
            .filter(|value| value.starts_with("image/"))
            .unwrap_or_else(|| "image/jpeg".to_string());

        let data = response
            .body_mut()
            .with_config()
            .limit(tagrex_core::provider::MAX_IMAGE_BYTES)
            .read_to_vec()
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        Ok(FetchedImage { mime, data })
    }
}

impl MetadataProvider for DiscogsProvider {
    fn id(&self) -> &'static str {
        "discogs"
    }

    fn display_name(&self) -> &'static str {
        "Discogs"
    }

    fn search(&self, query: &SearchQuery) -> Result<Vec<ReleaseCandidate>, ProviderError> {
        // A release id or page link in the box is that release (#970). The
        // free-text search matched the digits inside barcodes instead.
        if let Some((id, link)) = query.album.as_deref().and_then(release_id_in) {
            if query.page <= 1 {
                match self.fetch_release(&ReleaseId(id)) {
                    Ok(release) => return Ok(vec![ReleaseCandidate::from_release(&release)]),
                    // A link to no release finds nothing; a number that is no
                    // release id may still be a catalogue number, so search on.
                    Err(ProviderError::NotFound) if link => return Ok(Vec::new()),
                    Err(ProviderError::NotFound) => {}
                    Err(other) => return Err(other),
                }
            } else if link {
                // A link has one result; a number that fell back to the text
                // search loads its further pages like any search (#971).
                return Ok(Vec::new());
            }
        }
        let mut params: Vec<(&str, &str)> = vec![("type", "release")];
        if let Some(artist) = &query.artist {
            params.push(("artist", artist));
        }
        if let Some(title) = &query.title {
            params.push(("release_title", title));
        }
        if let Some(album) = &query.album {
            params.push(("q", album));
        }
        if let Some(catalog) = &query.catalog_number {
            params.push(("catno", catalog));
        }
        // Media-type filter (#103): Discogs' `format` param takes the descriptor
        // directly (CD / Vinyl / LP / File).
        if let Some(format) = &query.format {
            params.push(("format", format));
        }

        // Pagination (#95). Discogs takes 1-based `page` and `per_page`; only
        // send them when the caller asked for a specific page size, otherwise
        // let the API use its own default.
        let (page, per_page);
        if query.per_page > 0 {
            page = query.page.max(1).to_string();
            per_page = query.per_page.to_string();
            params.push(("page", &page));
            params.push(("per_page", &per_page));
        }

        let body = self.get(&format!("{API_BASE}/database/search"), &params)?;
        parse_search_response(&body)
    }

    fn fetch_release(&self, id: &ReleaseId) -> Result<Release, ProviderError> {
        let body = self.get(&format!("{API_BASE}/releases/{}", id.0), &[])?;
        parse_release(&body)
    }
}

/// The release id a search box text names (#970), and whether it came from a
/// page link: a bare number (`537768`), the site's `[r537768]` notation, or a
/// `discogs.com/…/release/537768-Artist-Title` link. `None` for anything else.
fn release_id_in(text: &str) -> Option<(String, bool)> {
    let text = text.trim();
    let digits = |value: &str| {
        let id: String = value.chars().take_while(char::is_ascii_digit).collect();
        (!id.is_empty()).then_some(id)
    };
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_digit()) {
        return Some((text.to_string(), false));
    }
    if let Some(inner) = text
        .strip_prefix("[r")
        .and_then(|rest| rest.strip_suffix(']'))
    {
        return inner
            .chars()
            .all(|c| c.is_ascii_digit())
            .then(|| digits(inner))
            .flatten()
            .map(|id| (id, false));
    }
    let lower = text.to_ascii_lowercase();
    if !lower.contains("discogs.com/") {
        return None;
    }
    let at = lower.find("/release/")?;
    digits(&text[at + "/release/".len()..]).map(|id| (id, true))
}

/// Strips Discogs' numeric disambiguation suffix (`Artist (3)` -> `Artist`).
/// A [`TransformStep`] so it composes into the core transform pipeline like
/// any other text cleanup, rather than being a bespoke one-off.
pub struct StripDiscogsSuffix;

impl TransformStep for StripDiscogsSuffix {
    fn name(&self) -> &str {
        "strip_discogs_suffix"
    }

    fn apply(&self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;
        while let Some(open) = rest.find(" (") {
            let after_open = open + 2;
            let Some(offset) = rest[after_open..].find(')') else {
                break;
            };
            let close = after_open + offset;
            let inner = &rest[after_open..close];
            let following = &rest[close + 1..];

            if !inner.is_empty()
                && inner.bytes().all(|byte| byte.is_ascii_digit())
                && ends_a_name(following)
            {
                out.push_str(&rest[..open]);
            } else {
                out.push_str(&rest[..=close]);
            }
            rest = following;
        }
        out.push_str(rest);
        out
    }
}

/// Whether what follows a ` (N)` marks the end of an artist name, meaning the
/// parentheses were Discogs' disambiguation rather than part of the name.
///
/// Discogs attaches the suffix to *each* artist in a credit, so it also turns up
/// mid-string in a joined one — `Artist (2), Other (3)`, `Artist (2) feat.
/// Other`. Requiring a real boundary is what keeps a genuine parenthetical like
/// `Godspeed You! Black Emperor (F#A#)` intact.
fn ends_a_name(following: &str) -> bool {
    let trimmed = following.trim_start();
    if trimmed.is_empty() || trimmed.starts_with([',', ';', '/', ')', '&']) {
        return true;
    }
    let lowered = trimmed.to_ascii_lowercase();
    ["feat.", "feat ", "featuring", "presents", "vs.", "vs "]
        .iter()
        .any(|join| lowered.starts_with(join))
}

fn artist_cleaner() -> TransformChain {
    let mut chain = TransformChain::default();
    chain.push(Box::new(StripDiscogsSuffix));
    chain
}

fn status_to_error(status: u16, retry_after: Option<&str>) -> ProviderError {
    match status {
        401 | 403 => ProviderError::Auth(format!("HTTP {status}")),
        404 => ProviderError::NotFound,
        429 => ProviderError::RateLimited {
            // Default to the documented 60s window if the header is absent or
            // unparseable.
            retry_after_secs: tagrex_core::provider::parse_retry_after(retry_after).unwrap_or(60),
        },
        _ => ProviderError::Other(format!("HTTP {status}")),
    }
}

fn parse_search_response(body: &str) -> Result<Vec<ReleaseCandidate>, ProviderError> {
    let root: Value =
        serde_json::from_str(body).map_err(|err| ProviderError::Other(err.to_string()))?;
    let results = root
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ProviderError::Other("search response missing `results` array".to_string())
        })?;

    let cleaner = artist_cleaner();
    let count = results.len();
    let candidates = results
        .iter()
        .enumerate()
        .filter_map(|(index, result)| {
            let id = value_to_id(result.get("id")?)?;
            let combined = result
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default();
            // Discogs search results carry a combined "Artist - Title" string
            // rather than separate fields.
            // Search hits arrive as one "Artist - Title" string rather than a
            // structured artist list, so the disambiguation suffixes are still
            // in there — and there may be several artists in the one string.
            let (artist, title) = match combined.split_once(" - ") {
                Some((artist, title)) => (cleaner.apply(artist.trim()), title.trim().to_string()),
                None => (String::new(), combined.trim().to_string()),
            };
            // Non-empty string field, else None (Discogs sends `""` for absent).
            let string_field = |key: &str| {
                result
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            };
            let format = string_array(result.get("format"));
            Some(ReleaseCandidate {
                id,
                artist,
                title,
                year: result.get("year").and_then(value_to_year),
                // Discogs doesn't return a relevance score; approximate one
                // from result order (results come back best-first) so the
                // candidate list has a stable, meaningful ranking.
                score: positional_score(index, count),
                thumb_url: string_field("thumb"),
                cover_url: string_field("cover_image"),
                country: string_field("country"),
                // `label` is an array; the first is the primary imprint.
                label: string_array(result.get("label")).into_iter().next(),
                format: (!format.is_empty()).then(|| format.join(", ")),
                catalog_number: string_field("catno"),
            })
        })
        .collect();
    Ok(candidates)
}

fn parse_release(body: &str) -> Result<Release, ProviderError> {
    let root: Value =
        serde_json::from_str(body).map_err(|err| ProviderError::Other(err.to_string()))?;
    let cleaner = artist_cleaner();

    let id = root
        .get("id")
        .and_then(value_to_id)
        .ok_or_else(|| ProviderError::Other("release missing `id`".to_string()))?;

    let artist = join_artists(root.get("artists"), &cleaner)
        .ok_or_else(|| ProviderError::Other("release missing `artists`".to_string()))?;

    let title = root
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    // Discogs splits broad "genres" (e.g. Electronic) from specific "styles"
    // (e.g. House). Kept separate here so the app can prefer styles for the
    // genre tag (#26); the coarse genres remain available as a fallback.
    let genres = string_array(root.get("genres"));
    let styles = string_array(root.get("styles"));

    let mut tracks = root
        .get("tracklist")
        .and_then(Value::as_array)
        .map(|entries| {
            // Walk the whole tracklist, not just the playable tracks, so a
            // `heading` entry (#328) can open a labelled sub-section that applies
            // to every track after it until the next heading — a disc name, or one
            // sub-release of a box/hard-drive compilation.
            let mut current_section: Option<String> = None;
            let mut tracks = Vec::new();
            for entry in entries {
                if entry.get("type_").and_then(Value::as_str) == Some("heading") {
                    current_section = entry
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|title| !title.is_empty())
                        .map(str::to_string);
                    continue;
                }
                // An index track (#967): the title of a work, with the playable
                // parts inside it.
                if entry.get("type_").and_then(Value::as_str) == Some("index") {
                    push_index_tracks(entry, &current_section, &cleaner, &mut tracks);
                    continue;
                }
                if !is_track(entry) {
                    continue;
                }
                tracks.push(release_track(
                    entry,
                    position_of(entry),
                    join_artists(entry.get("artists"), &cleaner),
                    current_section.clone(),
                    track_credits(&[entry], &cleaner),
                ));
            }
            tracks
        })
        .unwrap_or_default();
    // The release's own credits (#968), each on the tracks its `tracks` field
    // names, after the ones the track states itself.
    let positions: Vec<String> = tracks.iter().map(|track| track.position.clone()).collect();
    for track in &mut tracks {
        let mut credits = Credits {
            composers: std::mem::take(&mut track.composers),
            lyricists: std::mem::take(&mut track.lyricists),
            remixers: std::mem::take(&mut track.remixers),
        };
        credits.add_from(root.get("extraartists"), &cleaner, |named| {
            credit_covers(named, &track.position, &positions)
        });
        track.composers = credits.composers;
        track.lyricists = credits.lyricists;
        track.remixers = credits.remixers;
    }

    Ok(Release {
        id,
        artist,
        title,
        year: root.get("year").and_then(value_to_year),
        genres,
        styles,
        tracks,
        labels: parse_labels(root.get("labels")),
        country: root
            .get("country")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string),
        format: parse_format(root.get("formats")),
        disc_total: parse_disc_total(root.get("formats")),
        // The public release page (Discogs `uri`), e.g.
        // https://www.discogs.com/release/316795-…
        url: root
            .get("uri")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string),
        cover_image_url: primary_image_url(root.get("images")),
        images: parse_images(root.get("images")),
        // The original year is the master's (#1003), fetched at import time.
        original_date: None,
        release_types: release_types(root.get("formats")),
        compilation: is_various_artists(root.get("artists")),
        master_id: root
            .get("master_id")
            .and_then(value_to_id)
            .map(|id| id.0)
            .filter(|id| id != "0"),
    })
}

/// The kind of release the format descriptions state (#1003), in the words
/// most taggers write: `album`, `ep` or `single` first, then `compilation`
/// and `dj-mix` (a `Mixed` release) as they apply. Every format entry counts, so a
/// `2×LP` with a `CD` beside it is still one album.
fn release_types(formats: Option<&Value>) -> Vec<String> {
    let descriptions: Vec<String> = formats
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .flat_map(|format| string_array(format.get("descriptions")))
        .map(|description| description.trim().to_lowercase())
        .collect();
    let has = |words: &[&str]| {
        words
            .iter()
            .any(|word| descriptions.iter().any(|d| d == word))
    };
    let primary = if has(&["album", "lp", "mini-album"]) {
        Some("album")
    } else if has(&["ep"]) {
        Some("ep")
    } else if has(&["single", "maxi-single"]) {
        Some("single")
    } else {
        None
    };
    let secondary = [("compilation", "compilation"), ("mixed", "dj-mix")]
        .into_iter()
        .filter(|(description, _)| has(&[description]))
        .map(|(_, kind)| kind);
    primary
        .into_iter()
        .chain(secondary)
        .map(str::to_string)
        .collect()
}

/// Whether the release is credited to Various (#1003), the artist Discogs
/// files compilations under, which is what makes one a compilation to a player.
fn is_various_artists(artists: Option<&Value>) -> bool {
    let Some(artists) = artists.and_then(Value::as_array) else {
        return false;
    };
    artists.len() == 1
        && artists[0]
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.trim().eq_ignore_ascii_case("various"))
}

/// One tracklist entry as a release track, at `position`, credited to
/// `artist`, in `section`, with the `credits` its entries state.
fn release_track(
    entry: &Value,
    position: String,
    artist: Option<String>,
    section: Option<String>,
    credits: Credits,
) -> ReleaseTrack {
    ReleaseTrack {
        // A multi-disc Discogs release carries the disc in the position itself
        // (`1-05`), which is the only place it says so — the tracklist is flat
        // (#146).
        disc: disc_from_position(&position),
        position,
        artist,
        title: entry
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        duration_secs: entry
            .get("duration")
            .and_then(Value::as_str)
            .and_then(parse_duration),
        // Discogs tracklists don't carry ISRCs, and a database of physical
        // releases states neither tempo nor key.
        isrc: None,
        bpm: None,
        key: None,
        section,
        composers: credits.composers,
        lyricists: credits.lyricists,
        remixers: credits.remixers,
    }
}

/// An entry's position as Discogs spells it, empty when it states none.
fn position_of(entry: &Value) -> String {
    entry
        .get("position")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The tracks an index entry stands for (#967). Discogs lists the movements of
/// a work, or the parts of a suite, as `sub_tracks` of an entry titled after
/// the work, and those entries were skipped together with the index.
///
/// Sub-tracks that carry a sub-index after their track number (`A1a`, `2.b`)
/// are the parts of one physical track, which is the track at the parent
/// position with the index's own title, length and artists. Sub-tracks with
/// positions of their own are separate tracks, grouped under the work's title
/// the way a heading groups the tracks after it (#328), and a sub-track that
/// names no artist is the index's.
fn push_index_tracks(
    index: &Value,
    section: &Option<String>,
    cleaner: &TransformChain,
    tracks: &mut Vec<ReleaseTrack>,
) {
    let parts: Vec<&Value> = index
        .get("sub_tracks")
        .and_then(Value::as_array)
        .map(|parts| parts.iter().filter(|part| is_track(part)).collect())
        .unwrap_or_default();
    let Some(first) = parts.first() else {
        return;
    };
    let index_artist = join_artists(index.get("artists"), cleaner);
    if let Some(parent) = sub_track_parent(&position_of(first)) {
        // The credits of the work and of every part are the physical track's.
        let mut entries = vec![index];
        entries.extend(parts.iter().copied());
        tracks.push(release_track(
            index,
            parent.to_string(),
            index_artist,
            section.clone(),
            track_credits(&entries, cleaner),
        ));
        return;
    }
    let work = index
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
        .or_else(|| section.clone());
    for part in parts {
        let artist = join_artists(part.get("artists"), cleaner).or_else(|| index_artist.clone());
        let credits = track_credits(&[index, part], cleaner);
        tracks.push(release_track(
            part,
            position_of(part),
            artist,
            work.clone(),
            credits,
        ));
    }
}

/// The physical track a sub-indexed position is part of (#967): `A1` for
/// `A1a` or `A1.a`, `2` for `2b` or `2.b`. `None` for a position that is a
/// track of its own (`3`, `B2`, `1-05`).
fn sub_track_parent(position: &str) -> Option<&str> {
    let position = position.trim();
    if let Some((parent, sub)) = position.rsplit_once('.') {
        let parent_ok = parent.chars().last().is_some_and(char::is_alphanumeric);
        let sub_ok = !sub.is_empty() && sub.chars().all(char::is_alphanumeric);
        return (parent_ok && sub_ok).then_some(parent);
    }
    let parent = position.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let follows_a_number = parent.ends_with(|c: char| c.is_ascii_digit());
    (parent.len() < position.len() && follows_a_number).then_some(parent)
}

/// The kinds of credit an import writes (#968).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreditKind {
    Composer,
    Lyricist,
    Remixer,
}

/// The credits of one release track, each name listed once per kind.
#[derive(Debug, Default)]
struct Credits {
    composers: Vec<String>,
    lyricists: Vec<String>,
    remixers: Vec<String>,
}

impl Credits {
    fn add(&mut self, kind: CreditKind, name: &str) {
        let list = match kind {
            CreditKind::Composer => &mut self.composers,
            CreditKind::Lyricist => &mut self.lyricists,
            CreditKind::Remixer => &mut self.remixers,
        };
        if !list.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            list.push(name.to_string());
        }
    }

    /// Add the credits of a Discogs `extraartists` array, those whose
    /// `tracks` field `applies` accepts.
    fn add_from(
        &mut self,
        extraartists: Option<&Value>,
        cleaner: &TransformChain,
        applies: impl Fn(&str) -> bool,
    ) {
        for credit in extraartists.and_then(Value::as_array).into_iter().flatten() {
            let kinds = credit_kinds(credit.get("role").and_then(Value::as_str).unwrap_or(""));
            if kinds.is_empty() {
                continue;
            }
            if !applies(credit.get("tracks").and_then(Value::as_str).unwrap_or("")) {
                continue;
            }
            let Some(name) = credit_name(credit, cleaner) else {
                continue;
            };
            for kind in kinds {
                self.add(kind, &name);
            }
        }
    }
}

/// The credits the tracklist entries of one track state themselves: the
/// track's own, and for a part of a work the work's too. A credit there is
/// the track's whatever its `tracks` field says.
fn track_credits(entries: &[&Value], cleaner: &TransformChain) -> Credits {
    let mut credits = Credits::default();
    for entry in entries {
        credits.add_from(entry.get("extraartists"), cleaner, |_| true);
    }
    credits
}

/// The kinds a Discogs role names (#968). A role can list several roles
/// separated by commas, each with a bracketed detail (`Remix [Additional]`,
/// `Written-By [Uncredited]`), which says nothing about the kind.
fn credit_kinds(role: &str) -> Vec<CreditKind> {
    let mut bare = String::with_capacity(role.len());
    let mut depth = 0usize;
    for c in role.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    let mut kinds = Vec::new();
    for part in bare.split(',') {
        let kind = match part.trim().to_ascii_lowercase().as_str() {
            "composed by" | "written-by" | "written by" | "music by" | "songwriter" => {
                CreditKind::Composer
            }
            "lyrics by" | "words by" => CreditKind::Lyricist,
            "remix" => CreditKind::Remixer,
            _ => continue,
        };
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds
}

/// The name a credit goes under: as credited on this release (`anv`) when it
/// says, else the artist's name, without the numeric disambiguation suffix.
fn credit_name(credit: &Value, cleaner: &TransformChain) -> Option<String> {
    let anv = credit
        .get("anv")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let name = credit
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let name = cleaner.apply(if anv.is_empty() { name } else { anv });
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Whether a release-level credit whose `tracks` field reads `named` covers
/// the track at `position` (#968). Empty is the whole release; otherwise a
/// comma-separated list of positions (`A1`), ranges (`A1 to A3`, in tracklist
/// order) and bare sides (`B`, every track on it). A part of a track (`A1a`)
/// names the track it is part of.
fn credit_covers(named: &str, position: &str, positions: &[String]) -> bool {
    let named = named.trim();
    if named.is_empty() {
        return true;
    }
    let whole = |part: &str| -> String {
        let part = part.trim();
        sub_track_parent(part).unwrap_or(part).to_ascii_uppercase()
    };
    let here = whole(position);
    let index_of = |part: &str| {
        let part = whole(part);
        positions.iter().position(|known| whole(known) == part)
    };
    named.split(',').any(|part| {
        let lowered = part.to_ascii_lowercase();
        if let Some(at) = lowered.find(" to ") {
            let (from, to) = (&part[..at], &part[at + 4..]);
            return match (index_of(from), index_of(to), index_of(position)) {
                (Some(from), Some(to), Some(here)) => (from.min(to)..=from.max(to)).contains(&here),
                _ => false,
            };
        }
        let part = whole(part);
        if part.is_empty() {
            return false;
        }
        if part == here {
            return true;
        }
        // A bare side: every track whose position is that side and a number.
        part.chars().all(|c| c.is_ascii_alphabetic())
            && here
                .strip_prefix(part.as_str())
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// The release format descriptor from a Discogs release `formats` array (#106).
/// A release lists structured formats (`[{ "name": "Vinyl", "descriptions":
/// ["12\"", "33 ⅓ RPM"] }]`); the first one's name and descriptions are joined
/// into a single string (`Vinyl, 12", 33 ⅓ RPM`), matching the search
/// candidate's flattened `format`. `None` when absent.
fn parse_format(value: Option<&Value>) -> Option<String> {
    let first = value.and_then(Value::as_array).and_then(|a| a.first())?;
    let name = first.get("name").and_then(Value::as_str);
    let descriptions = string_array(first.get("descriptions"));
    let parts: Vec<String> = name
        .filter(|n| !n.trim().is_empty())
        .map(str::to_string)
        .into_iter()
        .chain(descriptions)
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// How many discs a Discogs release holds (#146), from the `qty` of its
/// `formats` entries: a `2×CD` is `[{ "name": "CD", "qty": "2" }]`, and a set
/// listing several media (`CD` + `DVD`) sums them, because that is what the disc
/// numbering runs over.
///
/// `qty` is a string in the API and is occasionally missing or unparseable; an
/// entry like that contributes nothing rather than defaulting to one, so a
/// malformed release doesn't produce a confidently wrong total. `None` when
/// nothing usable was found.
fn parse_disc_total(value: Option<&Value>) -> Option<u32> {
    let total: u32 = value
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|entry| entry.get("qty").and_then(Value::as_str))
        .filter_map(|qty| qty.trim().parse::<u32>().ok())
        .sum();
    (total > 0).then_some(total)
}

/// Label / catalogue-number pairs from a Discogs release `labels` array, in
/// order (`[{ "name": "Antler-Subway", "catno": "AS 5606" }, …]`). Entries
/// without a usable name are skipped; a `"none"`/empty catno becomes `None`.
fn parse_labels(value: Option<&Value>) -> Vec<ReleaseLabel> {
    value
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(|entry| {
                    let name = entry
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())?;
                    let catalog_number = entry
                        .get("catno")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|catno| !catno.is_empty() && !catno.eq_ignore_ascii_case("none"))
                        .map(str::to_string);
                    Some(ReleaseLabel {
                        name: name.to_string(),
                        catalog_number,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse a listed track length into seconds.
///
/// Discogs writes these as `M:SS`, occasionally `H:MM:SS`, and very often as an
/// empty string — the field is transcribed by hand, so absent or malformed
/// values are the norm rather than an error worth surfacing.
fn parse_duration(value: &str) -> Option<u64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut seconds: u64 = 0;
    let mut parts = 0;
    for part in trimmed.split(':') {
        let number: u64 = part.trim().parse().ok()?;
        seconds = seconds.checked_mul(60)?.checked_add(number)?;
        parts += 1;
    }
    // Bare "238" is not a duration; require at least minutes and seconds.
    (2..=3).contains(&parts).then_some(seconds)
}

/// The full-resolution URL of a release's primary image. Discogs marks one
/// image `type: "primary"`; when none is flagged (older releases just list
/// images), fall back to the first. Uses `uri` (full size) rather than `uri150`
/// (the 150px thumbnail) since this is what gets embedded.
fn primary_image_url(images: Option<&Value>) -> Option<String> {
    let images = images?.as_array()?;
    let primary = images
        .iter()
        .find(|image| image.get("type").and_then(Value::as_str) == Some("primary"))
        .or_else(|| images.first())?;
    primary
        .get("uri")
        .and_then(Value::as_str)
        .filter(|uri| !uri.is_empty())
        .map(str::to_string)
}

/// Every image of a release, primary first (#102). Each carries `uri` (full
/// size) plus `width`/`height` when Discogs states them (it usually does; `0`
/// when absent). Order matches [`primary_image_url`]: any `type: "primary"`
/// images lead, then the rest in listing order.
fn parse_images(images: Option<&Value>) -> Vec<ReleaseImage> {
    let Some(images) = images.and_then(Value::as_array) else {
        return Vec::new();
    };
    let is_primary = |image: &&Value| image.get("type").and_then(Value::as_str) == Some("primary");
    images
        .iter()
        .filter(is_primary)
        .chain(images.iter().filter(|image| !is_primary(image)))
        .filter_map(|image| {
            let url = image
                .get("uri")
                .and_then(Value::as_str)
                .filter(|uri| !uri.is_empty())?;
            Some(ReleaseImage {
                url: url.to_string(),
                width: image.get("width").and_then(Value::as_u64).unwrap_or(0) as u32,
                height: image.get("height").and_then(Value::as_u64).unwrap_or(0) as u32,
            })
        })
        .collect()
}

/// Tracklist entries can be headings or index tracks, not just playable
/// tracks; keep only real tracks. Discogs marks these with `type_`, treating a
/// missing value as a track.
fn is_track(entry: &Value) -> bool {
    match entry.get("type_").and_then(Value::as_str) {
        Some(kind) => kind == "track",
        None => true,
    }
}

fn join_artists(value: Option<&Value>, cleaner: &TransformChain) -> Option<String> {
    let artists = value?.as_array()?;
    let mut result = String::new();
    let count = artists.len();
    for (index, artist) in artists.iter().enumerate() {
        // Prefer the release-specific artist-name variation (`anv`) over the
        // canonical `name`: it's how the artist is credited *on this release*
        // (what the Discogs page shows), e.g. `Wishmountain` is credited as
        // `Wish Mountain`, `Al-Faris` as `Al Faris`. Fall back to `name`.
        let anv = artist
            .get("anv")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = artist.get("name").and_then(Value::as_str).unwrap_or("");
        let display = cleaner.apply(if anv.is_empty() { name } else { anv });
        if display.is_empty() {
            continue;
        }
        result.push_str(&display);
        // Discogs' `join` connects this artist to the next (e.g. `Presents`,
        // `Feat.`, `&`). Use it between credits; a comma is the neutral default.
        if index + 1 < count {
            let join = artist
                .get("join")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            match join {
                "" | "," => result.push_str(", "),
                other => {
                    result.push(' ');
                    result.push_str(other);
                    result.push(' ');
                }
            }
        }
    }
    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Discogs ids come back as JSON integers, but accept a string form too.
fn value_to_id(value: &Value) -> Option<ReleaseId> {
    if let Some(number) = value.as_i64() {
        return Some(ReleaseId(number.to_string()));
    }
    value.as_str().map(|text| ReleaseId(text.to_string()))
}

/// Year is an integer in the release endpoint but a string (`"1996"`) in
/// search results; `0` means unknown.
fn value_to_year(value: &Value) -> Option<u16> {
    let year = if let Some(number) = value.as_u64() {
        u16::try_from(number).ok()?
    } else {
        value.as_str()?.parse().ok()?
    };
    (year != 0).then_some(year)
}

fn positional_score(index: usize, count: usize) -> f32 {
    if count <= 1 {
        1.0
    } else {
        1.0 - (index as f32 / count as f32)
    }
}

/// Whether `url` is an HTTPS address on Discogs (`discogs.com` or a subdomain).
///
/// An image URL reaches [`DiscogsProvider::fetch_image`] from a search or
/// release response by way of the interface, and nothing checked it: the
/// user's personal token went in the `Authorization` header to whatever host
/// it named, and in the clear over plain HTTP. Discogs serves its images
/// without it, so the token is now kept for Discogs over HTTPS alone.
fn is_discogs_https(url: &str) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && uri.host().is_some_and(|host| {
            let host = host.to_ascii_lowercase();
            host == "discogs.com" || host.ends_with(".discogs.com")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that answers 429 with a `Retry-After` (with the whitespace HTTP
    /// allows around it) is a rate limit for as long as it asks, end to end.
    #[test]
    fn a_429_is_a_rate_limit_for_as_long_as_the_server_asks() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request);
            stream
                .write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nRetry-After:  120 \r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });
        let result =
            super::DiscogsProvider::new("t").fetch_image(&format!("http://{addr}/cover.jpg"));
        server.join().unwrap();
        assert!(
            matches!(
                result,
                Err(tagrex_core::provider::ProviderError::RateLimited {
                    retry_after_secs: 120
                })
            ),
            "{result:?}"
        );
    }

    /// The client waits forever by default, and a server that stopped answering
    /// held every provider call in the app behind the one lock they share.
    #[test]
    fn a_request_gives_up_on_a_server_that_stops_answering() {
        let timeouts = super::DiscogsProvider::new("t").agent.config().timeouts();
        assert_eq!(
            timeouts.connect,
            Some(tagrex_core::provider::HTTP_CONNECT_TIMEOUT)
        );
        assert_eq!(
            timeouts.recv_response,
            Some(tagrex_core::provider::HTTP_RESPONSE_TIMEOUT)
        );
        assert_eq!(
            timeouts.global,
            Some(tagrex_core::provider::HTTP_TOTAL_TIMEOUT)
        );
    }

    #[test]
    fn the_token_is_sent_to_discogs_over_https_only() {
        for url in [
            "https://i.discogs.com/abc/rs:fit/g:sm/q:40/h:150/w:150/czM6Ly9.jpeg",
            "https://api.discogs.com/images/R-1.jpg",
            "https://discogs.com/x.jpg",
            "HTTPS://I.DISCOGS.COM/x.jpg",
        ] {
            assert!(is_discogs_https(url), "{url}");
        }
        for url in [
            "http://i.discogs.com/x.jpg",
            "https://evil.example/x.jpg",
            "https://discogs.com.evil.example/x.jpg",
            "https://notdiscogs.com/x.jpg",
            "https://evil.example/?u=https://i.discogs.com/x.jpg",
            "https://i.discogs.com@evil.example/x.jpg",
            "file:///etc/passwd",
            "not a url",
            "",
        ] {
            assert!(!is_discogs_https(url), "{url}");
        }
    }

    /// #970: what in the search box is a release lookup rather than a search.
    #[test]
    fn a_release_id_or_link_in_the_box_names_the_release() {
        let id = |text: &str| release_id_in(text);
        assert_eq!(id("537768"), Some(("537768".into(), false)));
        assert_eq!(id("  537768 "), Some(("537768".into(), false)));
        assert_eq!(id("[r537768]"), Some(("537768".into(), false)));
        assert_eq!(
            id("https://www.discogs.com/release/537768-Various-Three-DJs-In-A-Box-Volume-II"),
            Some(("537768".into(), true))
        );
        assert_eq!(
            id("https://www.discogs.com/de/release/537768"),
            Some(("537768".into(), true))
        );
        assert_eq!(
            id("discogs.com/release/613346-Reel-2-Real"),
            Some(("613346".into(), true))
        );
        assert_eq!(id("https://www.discogs.com/master/12345-Some-Master"), None);
        assert_eq!(id("https://example.com/release/537768"), None);
        assert_eq!(id("Three DJs In A Box"), None);
        assert_eq!(id("AS 5606"), None);
        assert_eq!(id(""), None);
    }

    #[test]
    fn strips_numeric_disambiguation_suffix() {
        let step = StripDiscogsSuffix;
        assert_eq!(step.apply("Aphex Twin (3)"), "Aphex Twin");
        assert_eq!(step.apply("AC/DC"), "AC/DC");
        // Not a disambiguation suffix -- a real parenthetical stays.
        assert_eq!(
            step.apply("Godspeed You! Black Emperor (F#A#)"),
            "Godspeed You! Black Emperor (F#A#)"
        );
        assert_eq!(step.apply("The B-52's"), "The B-52's");
    }

    #[test]
    fn strips_the_suffix_from_every_artist_in_a_joined_credit() {
        let step = StripDiscogsSuffix;
        // Discogs tags each artist in a credit, so the suffix also appears
        // mid-string once the names are joined.
        assert_eq!(step.apply("Zolex (2), Carat Trax (3)"), "Zolex, Carat Trax");
        assert_eq!(step.apply("Oxygen (9) feat. Nbg (2)"), "Oxygen feat. Nbg");
        assert_eq!(step.apply("A (2) / B (11)"), "A / B");
        assert_eq!(step.apply("A (2); B (3)"), "A; B");
        assert_eq!(step.apply("A (2) & B"), "A & B");
        assert_eq!(
            step.apply("Zolex (2) Presents Carat Trax"),
            "Zolex Presents Carat Trax"
        );

        // A parenthetical that isn't a boundary-marked number stays put.
        assert_eq!(
            step.apply("Godspeed You! Black Emperor (F#A#)"),
            "Godspeed You! Black Emperor (F#A#)"
        );
        // Digits in parentheses that are part of the name, not a suffix.
        assert_eq!(step.apply("Apollo (440) Sound"), "Apollo (440) Sound");
    }

    #[test]
    fn track_artists_prefer_anv_and_honour_join() {
        let cleaner = artist_cleaner();
        // `anv` (release-specific credit) wins over `name`.
        let wish = serde_json::json!([{"name": "Wishmountain", "anv": "Wish Mountain"}]);
        assert_eq!(
            join_artists(Some(&wish), &cleaner).as_deref(),
            Some("Wish Mountain")
        );
        // Empty `anv` falls back to `name` (still suffix-cleaned).
        let oxygen = serde_json::json!([{"name": "Oxygen (9)", "anv": ""}]);
        assert_eq!(
            join_artists(Some(&oxygen), &cleaner).as_deref(),
            Some("Oxygen")
        );
        // `join` connects credits ("Zolex Presents Carat Trax 3"), and `anv`
        // still applies to each part.
        let zolex = serde_json::json!([
            {"name": "Zolex", "anv": "", "join": "Presents"},
            {"name": "Carat Trax", "anv": "Carat Trax 3", "join": ""}
        ]);
        assert_eq!(
            join_artists(Some(&zolex), &cleaner).as_deref(),
            Some("Zolex Presents Carat Trax 3")
        );
        // No `join` between multiple artists → comma default.
        let pair = serde_json::json!([{"name": "A"}, {"name": "B"}]);
        assert_eq!(join_artists(Some(&pair), &cleaner).as_deref(), Some("A, B"));
    }

    #[test]
    fn search_results_have_their_artist_suffixes_cleaned() {
        // Search hits arrive as one combined "Artist - Title" string, so the
        // per-name cleaning the release path gets doesn't apply there.
        let body = r#"{
            "results": [
                {"id": 1, "title": "Aphex Twin (3) - Selected Ambient Works", "year": "1992"},
                {"id": 2, "title": "Zolex (2), Carat Trax (3) - Beautiful Inside"}
            ]
        }"#;
        let candidates = parse_search_response(body).unwrap();
        assert_eq!(candidates[0].artist, "Aphex Twin");
        assert_eq!(candidates[1].artist, "Zolex, Carat Trax");
        // Titles are untouched.
        assert_eq!(candidates[0].title, "Selected Ambient Works");
    }

    #[test]
    fn maps_search_results() {
        let body = r#"{
            "results": [
                {"id": 249504, "title": "Rick Astley - Never Gonna Give You Up", "year": "1987"},
                {"id": 1234, "title": "No Separator Title"}
            ]
        }"#;
        let candidates = parse_search_response(body).unwrap();
        assert_eq!(candidates.len(), 2);

        assert_eq!(candidates[0].id, ReleaseId("249504".to_string()));
        assert_eq!(candidates[0].artist, "Rick Astley");
        assert_eq!(candidates[0].title, "Never Gonna Give You Up");
        assert_eq!(candidates[0].year, Some(1987));
        assert!(candidates[0].score > candidates[1].score);

        // No " - " separator: whole string becomes the title.
        assert_eq!(candidates[1].artist, "");
        assert_eq!(candidates[1].title, "No Separator Title");
    }

    #[test]
    fn parses_display_fields_from_search() {
        // Thumb, country, label (array → first), format (array → joined) and
        // catalogue number enrich each candidate card; absent/empty stay None.
        let body = r#"{
            "results": [
                {
                    "id": 316795,
                    "title": "Various - La Bush",
                    "year": "1996",
                    "thumb": "https://img.discogs.com/thumb.jpg",
                    "cover_image": "https://img.discogs.com/cover.jpg",
                    "country": "Belgium",
                    "label": ["Antler-Subway", "Subway Dance"],
                    "format": ["CD", "Compilation", "Mixed"],
                    "catno": "TOTH 006"
                },
                {"id": 42, "title": "Nobody - Nothing", "thumb": "", "country": ""}
            ]
        }"#;
        let candidates = parse_search_response(body).unwrap();
        let first = &candidates[0];
        assert_eq!(
            first.thumb_url.as_deref(),
            Some("https://img.discogs.com/thumb.jpg")
        );
        assert_eq!(
            first.cover_url.as_deref(),
            Some("https://img.discogs.com/cover.jpg")
        );
        assert_eq!(first.country.as_deref(), Some("Belgium"));
        assert_eq!(first.label.as_deref(), Some("Antler-Subway"));
        assert_eq!(first.format.as_deref(), Some("CD, Compilation, Mixed"));
        assert_eq!(first.catalog_number.as_deref(), Some("TOTH 006"));
        // Empty strings and missing keys collapse to None.
        let second = &candidates[1];
        assert_eq!(second.thumb_url, None);
        assert_eq!(second.cover_url, None);
        assert_eq!(second.country, None);
        assert_eq!(second.label, None);
        assert_eq!(second.format, None);
        assert_eq!(second.catalog_number, None);
    }

    /// A multi-disc release states the disc twice over -- in every track's
    /// position prefix and in the format quantity -- and until #146 both were
    /// dropped, so a 2xCD imported as if it had no discs at all.
    #[test]
    fn reads_the_disc_and_the_disc_count_of_a_multi_disc_release() {
        let body = r#"{
            "id": 12345,
            "title": "Two Discs",
            "artists": [{"name": "Various"}],
            "formats": [
                {"name": "CD", "qty": "2", "descriptions": ["Compilation"]}
            ],
            "tracklist": [
                {"type_": "heading", "position": "", "title": "CD1"},
                {"type_": "track", "position": "1-1", "title": "First"},
                {"type_": "track", "position": "1-02", "title": "Second"},
                {"type_": "track", "position": "2-1", "title": "Third"}
            ]
        }"#;
        let release = parse_release(body).unwrap();

        assert_eq!(release.disc_total, Some(2));
        let discs: Vec<Option<u32>> = release.tracks.iter().map(|t| t.disc).collect();
        assert_eq!(discs, vec![Some(1), Some(1), Some(2)]);
    }

    /// #1003: the format descriptions say what kind of release it is, the
    /// Various credit makes it a compilation, and the master id is kept for the
    /// original year.
    #[test]
    fn reads_the_release_type_the_compilation_and_the_master() {
        let body = r#"{
            "id": 7,
            "title": "Mixed Up",
            "master_id": 1234,
            "artists": [{"name": "Various"}],
            "formats": [
                {"name": "CD", "qty": "2", "descriptions": ["Album", "Compilation", "Mixed"]}
            ],
            "tracklist": []
        }"#;
        let release = parse_release(body).unwrap();
        assert_eq!(
            release.release_types,
            vec!["album", "compilation", "dj-mix"]
        );
        assert!(release.compilation);
        assert_eq!(release.master_id.as_deref(), Some("1234"));

        let body = r#"{
            "id": 8,
            "title": "One Track",
            "master_id": 0,
            "artists": [{"name": "Someone"}],
            "formats": [{"name": "Vinyl", "qty": "1", "descriptions": ["12\"", "Single"]}],
            "tracklist": []
        }"#;
        let release = parse_release(body).unwrap();
        assert_eq!(release.release_types, vec!["single"]);
        assert!(!release.compilation);
        assert_eq!(release.master_id, None);
    }

    /// A `heading` entry opens a labelled sub-section that applies to every track
    /// after it until the next heading (#328) — a box/hard-drive compilation of
    /// several sub-releases. The heading rows are not tracks, and a track before
    /// the first heading belongs to no section.
    #[test]
    fn heading_rows_become_track_sections() {
        let body = r#"{
            "id": 42,
            "title": "Boxed",
            "artists": [{"name": "Various"}],
            "tracklist": [
                {"type_": "track", "position": "1", "title": "Intro"},
                {"type_": "heading", "position": "", "title": "Disc One — SZCD 001"},
                {"type_": "track", "position": "2", "title": "A"},
                {"type_": "track", "position": "3", "title": "B"},
                {"type_": "heading", "position": "", "title": "Disc Two — SZCD 002"},
                {"type_": "track", "position": "4", "title": "C"}
            ]
        }"#;
        let release = parse_release(body).unwrap();

        let titles: Vec<&str> = release.tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["Intro", "A", "B", "C"]);
        let sections: Vec<Option<&str>> = release
            .tracks
            .iter()
            .map(|t| t.section.as_deref())
            .collect();
        assert_eq!(
            sections,
            vec![
                None,
                Some("Disc One \u{2014} SZCD 001"),
                Some("Disc One \u{2014} SZCD 001"),
                Some("Disc Two \u{2014} SZCD 002"),
            ]
        );
    }

    /// #967: an index track's sub-tracks were skipped with it. Separate
    /// movements become tracks grouped under the work; sub-indexed parts become
    /// the one physical track they make up.
    #[test]
    fn index_tracks_become_the_tracks_they_stand_for() {
        let body = r#"{
            "id": 967,
            "title": "Works",
            "artists": [{"name": "Orchestra"}],
            "tracklist": [
                {"type_": "heading", "position": "", "title": "Side A"},
                {"type_": "track", "position": "A1", "title": "Overture", "duration": "4:00"},
                {"type_": "index", "position": "", "title": "Suite No. 1",
                 "artists": [{"name": "Composer (2)", "anv": "J. Composer", "join": ""}],
                 "sub_tracks": [
                    {"type_": "track", "position": "A2", "title": "I. Allegro", "duration": "5:10"},
                    {"type_": "track", "position": "A3", "title": "II. Adagio", "duration": "7:20",
                     "artists": [{"name": "Soloist"}]}
                 ]},
                {"type_": "track", "position": "A4", "title": "Interlude"},
                {"type_": "heading", "position": "", "title": "Side B"},
                {"type_": "index", "position": "B1", "title": "Medley", "duration": "9:30",
                 "sub_tracks": [
                    {"type_": "track", "position": "B1a", "title": "Part One"},
                    {"type_": "track", "position": "B1b", "title": "Part Two"}
                 ]},
                {"type_": "index", "position": "", "title": "Dotted",
                 "sub_tracks": [
                    {"type_": "track", "position": "B2.a", "title": "One"},
                    {"type_": "track", "position": "B2.b", "title": "Two"}
                 ]},
                {"type_": "index", "position": "", "title": "Empty", "sub_tracks": []}
            ]
        }"#;
        let release = parse_release(body).unwrap();

        type Row<'a> = (
            &'a str,
            &'a str,
            Option<&'a str>,
            Option<&'a str>,
            Option<u64>,
        );
        let rows: Vec<Row> = release
            .tracks
            .iter()
            .map(|t| {
                (
                    t.position.as_str(),
                    t.title.as_str(),
                    t.artist.as_deref(),
                    t.section.as_deref(),
                    t.duration_secs,
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("A1", "Overture", None, Some("Side A"), Some(240)),
                (
                    "A2",
                    "I. Allegro",
                    Some("J. Composer"),
                    Some("Suite No. 1"),
                    Some(310)
                ),
                (
                    "A3",
                    "II. Adagio",
                    Some("Soloist"),
                    Some("Suite No. 1"),
                    Some(440)
                ),
                ("A4", "Interlude", None, Some("Side A"), None),
                ("B1", "Medley", None, Some("Side B"), Some(570)),
                ("B2", "Dotted", None, Some("Side B"), None),
            ]
        );
    }

    #[test]
    fn a_sub_index_names_the_track_it_is_part_of() {
        for (position, parent) in [
            ("A1a", Some("A1")),
            ("A1.a", Some("A1")),
            ("2b", Some("2")),
            ("2.b", Some("2")),
            ("1-05a", Some("1-05")),
            ("3", None),
            ("B2", None),
            ("1-05", None),
            ("B", None),
            ("", None),
        ] {
            assert_eq!(sub_track_parent(position), parent, "{position:?}");
        }
    }

    /// #968: credits from the release and from each track, shaped the way the
    /// release endpoint returns them, land on the tracks they name.
    #[test]
    fn credits_land_on_the_tracks_they_name() {
        let body = r#"{
            "id": 968,
            "title": "Jazz It Up",
            "artists": [{"name": "Reel 2 Real", "anv": "", "join": "", "role": "", "tracks": "", "id": 1}],
            "extraartists": [
                {"name": "Erick Morillo", "anv": "", "join": "", "role": "Written-By, Producer", "tracks": "", "id": 2,
                 "resource_url": "https://api.discogs.com/artists/2"},
                {"name": "Mark Quashie (2)", "anv": "The Mad Stuntman", "join": "", "role": "Lyrics By", "tracks": "A1, A2", "id": 3},
                {"name": "Ralphi Rosario", "anv": "", "join": "", "role": "Mixed By", "tracks": "A1", "id": 4},
                {"name": "Junior Vasquez (2)", "anv": "", "join": "", "role": "Remix [Additional]", "tracks": "B1 to B2", "id": 5},
                {"name": "Armand Van Helden", "anv": "", "join": "", "role": "Remix", "tracks": "B", "id": 6},
                {"name": "Hidden Writer", "anv": "", "join": "", "role": "Written By [Uncredited]", "tracks": "A3a", "id": 7},
                {"name": "erick morillo", "anv": "", "join": "", "role": "Music By", "tracks": "B3", "id": 2}
            ],
            "tracklist": [
                {"type_": "track", "position": "A1", "title": "Jazz It Up (Original)",
                 "extraartists": [
                    {"name": "DJ X (9)", "anv": "", "join": "", "role": "Remix", "tracks": "", "id": 8}
                 ]},
                {"type_": "track", "position": "A2", "title": "Jazz It Up (Jazzapella)", "extraartists": []},
                {"type_": "index", "position": "", "title": "Medley",
                 "extraartists": [
                    {"name": "Medley Arranger", "anv": "", "join": "", "role": "Songwriter", "tracks": "", "id": 9}
                 ],
                 "sub_tracks": [
                    {"type_": "track", "position": "A3a", "title": "First Part"},
                    {"type_": "track", "position": "A3b", "title": "Second Part",
                     "extraartists": [
                        {"name": "Poet", "anv": "", "join": "", "role": "Words By", "tracks": "", "id": 10}
                     ]}
                 ]},
                {"type_": "track", "position": "B1", "title": "Mix One"},
                {"type_": "track", "position": "B2", "title": "Mix Two"},
                {"type_": "track", "position": "B3", "title": "Mix Three"}
            ]
        }"#;
        let release = parse_release(body).unwrap();

        type Row<'a> = (&'a str, Vec<&'a str>, Vec<&'a str>, Vec<&'a str>);
        let credits: Vec<Row> = release
            .tracks
            .iter()
            .map(|t| {
                fn names(list: &[String]) -> Vec<&str> {
                    list.iter().map(String::as_str).collect()
                }
                (
                    t.position.as_str(),
                    names(&t.composers),
                    names(&t.lyricists),
                    names(&t.remixers),
                )
            })
            .collect();
        assert_eq!(
            credits,
            vec![
                (
                    "A1",
                    vec!["Erick Morillo"],
                    vec!["The Mad Stuntman"],
                    vec!["DJ X"]
                ),
                (
                    "A2",
                    vec!["Erick Morillo"],
                    vec!["The Mad Stuntman"],
                    vec![]
                ),
                (
                    "A3",
                    vec!["Medley Arranger", "Erick Morillo", "Hidden Writer"],
                    vec!["Poet"],
                    vec![]
                ),
                (
                    "B1",
                    vec!["Erick Morillo"],
                    vec![],
                    vec!["Junior Vasquez", "Armand Van Helden"]
                ),
                (
                    "B2",
                    vec!["Erick Morillo"],
                    vec![],
                    vec!["Junior Vasquez", "Armand Van Helden"]
                ),
                (
                    "B3",
                    vec!["Erick Morillo"],
                    vec![],
                    vec!["Armand Van Helden"]
                ),
            ]
        );
    }

    #[test]
    fn a_role_names_its_kinds_whatever_the_detail_and_case() {
        use CreditKind::*;
        for (role, kinds) in [
            ("Remix", vec![Remixer]),
            ("remix [Additional, Uncredited]", vec![Remixer]),
            ("Written-By, Producer", vec![Composer]),
            ("Producer, Written By [Uncredited]", vec![Composer]),
            ("Composed By, Lyrics By", vec![Composer, Lyricist]),
            ("Music By, Words By, Songwriter", vec![Composer, Lyricist]),
            ("Remix, Producer, Remix [Edit]", vec![Remixer]),
            ("Mixed By", vec![]),
            ("Remixed By", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(credit_kinds(role), kinds, "{role:?}");
        }
    }

    #[test]
    fn a_credit_names_tracks_by_position_list_range_and_side() {
        let positions: Vec<String> = ["A1", "A2", "A3", "B1", "B2", "C"]
            .iter()
            .map(|p| p.to_string())
            .collect();
        let covered = |named: &str| -> Vec<&str> {
            positions
                .iter()
                .filter(|position| credit_covers(named, position, &positions))
                .map(String::as_str)
                .collect()
        };
        assert_eq!(covered(""), vec!["A1", "A2", "A3", "B1", "B2", "C"]);
        assert_eq!(covered("A2"), vec!["A2"]);
        assert_eq!(covered("a1, B2"), vec!["A1", "B2"]);
        assert_eq!(covered("A2 to B1"), vec!["A2", "A3", "B1"]);
        assert_eq!(covered("B1 to A2"), vec!["A2", "A3", "B1"]);
        assert_eq!(covered("A1, A3 to B1"), vec!["A1", "A3", "B1"]);
        assert_eq!(covered("B"), vec!["B1", "B2"]);
        assert_eq!(covered("C"), vec!["C"]);
        assert_eq!(covered("A2b"), vec!["A2"]);
        assert_eq!(covered("D1"), Vec::<&str>::new());
        assert_eq!(covered("A1 to D9"), Vec::<&str>::new());
    }

    /// The release that raised #146 turned out NOT to be multi-disc: one CD,
    /// plain positions. Nothing should be invented for it -- a disc tag written
    /// on a single-CD release is a wrong tag, not a helpful default.
    #[test]
    fn a_single_disc_release_states_one_disc_and_no_per_track_disc() {
        let body = r#"{
            "id": 316795,
            "title": "La Bush",
            "artists": [{"name": "Various"}],
            "formats": [
                {"name": "CD", "qty": "1", "descriptions": ["Compilation", "Mixed"]}
            ],
            "tracklist": [
                {"type_": "track", "position": "1", "title": "Desert Rain"},
                {"type_": "track", "position": "2", "title": "Radio"}
            ]
        }"#;
        let release = parse_release(body).unwrap();

        assert_eq!(release.disc_total, Some(1));
        assert!(release.tracks.iter().all(|t| t.disc.is_none()));
    }

    /// A vinyl side is not a disc. Positions like "A"/"B" must stay out of the
    /// disc field -- mapping a side to a disc is the separate, opt-in #105 path.
    #[test]
    fn vinyl_sides_do_not_become_disc_numbers() {
        let body = r#"{
            "id": 249504,
            "title": "Single",
            "artists": [{"name": "Someone"}],
            "formats": [{"name": "Vinyl", "qty": "1", "descriptions": ["12\""]}],
            "tracklist": [
                {"type_": "track", "position": "A1", "title": "A side"},
                {"type_": "track", "position": "B", "title": "B side"}
            ]
        }"#;
        let release = parse_release(body).unwrap();
        assert!(release.tracks.iter().all(|t| t.disc.is_none()));
    }

    /// A malformed or missing `qty` contributes nothing rather than defaulting
    /// to one, so a broken release doesn't produce a confidently wrong total.
    #[test]
    fn an_unusable_format_quantity_yields_no_disc_total() {
        let body = r#"{
            "id": 1,
            "title": "T",
            "artists": [{"name": "A"}],
            "formats": [{"name": "CD", "qty": "", "descriptions": []}],
            "tracklist": []
        }"#;
        assert_eq!(parse_release(body).unwrap().disc_total, None);
    }

    #[test]
    fn maps_release_with_styles_and_strips_artist_suffix() {
        let body = r#"{
            "id": 249504,
            "title": "Never Gonna Give You Up",
            "year": 1987,
            "artists": [{"name": "Rick Astley (2)"}],
            "genres": ["Electronic"],
            "styles": ["Synth-pop"],
            "labels": [
                {"name": "Antler-Subway", "catno": "AS 5606"},
                {"name": "Antler-Subway", "catno": "7243 8 52174 2 5"},
                {"name": "No Catno Label", "catno": "none"}
            ],
            "images": [
                {"type": "secondary", "uri": "https://img.discogs.com/back.jpg"},
                {"type": "primary", "uri": "https://img.discogs.com/front.jpg", "uri150": "https://img.discogs.com/front-150.jpg"}
            ],
            "formats": [
                {"name": "Vinyl", "qty": "1", "descriptions": ["12\"", "33 ⅓ RPM"]}
            ],
            "tracklist": [
                {"type_": "heading", "position": "", "title": "Side A"},
                {"type_": "track", "position": "A", "title": "Never Gonna Give You Up", "duration": "3:32"},
                {"position": "B", "title": "Never Gonna Give You Up (Instrumental)", "duration": ""}
            ]
        }"#;
        let release = parse_release(body).unwrap();

        assert_eq!(release.id, ReleaseId("249504".to_string()));
        assert_eq!(release.artist, "Rick Astley"); // suffix stripped
        assert_eq!(release.year, Some(1987));
        // Genres and styles are kept separate (#26).
        assert_eq!(release.genres, vec!["Electronic"]);
        assert_eq!(release.styles, vec!["Synth-pop"]);
        // Format descriptor (#106): first format's name + descriptions joined.
        assert_eq!(release.format.as_deref(), Some("Vinyl, 12\", 33 ⅓ RPM"));
        // Primary image picked (full-res `uri`), not the secondary/back one.
        assert_eq!(
            release.cover_image_url.as_deref(),
            Some("https://img.discogs.com/front.jpg")
        );
        // All label/catno pairs kept in order (#90); a "none" catno → None.
        assert_eq!(release.labels.len(), 3);
        assert_eq!(release.labels[0].name, "Antler-Subway");
        assert_eq!(release.labels[0].catalog_number.as_deref(), Some("AS 5606"));
        assert_eq!(
            release.labels[1].catalog_number.as_deref(),
            Some("7243 8 52174 2 5")
        );
        assert_eq!(release.labels[2].catalog_number, None);
        // Heading filtered out; two real tracks remain.
        assert_eq!(release.tracks.len(), 2);
        assert_eq!(release.tracks[0].position, "A");
        assert_eq!(release.tracks[0].duration_secs, Some(212));
        // An empty duration is normal on Discogs, not an error.
        assert_eq!(release.tracks[1].duration_secs, None);
        assert_eq!(
            release.tracks[1].title,
            "Never Gonna Give You Up (Instrumental)"
        );
    }

    #[test]
    fn primary_image_falls_back_to_first_and_absent_when_empty() {
        // No image flagged "primary" -> first image wins.
        let images = serde_json::json!([
            {"type": "secondary", "uri": "https://img.discogs.com/a.jpg"},
            {"type": "secondary", "uri": "https://img.discogs.com/b.jpg"}
        ]);
        assert_eq!(
            primary_image_url(Some(&images)).as_deref(),
            Some("https://img.discogs.com/a.jpg")
        );

        // No images at all -> None.
        assert_eq!(primary_image_url(None), None);
        assert_eq!(primary_image_url(Some(&serde_json::json!([]))), None);
    }

    #[test]
    fn parses_listed_durations_and_tolerates_junk() {
        assert_eq!(parse_duration("4:38"), Some(278));
        assert_eq!(parse_duration("2:22"), Some(142));
        assert_eq!(parse_duration(" 5:21 "), Some(321));
        assert_eq!(parse_duration("1:04:38"), Some(3878));
        // Absent or unusable values are simply unknown.
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("   "), None);
        assert_eq!(parse_duration("?"), None);
        // A bare number is not a duration.
        assert_eq!(parse_duration("238"), None);
    }

    #[test]
    fn status_mapping_covers_the_documented_cases() {
        assert!(matches!(status_to_error(403, None), ProviderError::Auth(_)));
        assert!(matches!(
            status_to_error(404, None),
            ProviderError::NotFound
        ));
        assert!(matches!(
            status_to_error(429, Some("120")),
            ProviderError::RateLimited {
                retry_after_secs: 120
            }
        ));
        assert!(matches!(
            status_to_error(429, None),
            ProviderError::RateLimited {
                retry_after_secs: 60
            }
        ));
        assert!(matches!(
            status_to_error(500, None),
            ProviderError::Other(_)
        ));
    }
}

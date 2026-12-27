//! Lyrics query cleanup and LRCLIB result choice (ARCHITECTURE §9.1). Browsers report YouTube /
//! YouTube Music tracks with channel names ("X - Topic", "XVEVO", label channels), no album, and
//! titles such as "Artist - Song (Official Video)" or "Song | Film | Cast | Singer"; LRCLIB
//! matches on the bare song and one artist. Pure, unit tested.

/// Credited names kept per query (ARCHITECTURE §4 rule 3): a pipe title lists cast and crew,
/// and only the first few singers help matching.
pub const MAX_ARTISTS: usize = 8;

/// Lowest candidate score accepted. An exact title with a duration within a few seconds, or
/// any title match backed by an artist, clears it; a bare title match does not.
const MIN_SCORE: f32 = 5.0;

/// Bracketed title noise, matched on the lowercased inner text.
fn noise(inner: &str) -> bool {
    let s = inner.trim();
    s.contains("official")
        || s.contains("lyric")
        || s.contains("video")
        || s.contains("visuali")
        || s.starts_with("feat.")
        || s.starts_with("feat ")
        || s.starts_with("ft.")
        || s.starts_with("ft ")
        || s.starts_with("featuring ")
        // `(From "Film")`: Indian soundtrack releases name the film; LRCLIB titles may not.
        || s.starts_with("from ")
        || matches!(
            s,
            "audio" | "4k" | "hd" | "hq" | "mv" | "m/v" | "explicit" | "clean" | "visualizer"
        )
}

/// Removes every `(...)` / `[...]` group whose content is noise; keeps the rest ("(Live)",
/// "(Remix)") because LRCLIB titles carry those too.
fn strip_groups(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(i) = rest.find(['(', '[']) {
        let close = if rest.as_bytes()[i] == b'(' { ')' } else { ']' };
        let Some(len) = rest[i + 1..].find(close) else {
            break;
        };
        let inner = &rest[i + 1..i + 1 + len];
        out.push_str(&rest[..i]);
        if !noise(&inner.to_lowercase()) {
            out.push_str(&rest[i..i + len + 2]);
        }
        rest = &rest[i + len + 2..];
    }
    out.push_str(rest);
    out
}

/// Featured-artist markers, as they follow a space or an opening bracket.
const FEAT: [&str; 5] = ["feat. ", "feat ", "ft. ", "ft ", "featuring "];

/// Cuts a trailing " feat. X" / " ft. X" / " featuring X" (case-insensitive).
fn strip_feat(title: &str) -> &str {
    let lower = title.to_ascii_lowercase();
    FEAT.iter()
        .filter_map(|m| lower.find(&format!(" {m}")))
        .min()
        .map_or(title, |i| &title[..i])
}

/// The names after every feat. marker in a title ("Song (feat. A & B)" gives A and B).
fn feat_credits(title: &str) -> Vec<String> {
    let lower = title.to_ascii_lowercase();
    let mut out = Vec::new();
    for m in FEAT {
        for (i, _) in lower.match_indices(m) {
            let at_word = i == 0 || matches!(lower.as_bytes()[i - 1], b' ' | b'(' | b'[');
            if !at_word {
                continue;
            }
            let rest = &title[i + m.len()..];
            let end = rest.find([')', ']', '|', '(', '[']).unwrap_or(rest.len());
            let names = split_dash(&rest[..end]).map_or(&rest[..end], |(l, _)| l);
            out.extend(
                split_credits(strip_trailing(names))
                    .into_iter()
                    .map(str::to_owned),
            );
        }
    }
    out
}

/// Cuts " | Label" style suffixes (artist field).
fn strip_pipe(s: &str) -> &str {
    s.find(" | ").map_or(s, |i| &s[..i])
}

/// Channels of record labels and aggregators that upload other artists' songs, so their name
/// is never the artist. Mostly the large Indian labels, whose "Song | Film | Cast | Singer"
/// titles are the case this handles; generic " Records" / " Music" names are caught by suffix.
const LABELS: [&str; 16] = [
    "t-series",
    "tseries",
    "t series",
    "sony music",
    "zee music",
    "tips official",
    "tips music",
    "tips films",
    "saregama",
    "yrf",
    "yash raj films",
    "speed records",
    "desi music factory",
    "vevo",
    "various artists",
    "eros now",
];

/// Starts with a label name followed by nothing or a space ("Saregama Music", not "Tipsy").
fn is_label(s: &str) -> bool {
    let l = s.trim().to_lowercase();
    LABELS
        .iter()
        .any(|x| l == *x || l.strip_prefix(x).is_some_and(|r| r.starts_with(' ')))
}

/// A label or a generic company channel: never an artist.
fn label_like(s: &str) -> bool {
    let l = s.trim().to_lowercase();
    is_label(&l)
        || [" records", " music", " entertainment", " tv", " company"]
            .iter()
            .any(|x| l.ends_with(x))
}

/// Trailing title words outside brackets that are upload decorations, lowercased, longest
/// first so "official video" goes before "video".
const TRAILING: [&str; 16] = [
    "official music video",
    "official lyric video",
    "full video song",
    "official video",
    "official audio",
    "lyrical video",
    "lyric video",
    "video song",
    "full video",
    "full song",
    "lyrical",
    "lyrics",
    "audio",
    "official",
    "4k",
    "hd",
];

/// Cuts trailing decoration words (repeatedly) and the separators they leave behind.
fn strip_trailing(s: &str) -> &str {
    let mut t = s.trim_end();
    loop {
        let lower = t.to_lowercase();
        let Some(n) = TRAILING.iter().find_map(|w| {
            let cut = lower.len().checked_sub(w.len())?;
            let at_word = cut == 0 || lower.as_bytes()[cut - 1] == b' ';
            (lower.ends_with(w) && at_word && t.is_char_boundary(cut)).then_some(cut)
        }) else {
            break;
        };
        t = t[..n].trim_end_matches([' ', '-', ':', '\u{2013}', '\u{2014}']);
    }
    t
}

/// "Full Video: Song" / "Lyrical: Song": a decoration before a colon goes.
fn strip_lead(s: &str) -> &str {
    match s.split_once(':') {
        Some((head, rest)) if strip_trailing(head).is_empty() || noise(&head.to_lowercase()) => {
            rest.trim()
        }
        _ => s,
    }
}

/// One `|`-delimited title segment, cleaned; empty when it is pure decoration.
fn segment(raw: &str) -> String {
    let t = strip_groups(raw);
    let t = strip_lead(t.trim());
    let t = strip_trailing(strip_feat(t));
    let t = collapse(t);
    let lower = t.to_lowercase();
    let year = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    if noise(&lower) || year || is_label(&t) {
        String::new()
    } else {
        t
    }
}

/// Splits a credit list on ",", "&", " / ", spaced " x " / " × " and feat. markers. A hyphen
/// never splits ("Sachin-Jigar" is one act), nor does an "x" inside a word ("Alex").
fn split_credits(s: &str) -> Vec<&str> {
    const SEPS: [&str; 10] = [
        ",",
        "&",
        " / ",
        " x ",
        " \u{d7} ",
        " feat. ",
        " feat ",
        " ft. ",
        " ft ",
        " featuring ",
    ];
    // ASCII lowercasing keeps byte offsets, so indices into `lower` are valid in `s`.
    let lower = s.to_ascii_lowercase();
    let mut cuts: Vec<(usize, usize)> = SEPS
        .iter()
        .flat_map(|sep| lower.match_indices(sep).map(|(i, _)| (i, sep.len())))
        .collect();
    cuts.sort_unstable();
    let mut out = Vec::new();
    let mut at = 0;
    for (i, n) in cuts {
        if i >= at {
            out.push(s[at..i].trim());
            at = i + n;
        }
    }
    out.push(s[at..].trim());
    out.retain(|x| !x.is_empty());
    out
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Latin letters with diacritics to their base letter, so "Brahmāstra" matches "Brahmastra"
/// (IAST transliterations and European names are the common cases).
fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' | 'ḍ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ḥ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => 'i',
        'ł' => 'l',
        'ṁ' | 'ṃ' => 'm',
        'ñ' | 'ń' | 'ň' | 'ṅ' | 'ṇ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ŕ' | 'ř' | 'ṛ' => 'r',
        'ś' | 'š' | 'ş' | 'ș' | 'ṣ' => 's',
        'ť' | 'ţ' | 'ț' | 'ṭ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        _ => c,
    }
}

/// Lowercase letters and digits only, diacritics folded, for comparisons that ignore spacing,
/// punctuation and accents.
pub fn norm(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(fold)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Strips channel decorations from an artist; the bool says whether it looked like a channel
/// or label (then the title's "Artist - Song" form is trusted).
fn strip_channel(artist: &str) -> (&str, bool) {
    let a = strip_pipe(artist).trim();
    // Before the suffixes: "Tips Official" is a label, not an act called "Tips".
    if label_like(a) {
        return (a, true);
    }
    let lower = a.to_ascii_lowercase();
    for suffix in [
        " - topic",
        "vevo",
        " official channel",
        " - official",
        " official",
        "official",
    ] {
        if lower.ends_with(suffix) && lower.len() > suffix.len() {
            return (a[..a.len() - suffix.len()].trim(), true);
        }
    }
    (a, false)
}

/// Splits "Artist - Song" on a spaced hyphen, en dash or em dash.
fn split_dash(title: &str) -> Option<(&str, &str)> {
    [" - ", " \u{2013} ", " \u{2014} "]
        .iter()
        .filter_map(|d| title.find(d).map(|i| (i, d.len())))
        .min()
        .map(|(i, n)| (title[..i].trim(), title[i + n..].trim()))
}

/// What LRCLIB is asked for, and what its answers are matched against.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cleaned {
    pub title: String,
    /// The one artist sent to LRCLIB; empty when unknown (a label channel with no credits).
    pub artist: String,
    /// Every credited name, the primary first, for matching only (capped at MAX_ARTISTS).
    pub artists: Vec<String>,
}

/// Adds a credited name unless it is empty, a label, a duplicate, or over the cap.
fn push_artist(list: &mut Vec<String>, name: &str) {
    let name = collapse(name.trim_matches(['"', '\'']));
    let key = norm(&name);
    if list.len() >= MAX_ARTISTS
        || key.is_empty()
        || label_like(&name)
        || list.iter().any(|x| norm(x) == key)
    {
        return;
    }
    list.push(name);
}

/// The song and artists LRCLIB should be asked for. Pipe-delimited titles ("Song | Film |
/// Cast | Singer") are split: decoration segments go, the song is the first segment left, and
/// when the artist field is a channel or label the last segment left names the artist.
pub fn clean(artist: &str, title: &str) -> Cleaned {
    let (a, channel) = strip_channel(artist);
    let mut credits = Vec::new();
    if !label_like(a) {
        for x in split_credits(a) {
            push_artist(&mut credits, x);
        }
    }
    let feats = feat_credits(title);
    let segs: Vec<String> = title
        .split('|')
        .map(segment)
        .filter(|s| !s.is_empty())
        .collect();
    let Some(first) = segs.first() else {
        let t = collapse(strip_feat(strip_groups(title).trim()));
        return finish(t, credits, &feats);
    };
    let from_pipe = channel && segs.len() >= 2;
    if from_pipe {
        // Singers come last; cast and film segments only widen the match.
        credits.clear();
        for seg in segs[1..].iter().rev() {
            for x in split_credits(seg) {
                push_artist(&mut credits, x);
            }
        }
    }
    let mut t = first.as_str();
    if let Some((left, right)) = split_dash(t) {
        let nl = norm(left);
        let matches = credits.iter().any(|c| {
            let nc = norm(c);
            nl == nc || nl.contains(&nc) || nc.contains(&nl)
        });
        if !left.is_empty() && !right.is_empty() {
            if from_pipe {
                // "Song - Film | ... | Singer" unless the left side is the singer.
                t = if matches { right } else { left };
            } else if credits.is_empty() || channel || matches {
                // "Artist - Song": the title's artist leads.
                let mut lead = Vec::new();
                for x in split_credits(left) {
                    push_artist(&mut lead, x);
                }
                for x in &credits {
                    push_artist(&mut lead, x);
                }
                credits = lead;
                t = right;
            }
        }
    }
    let t = collapse(strip_trailing(strip_feat(t.trim())));
    finish(t, credits, &feats)
}

fn finish(title: String, mut artists: Vec<String>, feats: &[String]) -> Cleaned {
    for f in feats {
        push_artist(&mut artists, f);
    }
    Cleaned {
        title,
        artist: artists.first().cloned().unwrap_or_default(),
        artists,
    }
}

/// One `/api/search` (or `/api/get`) item, reduced to what the choice needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub title: String,
    pub artist: String,
    /// Seconds; 0 when unknown.
    pub duration: f32,
    pub synced: bool,
    pub has_lyrics: bool,
}

/// Versions of a song whose lyrics or timing differ from the original. A candidate that is one
/// loses unless the playing title says so too.
const VARIANTS: [&str; 12] = [
    "karaoke",
    "instrumental",
    "cover",
    "remix",
    "slowed",
    "reverb",
    "sped up",
    "nightcore",
    "8d",
    "lofi",
    "lo fi",
    "acapella",
];

/// Lowercased, folded words of `s`, space-delimited with a leading and trailing space.
fn spaced_words(s: &str) -> String {
    let mut out = String::from(" ");
    for w in s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        out.extend(w.chars().flat_map(char::to_lowercase).map(fold));
        out.push(' ');
    }
    out
}

fn is_variant(cand: &str, playing: &str) -> bool {
    let (c, p) = (spaced_words(cand), spaced_words(playing));
    VARIANTS.iter().any(|v| {
        let k = format!(" {v} ");
        c.contains(&k) && !p.contains(&k)
    })
}

enum ArtistMatch {
    /// The query has no artist to compare.
    Unknown,
    Exact,
    Partial,
    Miss,
}

/// Overlap of the candidate's credited names with any of the query's.
fn artist_match(cand: &str, artists: &[String]) -> ArtistMatch {
    let q: Vec<String> = artists
        .iter()
        .map(|a| norm(a))
        .filter(|a| !a.is_empty())
        .collect();
    if q.is_empty() {
        return ArtistMatch::Unknown;
    }
    let mut c: Vec<String> = split_credits(cand).into_iter().map(norm).collect();
    c.push(norm(cand));
    c.retain(|x| !x.is_empty());
    if c.iter().any(|x| q.contains(x)) {
        return ArtistMatch::Exact;
    }
    // Short names would match inside unrelated ones.
    let part = |x: &String, y: &String| x.chars().count() >= 4 && y.contains(x.as_str());
    if c.iter().any(|x| q.iter().any(|y| part(x, y) || part(y, x))) {
        ArtistMatch::Partial
    } else {
        ArtistMatch::Miss
    }
}

/// Score of a candidate for the cleaned query, None when it cannot be the track: no lyrics, an
/// unrelated title, a contained title without an artist match, a duration off by more than
/// 10 s (35 s with an exact title and artist), or a total under MIN_SCORE.
pub fn score(c: &Candidate, title: &str, artists: &[String], duration_s: u32) -> Option<f32> {
    if !c.has_lyrics {
        return None;
    }
    // LRCLIB titles carry the same decorations ("(From \"Film\")") the playing one lost.
    let (ct, qt) = (norm(strip_feat(&strip_groups(&c.title))), norm(title));
    if ct.is_empty() || qt.is_empty() {
        return None;
    }
    let exact = ct == qt;
    if !exact && !(ct.contains(&qt) || qt.contains(&ct)) {
        return None;
    }
    let (a, matched) = match artist_match(&c.artist, artists) {
        ArtistMatch::Exact => (3.0, true),
        ArtistMatch::Partial => (2.0, true),
        ArtistMatch::Unknown => (0.0, false),
        ArtistMatch::Miss => (-1.5, false),
    };
    if !exact && !matched {
        return None;
    }
    let d = if duration_s > 0 && c.duration > 0.0 {
        let diff = (c.duration - duration_s as f32).abs();
        if diff <= 10.0 {
            3.0 - 0.2 * diff
        } else if diff <= 35.0 && exact && matched {
            // Video uploads add intros and outros to the same recording.
            -1.0
        } else {
            return None;
        }
    } else {
        0.0
    };
    let v = if is_variant(&format!("{} {}", c.title, c.artist), title) {
        -6.0
    } else {
        0.0
    };
    let s = if exact { 4.0 } else { 2.0 } + a + d + v;
    (s >= MIN_SCORE).then_some(s)
}

/// Index and score of the best candidate whose `synced` flag equals `synced`, if any passes.
pub fn best(
    cands: &[Candidate],
    title: &str,
    artists: &[String],
    duration_s: u32,
    synced: bool,
) -> Option<(usize, f32)> {
    cands
        .iter()
        .enumerate()
        .filter(|(_, c)| c.synced == synced)
        .filter_map(|(i, c)| score(c, title, artists, duration_s).map(|s| (i, s)))
        .max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(a: &str, t: &str) -> (String, String) {
        let q = clean(a, t);
        (q.artist, q.title)
    }

    fn pair(a: &str, t: &str) -> (String, String) {
        (a.to_owned(), t.to_owned())
    }

    #[test]
    fn youtube_music_topic_channels() {
        assert_eq!(
            c("Imagine Dragons - Topic", "Believer"),
            pair("Imagine Dragons", "Believer")
        );
        assert_eq!(c("Release - Topic", "Song"), pair("Release", "Song"));
    }

    #[test]
    fn vevo_channel_takes_the_artist_from_the_title() {
        assert_eq!(
            c(
                "ImagineDragonsVEVO",
                "Imagine Dragons - Believer (Official Music Video)"
            ),
            pair("Imagine Dragons", "Believer")
        );
        assert_eq!(
            c("TaylorSwiftVEVO", "Anti-Hero"),
            pair("TaylorSwift", "Anti-Hero")
        );
    }

    #[test]
    fn artist_repeated_in_the_title() {
        assert_eq!(
            c(
                "The Weeknd",
                "The Weeknd - Blinding Lights (Official Audio)"
            ),
            pair("The Weeknd", "Blinding Lights")
        );
        assert_eq!(
            c("Dua Lipa", "Dua Lipa \u{2013} Levitating (Lyric Video)"),
            pair("Dua Lipa", "Levitating")
        );
    }

    #[test]
    fn empty_artist_splits_the_title() {
        assert_eq!(
            c("", "Coldplay - Yellow (Official Video) [4K]"),
            pair("Coldplay", "Yellow")
        );
    }

    #[test]
    fn label_channel_splits_the_title() {
        assert_eq!(
            c("Atlantic Records", "Ed Sheeran - Shape of You [HD]"),
            pair("Ed Sheeran", "Shape of You")
        );
    }

    #[test]
    fn bracket_noise_is_removed_and_the_rest_kept() {
        assert_eq!(c("A", "Song [4K]"), pair("A", "Song"));
        assert_eq!(c("A", "Song (Lyrics)"), pair("A", "Song"));
        assert_eq!(c("A", "Song (Visualizer)"), pair("A", "Song"));
        assert_eq!(c("A", "Song [MV]"), pair("A", "Song"));
        assert_eq!(c("A", "Song (Audio)"), pair("A", "Song"));
        assert_eq!(c("A", "Song (Full Video)"), pair("A", "Song"));
        assert_eq!(c("A", "Song (Lyrical)"), pair("A", "Song"));
        assert_eq!(c("A", "Song [From \"Film\"]"), pair("A", "Song"));
        assert_eq!(c("A", "Song (Live)"), pair("A", "Song (Live)"));
        assert_eq!(c("A", "Song (Remix)"), pair("A", "Song (Remix)"));
    }

    #[test]
    fn featured_artists_leave_the_title_and_join_the_credits() {
        assert_eq!(c("A", "Song (feat. Other)"), pair("A", "Song"));
        assert_eq!(c("A", "Song (ft. Other)"), pair("A", "Song"));
        assert_eq!(c("A", "Song feat. Other"), pair("A", "Song"));
        assert_eq!(c("A", "Song Ft. Other & More"), pair("A", "Song"));
        assert_eq!(
            clean("A", "Song Ft. Other & More").artists,
            ["A", "Other", "More"]
        );
        // "ft" inside a word is not a marker.
        assert_eq!(clean("A", "Soft Song").artists, ["A"]);
    }

    #[test]
    fn pipe_suffixes_are_cut() {
        assert_eq!(c("Artist | Some Label", "Song"), pair("Artist", "Song"));
        assert_eq!(
            c("Artist", "Song | Official Video | 2024"),
            pair("Artist", "Song")
        );
    }

    #[test]
    fn pipe_delimited_youtube_titles() {
        // Label channel: song first, singer last; film, cast and decorations dropped.
        assert_eq!(
            c(
                "T-Series",
                "Tum Hi Ho Full Video Song | Aashiqui 2 | Aditya Roy Kapur, Shraddha Kapoor | Arijit Singh"
            ),
            pair("Arijit Singh", "Tum Hi Ho")
        );
        assert_eq!(
            c(
                "Saregama Music",
                "Lyrical: Kesariya | Brahmastra | Ranbir Kapoor | Alia Bhatt | Pritam | Arijit Singh"
            ),
            pair("Arijit Singh", "Kesariya")
        );
        assert_eq!(
            c(
                "Sony Music India",
                "Song Name | Film | Singer One, Singer Two | Official Video | 4K"
            ),
            pair("Singer One", "Song Name")
        );
        assert_eq!(
            c(
                "T-Series",
                "Kesariya - Brahmastra | Ranbir Kapoor | Alia Bhatt | Pritam | Arijit Singh | T-Series"
            ),
            pair("Arijit Singh", "Kesariya")
        );
        assert_eq!(
            c("Zee Music Company", "Full Video: Lahore | Guru Randhawa"),
            pair("Guru Randhawa", "Lahore")
        );
        // A real artist field is kept; only the title is cut.
        assert_eq!(
            c(
                "Arijit Singh",
                "Apna Bana Le - Full Video | Bhediya | Varun Dhawan, Kriti Sanon | Sachin-Jigar"
            ),
            pair("Arijit Singh", "Apna Bana Le")
        );
    }

    #[test]
    fn soundtrack_release_with_several_credits() {
        let q = clean(
            "Pritam, Arijit Singh, Amitabh Bhattacharya",
            "Kesariya (From \"Brahm\u{101}stra\")",
        );
        assert_eq!(q.title, "Kesariya");
        assert_eq!(q.artist, "Pritam");
        assert_eq!(
            q.artists,
            ["Pritam", "Arijit Singh", "Amitabh Bhattacharya"]
        );
    }

    #[test]
    fn label_pipe_titles_name_the_singer() {
        let q = clean(
            "T-Series",
            "Tum Hi Ho | Aashiqui 2 | Aditya Roy Kapur, Shraddha Kapoor | Arijit Singh",
        );
        assert_eq!(
            (q.artist.as_str(), q.title.as_str()),
            ("Arijit Singh", "Tum Hi Ho")
        );
        assert!(!q.artists.iter().any(|a| a.contains("Series")));
        let q = clean(
            "Zee Music Company",
            "Apna Bana Le - Bhediya | Varun Dhawan, Kriti Sanon | Sachin-Jigar, Arijit Singh",
        );
        assert_eq!(q.title, "Apna Bana Le");
        assert_eq!(q.artist, "Sachin-Jigar");
        assert!(q.artists.iter().any(|a| a == "Arijit Singh"));
        assert!(q.artists.len() <= MAX_ARTISTS);
    }

    #[test]
    fn featured_singer_joins_the_credits() {
        let q = clean("Jasleen Royal", "Heeriye (feat. Arijit Singh)");
        assert_eq!(q.title, "Heeriye");
        assert_eq!(q.artist, "Jasleen Royal");
        assert_eq!(q.artists, ["Jasleen Royal", "Arijit Singh"]);
    }

    #[test]
    fn credits_split_on_separators_but_not_inside_names() {
        assert_eq!(split_credits("Alex Warren"), ["Alex Warren"]);
        assert_eq!(split_credits("Max"), ["Max"]);
        assert_eq!(split_credits("A x B"), ["A", "B"]);
        assert_eq!(split_credits("A \u{d7} B"), ["A", "B"]);
        assert_eq!(
            split_credits("Vishal-Shekhar & Shilpa Rao"),
            ["Vishal-Shekhar", "Shilpa Rao"]
        );
        assert_eq!(split_credits("A, B feat. C"), ["A", "B", "C"]);
        assert_eq!(split_credits("A / B"), ["A", "B"]);
    }

    #[test]
    fn label_names_are_never_artists() {
        for l in [
            "T-Series",
            "Tips Official",
            "YRF",
            "Desi Music Factory",
            "VEVO",
            "Various Artists",
        ] {
            assert!(clean(l, "Song").artist.is_empty(), "{l}");
        }
        assert!(!label_like("Tipsy"));
    }

    #[test]
    fn bare_trailing_decorations_are_cut() {
        assert_eq!(c("A", "Song Lyrics"), pair("A", "Song"));
        assert_eq!(c("A", "Song Full Video"), pair("A", "Song"));
        assert_eq!(c("A", "Song 4K"), pair("A", "Song"));
        assert_eq!(c("A", "Song - Official Video"), pair("A", "Song"));
        assert_eq!(c("A", "Song Official Video HD"), pair("A", "Song"));
        assert_eq!(c("A", "Song feat. B Official Audio"), pair("A", "Song"));
        assert_eq!(
            clean("A", "Song feat. B Official Audio").artists,
            ["A", "B"]
        );
        // A word that merely ends like a decoration stays.
        assert_eq!(c("A", "Radio"), pair("A", "Radio"));
    }

    #[test]
    fn spotify_style_dash_titles_are_left_alone() {
        assert_eq!(
            c("The Beatles", "Something - Remastered 2009"),
            pair("The Beatles", "Something - Remastered 2009")
        );
    }

    #[test]
    fn whitespace_collapses() {
        assert_eq!(c("  A   B ", "  Song   Name  "), pair("A B", "Song Name"));
    }

    #[test]
    fn norm_folds_diacritics() {
        assert_eq!(norm("Brahm\u{101}stra"), norm("Brahmastra"));
        assert_eq!(norm("Beyonc\u{e9}"), "beyonce");
    }

    fn cand(t: &str, a: &str, d: f32, synced: bool) -> Candidate {
        Candidate {
            title: t.into(),
            artist: a.into(),
            duration: d,
            synced,
            has_lyrics: true,
        }
    }

    fn arts(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn pick(list: &[Candidate], t: &str, a: &[&str], d: u32) -> Option<usize> {
        best(list, t, &arts(a), d, true).map(|(i, _)| i)
    }

    #[test]
    fn scorer_prefers_matching_close_duration() {
        let id = ["Imagine Dragons"];
        let list = [
            cand("Believer", "Imagine Dragons", 204.0, true),
            cand("Believer (Live)", "Imagine Dragons", 230.0, true),
        ];
        assert_eq!(pick(&list, "Believer", &id, 204), Some(0));
        // Closer duration wins between two exact matches.
        let list = [
            cand("Believer", "Imagine Dragons", 207.0, true),
            cand("Believer", "Imagine Dragons", 204.5, true),
        ];
        assert_eq!(pick(&list, "Believer", &id, 204), Some(1));
        // Unrelated titles and silent items never qualify.
        let list = [cand("Other Song", "Imagine Dragons", 0.0, true)];
        assert_eq!(pick(&list, "Believer", &id, 0), None);
        let mut silent = cand("Believer", "Imagine Dragons", 204.0, true);
        silent.has_lyrics = false;
        assert_eq!(pick(&[silent], "Believer", &id, 204), None);
    }

    #[test]
    fn synced_pass_ignores_plain_records() {
        let list = [
            cand("Kesariya", "Arijit Singh", 268.0, false),
            cand("Unrelated", "Arijit Singh", 268.0, true),
            cand("Kesariya", "Someone Else", 100.0, true),
            cand("Kesariya", "Arijit Singh", 268.0, true),
        ];
        let a = ["Pritam", "Arijit Singh"];
        assert_eq!(pick(&list, "Kesariya", &a, 268), Some(3));
        assert_eq!(
            best(&list, "Kesariya", &arts(&a), 268, false).map(|(i, _)| i),
            Some(0)
        );
    }

    #[test]
    fn variants_lose_unless_the_playing_title_names_them() {
        let a = ["Artist"];
        let list = [
            cand("Song (Remix)", "Artist", 200.0, true),
            cand("Song", "Karaoke Hits", 200.0, true),
            cand("Song (Slowed + Reverb)", "Artist", 200.0, true),
            cand("Song", "Artist", 200.0, true),
        ];
        assert_eq!(pick(&list, "Song", &a, 200), Some(3));
        assert_eq!(pick(&list[..3], "Song", &a, 200), None);
        assert_eq!(pick(&list, "Song (Remix)", &a, 200), Some(0));
    }

    #[test]
    fn decorated_and_accented_candidate_titles_match() {
        let list = [cand(
            "Kesariya (From \"Brahm\u{101}stra\")",
            "Arijit Singh",
            268.0,
            true,
        )];
        assert_eq!(pick(&list, "Kesariya", &["Arijit Singh"], 268), Some(0));
        let list = [cand("Brahm\u{101}stra", "X", 200.0, true)];
        assert_eq!(pick(&list, "Brahmastra", &["X"], 0), Some(0));
    }

    #[test]
    fn long_duration_gap_needs_exact_title_and_artist() {
        let list = [cand("Song", "Artist", 230.0, true)];
        assert_eq!(pick(&list, "Song", &["Artist"], 200), Some(0));
        assert_eq!(pick(&list, "Song", &["Other"], 200), None);
        assert_eq!(pick(&list, "Song", &[], 200), None);
        let list = [cand("Song Extended", "Artist", 230.0, true)];
        assert_eq!(pick(&list, "Song", &["Artist"], 200), None);
        let list = [cand("Song", "Artist", 240.0, true)];
        assert_eq!(pick(&list, "Song", &["Artist"], 200), None);
    }

    #[test]
    fn weak_title_matches_are_rejected() {
        // Contained title, no artist, unknown duration.
        let list = [cand("Song of Summer", "Somebody", 0.0, true)];
        assert_eq!(pick(&list, "Song", &[], 0), None);
        assert_eq!(pick(&list, "Song", &["Artist"], 0), None);
        // Exact title alone is not enough without a duration either.
        let list = [cand("Song", "Somebody", 0.0, true)];
        assert_eq!(pick(&list, "Song", &[], 0), None);
        // Exact title and a close duration pass on the title-only stage.
        let list = [cand("Song", "Somebody", 202.0, true)];
        assert_eq!(pick(&list, "Song", &[], 200), Some(0));
    }
}

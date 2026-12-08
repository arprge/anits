//! Ranked multi-field fuzzy search engine backed by `nucleo-matcher`.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::domain::{CatalogMedia, LibraryCollection, LibraryStatus};

const TITLE_WEIGHT: u32 = 3;
const ALT_TITLE_WEIGHT: u32 = 2;
const GENRE_WEIGHT: u32 = 1;
const MULTI_FIELD_BONUS: u32 = 16;
const EXACT_TITLE_MATCH_BONUS: u32 = 128;
const SUBSTR_TITLE_MATCH_BONUS: u32 = 64;
const EXACT_ALT_MATCH_BONUS: u32 = 48;
const SUBSTR_ALT_MATCH_BONUS: u32 = 24;

/// A single ranked search result pointing to an [`crate::domain::AnimeItem`] in a [`LibraryCollection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub status: LibraryStatus,
    pub item_idx: usize,
    pub score: u32,
    /// Sorted, deduplicated Unicode character indices matched within `item.title` (empty if `title` did not match).
    pub title_indices: Vec<u32>,
}

/// A single ranked search result pointing to a [`CatalogMedia`] item in a slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSearchHit {
    pub item_idx: usize,
    pub score: u32,
    pub title_indices: Vec<u32>,
}

/// Reusable multi-field fuzzy search engine backed by [`nucleo_matcher::Matcher`].
///
/// Reuses internal UTF-32 and scratch buffers across queries and items to avoid per-item heap
/// allocations on the filtering hot path.
#[derive(Debug)]
pub struct FuzzySearchEngine {
    matcher: Matcher,
    buf: Vec<char>,
    indices_buf: Vec<u32>,
    genre_buf: String,
}

impl Default for FuzzySearchEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl FuzzySearchEngine {
    /// Creates a new [`FuzzySearchEngine`] configured with [`Config::DEFAULT`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
            indices_buf: Vec::new(),
            genre_buf: String::new(),
        }
    }

    /// Filters and ranks items across `statuses` matching `query`.
    ///
    /// Empty or whitespace-only queries (or patterns containing no matchable atoms) return an empty
    /// `Vec`, as `AppState` bypasses fuzzy search when `filter_query.trim()` is empty.
    ///
    /// Matching items are sorted by `score` descending, breaking ties deterministically by
    /// `(status.index(), item_idx)` ascending.
    pub fn filter_and_rank(
        &mut self,
        library: &LibraryCollection,
        statuses: &[LibraryStatus],
        query: &str,
    ) -> Vec<SearchHit> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }

        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        if pattern.atoms.is_empty() {
            return Vec::new();
        }

        let mut hits = Vec::new();

        for &status in statuses {
            for (item_idx, item) in library.items_for(status).iter().enumerate() {
                if let Some((score, title_indices)) = self.score_fields(
                    &pattern,
                    trimmed,
                    &item.title,
                    item.alt_title.as_deref(),
                    &item.genres,
                ) {
                    hits.push(SearchHit {
                        status,
                        item_idx,
                        score,
                        title_indices,
                    });
                }
            }
        }

        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.status.index().cmp(&b.status.index()))
                .then_with(|| a.item_idx.cmp(&b.item_idx))
        });

        hits
    }

    /// Filters and ranks [`CatalogMedia`] items matching `query`, preserving slice index tie-breaking.
    pub fn filter_catalog_items(
        &mut self,
        items: &[CatalogMedia],
        query: &str,
    ) -> Vec<CatalogSearchHit> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }

        let pattern = Pattern::parse(trimmed, CaseMatching::Smart, Normalization::Smart);
        if pattern.atoms.is_empty() {
            return Vec::new();
        }

        let mut hits = Vec::new();
        for (item_idx, item) in items.iter().enumerate() {
            if let Some((score, title_indices)) = self.score_fields(
                &pattern,
                trimmed,
                &item.title,
                item.alt_title.as_deref(),
                &item.genres,
            ) {
                hits.push(CatalogSearchHit {
                    item_idx,
                    score,
                    title_indices,
                });
            }
        }

        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.item_idx.cmp(&b.item_idx))
        });

        hits
    }

    fn score_fields(
        &mut self,
        pattern: &Pattern,
        trimmed: &str,
        title: &str,
        alt_title: Option<&str>,
        genres: &[String],
    ) -> Option<(u32, Vec<u32>)> {
        self.indices_buf.clear();
        let title_haystack = Utf32Str::new(title, &mut self.buf);
        let title_score =
            match pattern.indices(title_haystack, &mut self.matcher, &mut self.indices_buf) {
                Some(score) if score > 0 => score,
                _ => 0,
            };

        let alt_score = alt_title.map_or(0, |alt| {
            let alt_haystack = Utf32Str::new(alt, &mut self.buf);
            pattern.score(alt_haystack, &mut self.matcher).unwrap_or(0)
        });

        let mut genre_score = 0u32;
        for genre in genres {
            let genre_haystack = Utf32Str::new(genre, &mut self.buf);
            if let Some(score) = pattern.score(genre_haystack, &mut self.matcher) {
                genre_score = genre_score.max(score);
            }
        }
        if genre_score == 0 && genres.len() > 1 && pattern.atoms.len() > 1 {
            self.genre_buf.clear();
            for (idx, genre) in genres.iter().enumerate() {
                if idx > 0 {
                    self.genre_buf.push(' ');
                }
                self.genre_buf.push_str(genre);
            }
            let joined_haystack = Utf32Str::new(&self.genre_buf, &mut self.buf);
            if let Some(score) = pattern.score(joined_haystack, &mut self.matcher) {
                genre_score = score;
            }
        }

        let weighted_title = if title_score > 0 {
            let exact_bonus = if equals_ignore_case(title, trimmed) {
                EXACT_TITLE_MATCH_BONUS
            } else if contains_ignore_case(title, trimmed) {
                SUBSTR_TITLE_MATCH_BONUS
            } else {
                0
            };
            title_score
                .saturating_mul(TITLE_WEIGHT)
                .saturating_add(exact_bonus)
        } else {
            0
        };

        let weighted_alt = if alt_score > 0 {
            let exact_bonus = alt_title.map_or(0, |alt| {
                if equals_ignore_case(alt, trimmed) {
                    EXACT_ALT_MATCH_BONUS
                } else if contains_ignore_case(alt, trimmed) {
                    SUBSTR_ALT_MATCH_BONUS
                } else {
                    0
                }
            });
            alt_score
                .saturating_mul(ALT_TITLE_WEIGHT)
                .saturating_add(exact_bonus)
        } else {
            0
        };

        let weighted_genre = genre_score.saturating_mul(GENRE_WEIGHT);

        let base_score = weighted_title.max(weighted_alt).max(weighted_genre);
        if base_score == 0 {
            return None;
        }

        let matched_fields =
            u32::from(title_score > 0) + u32::from(alt_score > 0) + u32::from(genre_score > 0);
        let multi_field_bonus = matched_fields
            .saturating_sub(1)
            .saturating_mul(MULTI_FIELD_BONUS);
        let score = base_score.saturating_add(multi_field_bonus);

        let title_indices = if title_score > 0 {
            self.indices_buf.sort_unstable();
            self.indices_buf.dedup();
            self.indices_buf.clone()
        } else {
            Vec::new()
        };

        Some((score, title_indices))
    }
}

fn equals_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        return haystack
            .as_bytes()
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()));
    }
    for (byte_idx, _) in haystack.char_indices() {
        let mut hay_lower = haystack[byte_idx..].chars().flat_map(char::to_lowercase);
        let mut needle_lower = needle.chars().flat_map(char::to_lowercase);
        let matched = loop {
            match needle_lower.next() {
                None => break true,
                Some(nc) => match hay_lower.next() {
                    Some(hc) if hc == nc => {}
                    _ => break false,
                },
            }
        };
        if matched {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::num::NonZeroU32;

    use crate::domain::{AnimeItem, EntryId, LibraryEntry, MediaId};

    use super::*;

    fn make_item(
        id: u32,
        status: LibraryStatus,
        title: &str,
        alt_title: Option<&str>,
        genres: &[&str],
    ) -> AnimeItem {
        AnimeItem::new(
            MediaId(NonZeroU32::new(id).unwrap()),
            title.to_owned(),
            alt_title.map(str::to_owned),
            Some(12),
            "FINISHED".to_owned(),
            Some(85),
            genres.iter().map(|s| (*s).to_owned()).collect(),
            "Sample description".to_owned(),
            None,
            None,
            LibraryEntry {
                id: NonZeroU32::new(id + 1000).map(EntryId),
                status,
                progress: 1,
                score: None,
            },
        )
    }

    fn sample_library() -> LibraryCollection {
        let mut map: HashMap<LibraryStatus, Vec<AnimeItem>> = HashMap::new();
        map.insert(
            LibraryStatus::Watching,
            vec![
                make_item(
                    1,
                    LibraryStatus::Watching,
                    "Frieren: Beyond Journey's End",
                    Some("Sousou no Frieren"),
                    &["Adventure", "Drama", "Fantasy"],
                ),
                make_item(
                    2,
                    LibraryStatus::Watching,
                    "Dandadan",
                    None,
                    &["Action", "Comedy", "Sci-Fi"],
                ),
                make_item(
                    3,
                    LibraryStatus::Watching,
                    "Delicious in Dungeon",
                    Some("Dungeon Meshi"),
                    &["Adventure", "Comedy", "Fantasy"],
                ),
            ],
        );
        map.insert(
            LibraryStatus::Completed,
            vec![
                make_item(
                    4,
                    LibraryStatus::Completed,
                    "Steins;Gate",
                    None,
                    &["Drama", "Sci-Fi", "Thriller"],
                ),
                make_item(
                    5,
                    LibraryStatus::Completed,
                    "Bocchi the Rock!",
                    None,
                    &["Comedy", "Music"],
                ),
            ],
        );
        LibraryCollection::from_lists(map)
    }

    #[test]
    fn empty_and_whitespace_queries_return_empty_vec() {
        let lib = sample_library();
        let mut engine = FuzzySearchEngine::default();

        assert!(
            engine
                .filter_and_rank(&lib, &LibraryStatus::ALL, "")
                .is_empty()
        );
        assert!(
            engine
                .filter_and_rank(&lib, &LibraryStatus::ALL, "   \t\n")
                .is_empty()
        );
        assert!(
            engine
                .filter_and_rank(&lib, &LibraryStatus::ALL, "^")
                .is_empty()
        );
    }

    #[test]
    fn subsequence_fuzzy_and_multi_word_patterns_match_with_sorted_deduped_indices() {
        let lib = sample_library();
        let mut engine = FuzzySearchEngine::new();

        // Subsequence fuzzy match: "frrn" -> "Frieren: Beyond Journey's End"
        let hits = engine.filter_and_rank(&lib, &[LibraryStatus::Watching], "frrn");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].status, LibraryStatus::Watching);
        assert_eq!(hits[0].item_idx, 0);
        assert!(!hits[0].title_indices.is_empty());
        assert!(hits[0].title_indices.windows(2).all(|w| w[0] < w[1]));

        // Multi-word out-of-order / overlapping pattern: "end frieren frie"
        let multi = engine.filter_and_rank(&lib, &[LibraryStatus::Watching], "end frieren frie");
        assert_eq!(multi.len(), 1);
        assert_eq!(multi[0].item_idx, 0);
        // Indices must be strictly sorted and deduplicated despite overlapping atoms.
        assert!(multi[0].title_indices.windows(2).all(|w| w[0] < w[1]));
        let chars: Vec<char> = lib.items_for(LibraryStatus::Watching)[0]
            .title
            .chars()
            .collect();
        let highlighted: String = multi[0]
            .title_indices
            .iter()
            .map(|&idx| chars[idx as usize])
            .collect();
        assert_eq!(highlighted, "FrierenEnd");
    }

    #[test]
    fn alt_title_and_genre_matching_respect_edge_cases() {
        let lib = sample_library();
        let mut engine = FuzzySearchEngine::new();

        // "sousou" matches only Frieren via alt_title (so title_indices is empty).
        let sousou = engine.filter_and_rank(&lib, &LibraryStatus::ALL, "sousou");
        assert_eq!(sousou.len(), 1);
        assert_eq!(sousou[0].status, LibraryStatus::Watching);
        assert_eq!(sousou[0].item_idx, 0);
        assert!(sousou[0].title_indices.is_empty());

        // "meshi" matches only Delicious in Dungeon via alt_title, NOT Frieren or Dandadan.
        let meshi = engine.filter_and_rank(&lib, &LibraryStatus::ALL, "meshi");
        assert_eq!(meshi.len(), 1);
        assert_eq!(meshi[0].status, LibraryStatus::Watching);
        assert_eq!(meshi[0].item_idx, 2);
        assert!(meshi[0].title_indices.is_empty());

        // "sci-fi" matches Dandadan and Steins;Gate via genres.
        let scifi = engine.filter_and_rank(&lib, &LibraryStatus::ALL, "sci-fi");
        assert_eq!(scifi.len(), 2);
        let ids: Vec<u32> = scifi
            .iter()
            .map(|h| lib.items_for(h.status)[h.item_idx].id.get())
            .collect();
        assert!(ids.contains(&2));
        assert!(ids.contains(&4));

        // Multi-word genre query across genres: "adventure drama" -> Frieren.
        let multi_genre = engine.filter_and_rank(&lib, &LibraryStatus::ALL, "adventure drama");
        assert_eq!(multi_genre.len(), 1);
        assert_eq!(multi_genre[0].item_idx, 0);
    }

    #[test]
    fn non_matching_queries_are_rejected() {
        let lib = sample_library();
        let mut engine = FuzzySearchEngine::new();

        assert!(
            engine
                .filter_and_rank(&lib, &LibraryStatus::ALL, "zzzzz")
                .is_empty()
        );
        assert!(
            engine
                .filter_and_rank(&lib, &LibraryStatus::ALL, "naruto")
                .is_empty()
        );
        assert!(
            engine
                .filter_and_rank(&lib, &[LibraryStatus::Completed], "frieren")
                .is_empty()
        );
    }

    #[test]
    fn ranking_orders_title_over_alt_title_over_genre_and_exact_over_loose() {
        let mut map: HashMap<LibraryStatus, Vec<AnimeItem>> = HashMap::new();
        map.insert(
            LibraryStatus::Watching,
            vec![
                make_item(1, LibraryStatus::Watching, "Show Alpha", None, &["Music"]),
                make_item(
                    2,
                    LibraryStatus::Watching,
                    "Show Beta",
                    Some("Music Academy"),
                    &["Drama"],
                ),
                make_item(
                    3,
                    LibraryStatus::Watching,
                    "Music Girls",
                    None,
                    &["Slice of Life"],
                ),
                make_item(4, LibraryStatus::Watching, "Music", None, &["Drama"]),
            ],
        );
        let lib = LibraryCollection::from_lists(map);
        let mut engine = FuzzySearchEngine::new();

        let hits = engine.filter_and_rank(&lib, &[LibraryStatus::Watching], "music");
        let ranked_ids: Vec<u32> = hits
            .iter()
            .map(|h| lib.items_for(h.status)[h.item_idx].id.get())
            .collect();

        // Exact full title (4) > Title substring (3) > Alt-title (2) > Genre-only (1)
        assert_eq!(ranked_ids, vec![4, 3, 2, 1]);
        assert!(hits[0].score > hits[1].score);
        assert!(hits[1].score > hits[2].score);
        assert!(hits[2].score > hits[3].score);

        // Exact substring in title outranks a loose subsequence match across the title.
        let mut loose_map: HashMap<LibraryStatus, Vec<AnimeItem>> = HashMap::new();
        loose_map.insert(
            LibraryStatus::Watching,
            vec![
                make_item(
                    10,
                    LibraryStatus::Watching,
                    "Mighty Ultimate Super Idol Club",
                    None,
                    &[],
                ),
                make_item(11, LibraryStatus::Watching, "Club of Music", None, &[]),
            ],
        );
        let loose_lib = LibraryCollection::from_lists(loose_map);
        let loose_hits = engine.filter_and_rank(&loose_lib, &[LibraryStatus::Watching], "music");
        assert_eq!(loose_hits.len(), 2);
        assert_eq!(
            loose_lib.items_for(loose_hits[0].status)[loose_hits[0].item_idx]
                .id
                .get(),
            11
        );
    }

    #[test]
    fn unicode_and_cjk_title_indices_use_char_offsets_not_utf8_byte_offsets() {
        let mut map: HashMap<LibraryStatus, Vec<AnimeItem>> = HashMap::new();
        map.insert(
            LibraryStatus::Watching,
            vec![
                make_item(
                    1,
                    LibraryStatus::Watching,
                    "Café Terrace",
                    None,
                    &["Romance"],
                ),
                make_item(
                    2,
                    LibraryStatus::Watching,
                    "葬送のフリーレン",
                    Some("Frieren"),
                    &["Fantasy"],
                ),
            ],
        );
        let lib = LibraryCollection::from_lists(map);
        let mut engine = FuzzySearchEngine::new();

        // "terrace" starts at char index 5 ('T'), whereas UTF-8 byte offset is 6 ('é' is 2 bytes).
        let cafe_hits = engine.filter_and_rank(&lib, &[LibraryStatus::Watching], "terrace");
        assert_eq!(cafe_hits.len(), 1);
        assert_eq!(cafe_hits[0].title_indices, vec![5, 6, 7, 8, 9, 10, 11]);
        let cafe_chars: Vec<char> = lib.items_for(LibraryStatus::Watching)[0]
            .title
            .chars()
            .collect();
        let cafe_matched: String = cafe_hits[0]
            .title_indices
            .iter()
            .map(|&i| cafe_chars[i as usize])
            .collect();
        assert_eq!(cafe_matched, "Terrace");

        // Normalized ASCII query "cafe" matches "Café" via Normalization::Smart.
        let norm_hits = engine.filter_and_rank(&lib, &[LibraryStatus::Watching], "cafe");
        assert_eq!(norm_hits.len(), 1);
        assert_eq!(norm_hits[0].title_indices, vec![0, 1, 2, 3]);

        // CJK query "フリーレン" starts at char index 3 (byte offset 9).
        let cjk_hits = engine.filter_and_rank(&lib, &[LibraryStatus::Watching], "フリーレン");
        assert_eq!(cjk_hits.len(), 1);
        assert_eq!(cjk_hits[0].title_indices, vec![3, 4, 5, 6, 7]);
        let cjk_chars: Vec<char> = lib.items_for(LibraryStatus::Watching)[1]
            .title
            .chars()
            .collect();
        let cjk_matched: String = cjk_hits[0]
            .title_indices
            .iter()
            .map(|&i| cjk_chars[i as usize])
            .collect();
        assert_eq!(cjk_matched, "フリーレン");
    }
}

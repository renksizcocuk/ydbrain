//! Search ranking shared by every search in the program: the window's note search and the agents' query rank with
//! the same tokens and the same field-weighted BM25. Pure and deterministic: no clock, no file access, a fixed
//! summation order; callers break ties explicitly.

use std::collections::HashMap;

use crate::notes::fold;

/// Words left out of search tokens.
const STOP_WORDS: [&str; 16] = [
    "ve", "ile", "bir", "bu", "icin", "de", "da", "mi", "mu", "ne", "the", "of", "to", "in", "ki",
    "ya",
];
/// Shortest token.
const MIN_TOKEN: usize = 2;
/// BM25 saturation and length normalisation.
const K1_PLUS_ONE: f64 = 2.2;
const K1: f64 = 1.2;
const B_FLOOR: f64 = 0.25;
const B: f64 = 0.75;
/// Share of the score kept when only some tokens match, and the bonuses for the whole phrase.
const PARTIAL_FLOOR: f64 = 0.4;
const PARTIAL_SHARE: f64 = 0.6;
const PHRASE_IN_TITLE: f64 = 8.0;
const PHRASE_IN_TEXT: f64 = 3.0;
/// Multipliers by item type.
const DECISION_WEIGHT: f64 = 1.24;
const LESSON_WEIGHT: f64 = 1.22;
const FACT_WEIGHT: f64 = 1.18;
const HANDOFF_WEIGHT: f64 = 1.16;
const TASK_WEIGHT: f64 = 1.10;
const NOTE_WEIGHT: f64 = 1.02;
/// Multipliers from feedback.
const REVIEW_CORRECT: f64 = 1.15;
const REVIEW_WRONG: f64 = 0.65;
const REVIEW_STALE: f64 = 0.80;
/// Freshness: the share of the score always kept, the share that fades, and the lowest decay counted.
const FRESHNESS_KEPT: f64 = 0.75;
const FRESHNESS_SHARE: f64 = 0.25;
const FRESHNESS_FLOOR: f64 = 0.12;
/// Freshness half-lives in days.
const WORKING_HALF_LIFE_DAYS: f64 = 14.0;
const SETTLED_HALF_LIFE_DAYS: f64 = 42.0;
/// Graph lift: how many best matches pass a share of their score to linked matches, and the share.
pub const GRAPH_SEEDS: usize = 5;
pub const GRAPH_SHARE: f64 = 0.28;

/// Weights of the naming fields; the body always weighs 1 and is length-normalised.
#[derive(Debug, Clone, Copy)]
pub struct Weights {
    /// Title (a note's name, a record's id, title, subject and key).
    pub title: f64,
    /// Path inside the vault.
    pub path: f64,
    /// Tags.
    pub tags: f64,
    /// Headings.
    pub headings: f64,
}

/// The weights every search uses.
pub const WEIGHTS: Weights = Weights {
    title: 5.0,
    path: 2.0,
    tags: 3.0,
    headings: 3.0,
};

/// Search tokens: folded ASCII letter and digit runs of at least two characters, stop words left out.
pub fn tokens(s: &str) -> Vec<String> {
    fold(s)
        .split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit())
        .filter(|t| t.len() >= MIN_TOKEN && !STOP_WORDS.contains(t))
        .map(str::to_string)
        .collect()
}

/// The distinct tokens of a query, in their first order.
pub fn query_tokens(query: &str) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    for t in tokens(query) {
        if !wanted.contains(&t) {
            wanted.push(t);
        }
    }
    wanted
}

fn counts(list: &[String]) -> HashMap<String, f64> {
    let mut m = HashMap::new();
    for t in list {
        *m.entry(t.clone()).or_insert(0.0) += 1.0;
    }
    m
}

/// Term counts of an item's fields, and its body length in tokens.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Terms {
    title: HashMap<String, f64>,
    path: HashMap<String, f64>,
    tags: HashMap<String, f64>,
    headings: HashMap<String, f64>,
    body: HashMap<String, f64>,
    length: f64,
}

/// The texts of an item's fields, as they are searched.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fields<'a> {
    /// Title text.
    pub title: &'a str,
    /// Path text.
    pub path: &'a str,
    /// Tags, joined.
    pub tags: &'a str,
    /// Headings, joined.
    pub headings: &'a str,
    /// Body text.
    pub body: &'a str,
}

impl Terms {
    /// Counts the tokens of each field.
    #[must_use]
    pub fn of(f: &Fields<'_>) -> Self {
        let body = tokens(f.body);
        #[expect(clippy::cast_precision_loss, reason = "token counts are small")]
        let length = if body.is_empty() {
            1.0
        } else {
            body.len() as f64
        };
        Self {
            title: counts(&tokens(f.title)),
            path: counts(&tokens(f.path)),
            tags: counts(&tokens(f.tags)),
            headings: counts(&tokens(f.headings)),
            body: counts(&body),
            length,
        }
    }

    /// Body length in tokens (at least 1).
    #[must_use]
    pub const fn length(&self) -> f64 {
        self.length
    }

    /// Every distinct token of every field, sorted.
    #[must_use]
    pub fn all_tokens(&self) -> Vec<String> {
        let mut all: Vec<String> = [
            &self.title,
            &self.path,
            &self.tags,
            &self.headings,
            &self.body,
        ]
        .iter()
        .flat_map(|m| m.keys().cloned())
        .collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Whether any field holds the token.
    #[must_use]
    pub fn has(&self, t: &str) -> bool {
        [
            &self.title,
            &self.path,
            &self.tags,
            &self.headings,
            &self.body,
        ]
        .iter()
        .any(|m| m.contains_key(t))
    }
}

/// Statistics of the items a query ranks: how many, their mean body length and each token's document frequency.
#[derive(Debug, Clone)]
pub struct Corpus {
    total: f64,
    mean_length: f64,
    df: HashMap<String, f64>,
}

impl Corpus {
    /// Statistics over `items` for the query tokens `wanted`.
    #[expect(clippy::cast_precision_loss, reason = "counts are small")]
    pub fn of<'a>(items: impl Iterator<Item = &'a Terms> + Clone, wanted: &[String]) -> Self {
        let count = items.clone().count();
        let total = if count == 0 { 1.0 } else { count as f64 };
        let mean = items.clone().map(Terms::length).sum::<f64>() / total;
        let df = wanted
            .iter()
            .map(|t| (t.clone(), items.clone().filter(|x| x.has(t)).count() as f64))
            .collect();
        Self {
            total,
            mean_length: if mean > 0.0 { mean } else { 1.0 },
            df,
        }
    }

    /// Statistics from counts kept elsewhere (an index): the number of items, the sum of their body lengths and
    /// each query token's document frequency. Equal to `of` over the same items, as lengths are whole numbers.
    #[expect(clippy::cast_precision_loss, reason = "counts are small")]
    #[must_use]
    pub fn from_counts(count: usize, length_sum: f64, df: HashMap<String, f64>) -> Self {
        let total = if count == 0 { 1.0 } else { count as f64 };
        let mean = length_sum / total;
        Self {
            total,
            mean_length: if mean > 0.0 { mean } else { 1.0 },
            df,
        }
    }
}

/// A ranked match: its score and how many query tokens it holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Score {
    /// The score (0 when nothing matched).
    pub value: f64,
    /// Query tokens found.
    pub matched: usize,
}

/// Field-weighted BM25 of one item, scaled down when only some tokens match.
#[expect(clippy::cast_precision_loss, reason = "counts are small")]
pub fn bm25(t: &Terms, wanted: &[String], corpus: &Corpus, w: &Weights) -> Score {
    let mut sum = 0.0;
    let mut matched = 0;
    for token in wanted {
        let get = |m: &HashMap<String, f64>| m.get(token).copied().unwrap_or(0.0);
        let field = w.title * get(&t.title)
            + w.path * get(&t.path)
            + w.tags * get(&t.tags)
            + w.headings * get(&t.headings);
        let g = get(&t.body);
        let body = if g > 0.0 {
            (g * K1_PLUS_ONE) / (g + K1 * (B_FLOOR + B * t.length / corpus.mean_length))
        } else {
            0.0
        };
        if field + body <= 0.0 {
            continue;
        }
        matched += 1;
        let d = corpus.df.get(token).copied().unwrap_or(0.0);
        let idf = (1.0 + (corpus.total - d + 0.5) / (d + 0.5)).ln();
        let field_saturated = if field > 0.0 {
            (field * K1_PLUS_ONE) / (field + K1)
        } else {
            0.0
        };
        sum += idf * (field_saturated + body);
    }
    if matched == 0 {
        return Score {
            value: 0.0,
            matched: 0,
        };
    }
    sum *= PARTIAL_FLOOR + PARTIAL_SHARE * (matched as f64 / wanted.len() as f64);
    Score {
        value: sum,
        matched,
    }
}

/// Bonus for the whole phrase of a query of several tokens: more in the title than in the text.
#[must_use]
pub fn phrase_bonus(title_folded: &str, text_folded: &str, phrase: &str, wanted: usize) -> f64 {
    if wanted < 2 {
        0.0
    } else if title_folded.contains(phrase) {
        PHRASE_IN_TITLE
    } else if text_folded.contains(phrase) {
        PHRASE_IN_TEXT
    } else {
        0.0
    }
}

/// Multiplier by item type: settled knowledge (decisions, lessons, facts) before working notes.
#[must_use]
pub fn type_weight(item_type: &str) -> f64 {
    match item_type {
        "decision" => DECISION_WEIGHT,
        "lesson" => LESSON_WEIGHT,
        "fact" => FACT_WEIGHT,
        "handoff" => HANDOFF_WEIGHT,
        "task" => TASK_WEIGHT,
        "note" => NOTE_WEIGHT,
        _ => 1.0,
    }
}

/// Multiplier from the owner's or an agent's feedback on a record: confirmed ones rise, wrong and stale ones sink.
#[must_use]
pub fn review_weight(review: Option<&str>) -> f64 {
    match review {
        Some("correct") => REVIEW_CORRECT,
        Some("wrong") => REVIEW_WRONG,
        Some("stale") => REVIEW_STALE,
        _ => 1.0,
    }
}

/// Multiplier for age: a quarter of the score fades as the item ages, halving every `half_life_days`; a negative age
/// (a date ahead of the clock) counts as new.
#[must_use]
pub fn freshness_weight(age_days: f64, half_life_days: f64) -> f64 {
    let decay = (-age_days.max(0.0) / half_life_days)
        .exp()
        .clamp(FRESHNESS_FLOOR, 1.0);
    FRESHNESS_KEPT + FRESHNESS_SHARE * decay
}

/// Half-life of an item's freshness: working records (handoffs, tasks) age faster than settled knowledge.
#[must_use]
pub fn half_life_days(item_type: &str) -> f64 {
    if matches!(item_type, "handoff" | "task") {
        WORKING_HALF_LIFE_DAYS
    } else {
        SETTLED_HALF_LIFE_DAYS
    }
}

/// Lifts the items linked to the best matches: each of the first `GRAPH_SEEDS` scores (in order) passes
/// `GRAPH_SHARE` of itself to the other matches it links to or is linked from; an item keeps the largest lift.
/// `scores` and `links` are indexed alike; `links[i]` lists the indices item `i` is linked with.
#[must_use]
pub fn graph_lift(scores: &[f64], links: &[Vec<usize>]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]).then(a.cmp(b)));
    let mut lift = vec![0.0; scores.len()];
    for &seed in order.iter().take(GRAPH_SEEDS) {
        for &other in links.get(seed).into_iter().flatten() {
            if other != seed && other < lift.len() {
                lift[other] = f64::max(lift[other], scores[seed] * GRAPH_SHARE);
            }
        }
    }
    lift
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_order_settled_confirmed_and_fresh_items_first() {
        assert!(type_weight("decision") > type_weight("note"));
        assert!(
            review_weight(Some("correct")) > 1.0
                && review_weight(Some("wrong")) < review_weight(Some("stale"))
        );
        let half = half_life_days("decision");
        assert!(freshness_weight(0.0, half) > freshness_weight(half, half));
        assert!((freshness_weight(-3.0, half) - 1.0).abs() < f64::EPSILON);
        assert!(freshness_weight(10_000.0, half) >= FRESHNESS_KEPT);
    }

    #[test]
    fn the_best_matches_lift_what_they_link_to() {
        let lift = graph_lift(&[10.0, 1.0, 2.0], &[vec![1], vec![0], vec![]]);
        assert!(
            (lift[1] - 10.0 * GRAPH_SHARE).abs() < 1e-9,
            "linked to the best match"
        );
        assert!(lift[2].abs() < f64::EPSILON, "linked to nothing");
    }

    fn terms(title: &str, body: &str) -> Terms {
        Terms::of(&Fields {
            title,
            body,
            ..Fields::default()
        })
    }

    #[test]
    fn a_word_in_the_title_outranks_the_same_word_in_the_body() {
        let wanted = query_tokens("lantern");
        let items = [
            terms("Lantern light", "warm"),
            terms("Colour grade", "the lantern is warm"),
        ];
        let corpus = Corpus::of(items.iter(), &wanted);
        let named = bm25(&items[0], &wanted, &corpus, &WEIGHTS);
        let mentioned = bm25(&items[1], &wanted, &corpus, &WEIGHTS);
        assert!(named.value > mentioned.value);
        assert_eq!((named.matched, mentioned.matched), (1, 1));
    }

    #[test]
    fn tokens_fold_turkish_and_drop_stop_words() {
        assert_eq!(query_tokens("Işık ve GÖLGE ışık"), ["isik", "golge"]);
    }
}

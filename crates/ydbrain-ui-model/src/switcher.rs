//! The quick switcher's ranking: an exact name first, then a name that starts with the query, contains it, a path
//! that contains it, and last a name holding the query's letters in order; shorter paths win ties.

use unicode_normalization::UnicodeNormalization;

/// Most results shown.
pub const MAX_RESULTS: usize = 60;

/// Scores by kind of match.
const EXACT: f64 = 100.0;
const PREFIX: f64 = 80.0;
const INSIDE_NAME: f64 = 60.0;
const INSIDE_PATH: f64 = 40.0;
const IN_ORDER: f64 = 20.0;
/// Every result scores this with an empty query.
const ANY: f64 = 1.0;
/// Weight of path length in ties (per UTF-16 unit).
const LENGTH_WEIGHT: f64 = 1000.0;

/// Folding for matching: lower case, dotted and dotless i as `i`, accents removed.
#[must_use]
pub fn fold(s: &str) -> String {
    s.to_lowercase()
        .replace('ı', "i")
        .replace("i\u{307}", "i")
        .nfd()
        .filter(|c| !('\u{300}'..='\u{36F}').contains(c))
        .collect()
}

/// A note the switcher can offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Name without `.md`.
    pub name: String,
    /// Vault-relative path.
    pub rel: String,
}

fn in_order(name: &str, query: &str) -> bool {
    let mut wanted = query.chars().peekable();
    for c in name.chars() {
        if wanted.peek() == Some(&c) {
            wanted.next();
        }
    }
    wanted.peek().is_none()
}

fn score(query: &str, c: &Candidate) -> f64 {
    let name = fold(&c.name);
    let rel = fold(&c.rel);
    let base = if query.is_empty() {
        ANY
    } else if name == query {
        EXACT
    } else if name.starts_with(query) {
        PREFIX
    } else if name.contains(query) {
        INSIDE_NAME
    } else if rel.contains(query) {
        INSIDE_PATH
    } else if in_order(&name, query) {
        IN_ORDER
    } else {
        return 0.0;
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "path lengths are far below 2^52"
    )]
    let length = c.rel.encode_utf16().count() as f64;
    base - length / LENGTH_WEIGHT
}

/// Indexes of the matching candidates, best first, at most [`MAX_RESULTS`].
#[must_use]
pub fn rank(query: &str, candidates: &[Candidate]) -> Vec<usize> {
    let q = fold(query);
    let mut scored: Vec<(f64, usize)> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (score(&q, c), i))
        .filter(|(s, _)| *s > 0.0)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, i)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(list: &[(&str, &str)]) -> Vec<Candidate> {
        list.iter()
            .map(|(n, r)| Candidate {
                name: (*n).into(),
                rel: (*r).into(),
            })
            .collect()
    }

    #[test]
    fn ranks_exact_prefix_inside_path_and_letters() {
        let c = notes(&[
            ("Wikilink Örneği", "Genel/Wikilink Örneği.md"),
            ("Link", "Link.md"),
            ("Ana", "Linkler/Ana.md"),
            ("Liste İnce", "Liste İnce.md"),
            ("Başka", "Başka.md"),
        ]);
        assert_eq!(rank("link", &c), [1, 0, 2]);
        assert_eq!(rank("lnk", &c), [1, 0], "letters in order");
        assert_eq!(rank("wikilink", &c), [0]);
        assert_eq!(rank("ornegi", &c), [0], "accents fold");
        assert_eq!(rank("ince", &c), [3], "dotted capital I folds");
        assert_eq!(rank("", &c).len(), 5);
    }
}

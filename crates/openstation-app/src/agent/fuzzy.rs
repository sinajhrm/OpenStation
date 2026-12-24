//! Names like a word: what `find` lists, and what an AI client is offered
//! when it names something that does not exist ("table" → `Table_1`).
//!
//! A score from 0 to 1 per name: 1 for the same letters and digits (case
//! and punctuation ignored), high when one contains the other, then the
//! better of the shared words (`conveyor belt` ↔ `ConveyorBelt_2`) and the edit
//! distance. Names under [`MIN_SCORE`] are left out.

use crate::state::AppState;
use station_model::scene::ObjectKind;

/// The lowest score listed.
pub const MIN_SCORE: f64 = 0.45;

/// A thing whose name is like the word.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// What it is: `part`, `fixture`, `work object`, `target`, `path`,
    /// `routine`, `module`.
    pub kind: &'static str,
    /// Its name.
    pub name: String,
    /// How alike, 0–1.
    pub score: f64,
}

/// Letters and digits, lower case.
fn plain(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The words of a name: split at anything not a letter or digit, at
/// lower-to-upper case changes and between letters and digits.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev = None;
            continue;
        }
        if let Some(p) = prev {
            let split = (p.is_ascii_lowercase() && c.is_ascii_uppercase())
                || (p.is_ascii_digit() != c.is_ascii_digit());
            if split && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        }
        cur.push(c.to_ascii_lowercase());
        prev = Some(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Edits from one word to the other: insertions, deletions, changes and
/// swaps of two neighbouring letters (optimal string alignment).
pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let w = b.len() + 1;
    let mut d = vec![0usize; (a.len() + 1) * w];
    for i in 0..=a.len() {
        d[i * w] = i;
    }
    for (j, cell) in d.iter_mut().enumerate().take(w) {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[(i - 1) * w + j] + 1)
                .min(d[i * w + j - 1] + 1)
                .min(d[(i - 1) * w + j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[(i - 2) * w + j - 2] + 1);
            }
            d[i * w + j] = v;
        }
    }
    d[a.len() * w + b.len()]
}
/// How alike a word and a name are, 0–1.
#[must_use]
pub fn score(query: &str, name: &str) -> f64 {
    let (q, n) = (plain(query), plain(name));
    if q.is_empty() || n.is_empty() {
        return 0.0;
    }
    if q == n {
        return 1.0;
    }
    let (short, long) = if q.len() <= n.len() {
        (&q, &n)
    } else {
        (&n, &q)
    };
    let mut best: f64 = 0.0;
    if short.len() >= 3 && long.contains(short.as_str()) {
        best = 0.8 + 0.15 * (short.len() as f64 / long.len() as f64);
    }
    let (qw, nw) = (words(query), words(name));
    if !qw.is_empty() && !nw.is_empty() {
        let shared = qw
            .iter()
            .filter(|w| {
                nw.iter()
                    .any(|x| x == *w || (w.len() >= 4 && x.starts_with(w.as_str())))
            })
            .count();
        let union = qw.len() + nw.len() - shared;
        best = best.max(
            0.75 * shared as f64 / union.max(1) as f64 + 0.15 * f64::from(u8::from(shared > 0)),
        );
    }
    let d = edit_distance(&q, &n) as f64;
    let sim = 1.0 - d / q.len().max(n.len()) as f64;
    best.max(0.85 * sim)
}

/// Every named thing of the station (or the opened backup), with its
/// kind (also what `@` completes in the Assistant panel).
#[must_use]
pub fn names(state: &AppState) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for o in state.station.objects() {
        let kind = match o.kind {
            ObjectKind::Part => "part",
            ObjectKind::Fixture => "fixture",
            ObjectKind::Obstacle => "obstacle",
            ObjectKind::WorkObject => "work object",
            _ => continue,
        };
        out.push((kind, o.name.clone()));
    }
    if let Some(cell) = &state.cell {
        out.extend(
            cell.build
                .frames
                .iter()
                .map(|f| ("work object", f.name.clone())),
        );
        out.extend(
            cell.build
                .targets
                .iter()
                .map(|t| ("target", t.name.clone())),
        );
        out.extend(
            cell.build
                .routines
                .iter()
                .map(|r| ("routine", r.name.clone())),
        );
        out.extend(cell.modules.iter().map(|m| ("module", m.file_name.clone())));
    } else {
        out.extend(
            state
                .station
                .targets()
                .iter()
                .map(|t| ("target", t.name.clone())),
        );
        out.extend(state.program.paths.iter().map(|p| ("path", p.name.clone())));
    }
    out
}

/// What `kind` names in [`Candidate::kind`] (`parts` takes parts,
/// fixtures, obstacles and work objects; `paths` takes routines).
fn kind_matches(filter: &str, kind: &str) -> bool {
    match filter.to_ascii_lowercase().trim_end_matches('s') {
        "" | "all" | "any" | "thing" => true,
        "part" | "object" => matches!(kind, "part" | "fixture" | "obstacle" | "work object"),
        "fixture" => kind == "fixture",
        "workobject" | "wobj" | "frame" => kind == "work object",
        "target" => kind == "target",
        "path" | "routine" => matches!(kind, "path" | "routine"),
        "module" => kind == "module",
        other => kind.replace(' ', "") == other,
    }
}

/// The things named like `query`, best first (of `kind` when given:
/// `parts`, `fixtures`, `workobjects`, `targets`, `paths`, `modules`).
#[must_use]
pub fn rank(state: &AppState, query: &str, kind: Option<&str>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = names(state)
        .into_iter()
        .filter(|(k, _)| kind.is_none_or(|f| kind_matches(f, k)))
        .map(|(k, n)| Candidate {
            kind: k,
            score: score(query, &n),
            name: n,
        })
        .filter(|c| c.score >= MIN_SCORE)
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alike_names_score_high_and_strangers_low() {
        assert!((score("Table", "table") - 1.0).abs() < 1e-12);
        assert!(score("table", "Table_1") > 0.85);
        assert!(score("conveyor belt", "ConveyorBelt_2") > 0.7);
        assert!(score("plate", "Plate") > 0.99);
        assert!(score("tabel", "Table") > 0.55, "a typo still matches");
        assert!(score("robot", "Plate") < MIN_SCORE);
        assert_eq!(words("ConveyorBelt_2top"), ["conveyor", "belt", "2", "top"]);
        let state = crate::state::AppState::demo();
        let r = rank(&state, "the table", None);
        assert_eq!(r[0].name, "Table");
        let t = rank(&state, "target 20", Some("targets"));
        assert_eq!(t[0].name, "Target_20");
        assert!(rank(&state, "table", Some("paths")).is_empty());
    }
}

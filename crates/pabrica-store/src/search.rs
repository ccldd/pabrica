//! The FTS5 search index and query escaping. Owned by stream S1.

use pabrica_core::{EntityRef, SearchHit, SearchKind, SearchQuery, Timestamp};
use rusqlite::{Connection, params_from_iter, types::Value};

use crate::sqlite::{ms, tag, to_json};
use crate::{Store, StoreError};

/// One indexed entity. Written in the same transaction as the entity itself.
pub(crate) struct Doc<'a> {
    pub kind: SearchKind,
    pub key: &'a str,
    pub target: EntityRef,
    pub title: &'a str,
    pub body: &'a str,
    pub open: bool,
}

pub(crate) fn index(c: &Connection, d: &Doc<'_>) -> Result<(), StoreError> {
    let id: i64 = c
        .prepare_cached(
            "INSERT INTO search_docs(kind, ref_key, target, open) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(kind, ref_key) DO UPDATE SET target = excluded.target, open = excluded.open
         RETURNING id",
        )?
        .query_row((tag(&d.kind)?, d.key, to_json(&d.target)?, d.open), |r| {
            r.get(0)
        })?;
    c.prepare_cached("DELETE FROM search_index WHERE rowid = ?1")?
        .execute([id])?;
    c.prepare_cached("INSERT INTO search_index(rowid, title, body) VALUES (?1, ?2, ?3)")?
        .execute((id, d.title, d.body))?;
    Ok(())
}

pub(crate) fn unindex(c: &Connection, kind: SearchKind, key: &str) -> Result<(), StoreError> {
    c.prepare_cached(
        "DELETE FROM search_index WHERE rowid IN
             (SELECT id FROM search_docs WHERE kind = ?1 AND ref_key = ?2)",
    )?
    .execute((tag(&kind)?, key))?;
    c.prepare_cached("DELETE FROM search_docs WHERE kind = ?1 AND ref_key = ?2")?
        .execute((tag(&kind)?, key))?;
    Ok(())
}

/// Palette prefixes: `>` commands, `#` PRs and work items, `@` agents, `t:` todos.
fn palette_prefix(text: &str) -> (Option<&'static [SearchKind]>, &str) {
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix('>') {
        (Some(&[SearchKind::Command]), rest)
    } else if let Some(rest) = t.strip_prefix('#') {
        (Some(&[SearchKind::Pr, SearchKind::WorkItem]), rest)
    } else if let Some(rest) = t.strip_prefix('@') {
        (Some(&[SearchKind::Agent]), rest)
    } else if let Some(rest) = t.strip_prefix("t:").or_else(|| t.strip_prefix("T:")) {
        (Some(&[SearchKind::Todo]), rest)
    } else {
        (None, t)
    }
}

/// Turns user text into an FTS5 expression that cannot fail to parse.
///
/// Every word becomes a quoted prefix term, so `merg conf` finds "merge conflict".
/// Text in double quotes is an exact phrase. Punctuation splits words, as the tokenizer does.
pub(crate) fn match_expression(text: &str) -> Option<String> {
    let mut terms = Vec::new();
    for (i, part) in text.split('"').enumerate() {
        let words: Vec<&str> = part
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty() {
            continue;
        }
        if i % 2 == 1 {
            terms.push(format!("\"{}\"", words.join(" ")));
        } else {
            terms.extend(words.iter().map(|w| format!("\"{w}\"*")));
        }
    }
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// Score = bm25 relevance (title weighted 10x body), times 1.25 for open items,
/// times up to 1.5 for things visited in the last 30 days.
const SEARCH_SQL: &str = "
    SELECT d.kind, d.target, search_index.title,
           snippet(search_index, 1, '', '', '…', 12),
           -bm25(search_index, 10.0, 1.0)
             * (1.0 + 0.25 * d.open)
             * (1.0 + 0.5 * MAX(0.0, 1.0 - (?2 - IFNULL(
                   (SELECT MAX(h.visited_at) FROM history h WHERE h.target_key = d.ref_key),
                   0)) / 2592000000.0)) AS score
    FROM search_index JOIN search_docs d ON d.id = search_index.rowid
    WHERE search_index MATCH ?1";

impl Store {
    /// Local search for the palette. Odd input never errors; it just finds nothing.
    pub fn search(&self, q: &SearchQuery, now: Timestamp) -> Result<Vec<SearchHit>, StoreError> {
        let (prefix_kinds, text) = palette_prefix(&q.text);
        let mut kinds: Vec<SearchKind> = match prefix_kinds {
            Some(p) if q.kinds.is_empty() => p.to_vec(),
            Some(p) => q.kinds.iter().copied().filter(|k| p.contains(k)).collect(),
            None => q.kinds.clone(),
        };
        // Commands live in the UI, not the index.
        kinds.retain(|k| *k != SearchKind::Command);
        if kinds.is_empty() && (prefix_kinds.is_some() || !q.kinds.is_empty()) {
            return Ok(Vec::new());
        }
        let Some(expr) = match_expression(text) else {
            return Ok(Vec::new());
        };

        let mut sql = SEARCH_SQL.to_owned();
        let mut params: Vec<Value> = vec![expr.into(), ms(now).into()];
        if !kinds.is_empty() {
            let marks = vec!["?"; kinds.len()].join(", ");
            sql.push_str(&format!(" AND d.kind IN ({marks})"));
            for k in &kinds {
                params.push(tag(k)?.into());
            }
        }
        sql.push_str(" ORDER BY score DESC LIMIT ?");
        params.push(i64::from(q.limit.max(1)).into());

        self.read(|c| {
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map(params_from_iter(params), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                ))
            })?;
            rows.map(|row| {
                let (kind, target, title, snippet, score) = row?;
                Ok(SearchHit {
                    target: serde_json::from_str(&target)?,
                    kind: serde_json::from_value(serde_json::Value::String(kind))?,
                    title,
                    snippet,
                    score: score as f32,
                })
            })
            .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_become_prefix_terms() {
        assert_eq!(
            match_expression("merg conf").as_deref(),
            Some("\"merg\"* \"conf\"*")
        );
    }

    #[test]
    fn quotes_make_a_phrase() {
        assert_eq!(
            match_expression("fix \"merge conflict\"").as_deref(),
            Some("\"fix\"* \"merge conflict\"")
        );
    }

    #[test]
    fn punctuation_never_reaches_fts() {
        assert_eq!(match_expression("\""), None);
        assert_eq!(match_expression("* ( ) : ^ -"), None);
        assert_eq!(
            match_expression("a*b NEAR(c)").as_deref(),
            Some("\"a\"* \"b\"* \"NEAR\"* \"c\"*")
        );
    }

    #[test]
    fn prefixes_pick_kinds() {
        assert_eq!(palette_prefix("@dev").0, Some(&[SearchKind::Agent][..]));
        assert_eq!(palette_prefix("t: milk").1, " milk");
        assert_eq!(palette_prefix("#482").1, "482");
        assert_eq!(palette_prefix("plain").0, None);
    }
}

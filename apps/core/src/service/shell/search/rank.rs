use super::{Index, Job, Request, Scope};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

struct Query<'a> {
    raw: &'a str,
    terms: Vec<&'a str>,
}
impl<'a> Query<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            raw,
            terms: raw.split_whitespace().collect(),
        }
    }
    fn literal(&self, text: &str) -> Option<(usize, usize)> {
        if text == self.raw {
            return Some((1000, 0));
        }
        if let Some(pos) = text.find(self.raw) {
            let score = if pos == 0 {
                900
            } else if !text[..pos].ends_with(char::is_alphanumeric) {
                820
            } else {
                760
            };
            return Some((score - pos.min(60), pos));
        }
        if self.terms.len() > 1 && self.terms.iter().all(|term| text.contains(term)) {
            return Some((620, text.find(self.terms[0])?));
        }
        None
    }
    fn name(&self, value: &str) -> Option<usize> {
        let text = value.to_lowercase();
        if let Some((score, _)) = self.literal(&text) {
            return Some(score);
        }
        // Ordered subsequence, with bonuses for word boundaries and compact runs.
        let mut rest = text.as_str();
        let mut gaps = 0;
        let mut bonus = 0;
        for ch in self.raw.chars().filter(|c| !c.is_whitespace()) {
            let pos = rest.find(ch)?;
            if pos == 0 || !rest[..pos].ends_with(char::is_alphanumeric) {
                bonus += 8;
            }
            gaps += pos;
            rest = &rest[pos + ch.len_utf8()..];
        }
        Some(400 + bonus.min(100) - gaps.min(300))
    }
    // FTS5 detail=none indexes individual trigrams. Verify exact terms against
    // the original lines after narrowing candidates; punctuation is literal.
    fn grams(&self) -> String {
        self.terms
            .iter()
            .flat_map(|term| {
                let mut ends = term.char_indices().map(|(i, _)| i).collect::<Vec<_>>();
                ends.push(term.len());
                ends.windows(4)
                    .map(|w| format!("\"{}\"", term[w[0]..w[3]].replace('"', "\"\"")))
                    .collect::<Vec<_>>()
            })
            .take(24)
            .collect::<Vec<_>>()
            .join(" AND ")
    }
}

fn excerpt(line: &str, lower: &str, pos: usize) -> String {
    let start = lower[..pos].chars().count().saturating_sub(32);
    line.chars()
        .skip(start)
        .take(180)
        .collect::<String>()
        .trim()
        .to_string()
}

fn bodies(
    db: &Index,
    q: &Query,
    job: &Job,
    mut hit: impl FnMut(&str, usize, usize, &str, &str, usize),
) -> Result<()> {
    let grams = q.grams();
    let mut stmt = db.conn.prepare(if grams.is_empty() {
        "SELECT key,body FROM docs"
    } else {
        "SELECT key,body FROM docs WHERE id IN (SELECT rowid FROM grams WHERE grams MATCH ?)"
    })?;
    let mut rows = if grams.is_empty() {
        stmt.query([])?
    } else {
        stmt.query([grams])?
    };
    // One- and two-character Chinese queries have no trigram. Avoid
    // allocating lowercase strings per line in unrelated documents.
    let invariant = q.terms.iter().find(|t| {
        t.chars()
            .all(|c| !c.is_alphabetic() || ('\u{3400}'..='\u{9fff}').contains(&c))
    });
    while let Some(row) = rows.next()? {
        job.check()?;
        let key = row.get_ref(0)?.as_str()?;
        let body = row.get_ref(1)?.as_str()?;
        if invariant.is_some_and(|term| !body.contains(*term)) {
            continue;
        }
        for (i, line) in body.lines().enumerate() {
            if i % 256 == 0 {
                job.check()?;
            }
            if invariant.is_some_and(|term| !line.contains(*term)) {
                continue;
            }
            let lower = line.to_lowercase();
            if let Some((score, pos)) = q.literal(&lower) {
                hit(key, i + 1, score, line, &lower, pos);
            }
        }
    }
    Ok(())
}

const PAGE: usize = 60;
pub(super) fn search(db: &Index, req: &Request, job: &Job) -> Result<Value> {
    let q = Query::new(&req.query);
    let mut out = json!({"sessions":[],"files":[],"hits":[],"skipped":db.skipped,"more":false});
    if req.scope == Scope::Chats {
        let mut scores = HashMap::new();
        for (key, chat) in &db.sessions {
            job.check()?;
            let score = q
                .name(&chat.title)
                .map(|n| n + 190)
                .max(q.name(&chat.project).map(|n| n / 2))
                .max(q.literal(&chat.preview.to_lowercase()).map(|(n, _)| n));
            if let Some(n) = score {
                scores.insert(key.clone(), (n, None));
            }
        }
        bodies(db, &q, job, |key, _, score, line, lower, pos| {
            let entry = scores.entry(key.to_owned()).or_insert((0, None));
            if score >= entry.0 {
                *entry = (score, Some(excerpt(line, lower, pos)));
            }
        })?;
        let mut ranked = scores
            .into_iter()
            .filter_map(|(key, (score, snippet))| {
                let chat = db.sessions.get(&key)?;
                Some((score, chat, snippet))
            })
            .collect::<Vec<_>>();
        ranked.sort_unstable_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.updated.cmp(&a.1.updated))
                .then(a.1.root.cmp(&b.1.root))
                .then(a.1.id.cmp(&b.1.id))
        });
        out["more"] = json!(ranked.len() > req.offset + PAGE);
        out["sessions"]=Value::Array(ranked.into_iter().skip(req.offset).take(PAGE).map(|(_,c,excerpt)|json!({
            "root":c.root,"project":c.project,"id":c.id,"title":c.title.chars().take(256).collect::<String>(),"excerpt":excerpt
        })).collect());
        return Ok(out);
    }
    if req.scope == Scope::Files {
        let mut names = vec![];
        for path in &db.names {
            job.check()?;
            let base = path.rsplit('/').next().unwrap_or(path);
            if let Some(score) = q.name(base).map(|n| n + 120).max(q.name(path)) {
                names.push((std::cmp::Reverse(score), path.len(), path));
            }
        }
        names.sort_unstable();
        out["more"] = json!(names.len() > req.offset + PAGE);
        out["files"] = json!(names
            .into_iter()
            .skip(req.offset)
            .take(PAGE)
            .map(|(_, _, path)| path)
            .collect::<Vec<_>>());
    } else {
        use std::cmp::Reverse;
        let mut matches: BTreeSet<(Reverse<usize>, String, usize, String)> = BTreeSet::new();
        let limit = req.offset + PAGE;
        let mut total = 0;
        bodies(db, &q, job, |path, line, score, text, lower, pos| {
            total += 1;
            if matches.len() == limit
                && matches.last().is_some_and(|(rank, file, number, _)| {
                    (*rank, file.as_str(), *number) <= (Reverse(score), path, line)
                })
            {
                return;
            }
            matches.insert((
                std::cmp::Reverse(score),
                path.to_owned(),
                line,
                excerpt(text, lower, pos),
            ));
            if matches.len() > limit {
                matches.pop_last();
            }
        })?;
        out["more"] = json!(total > limit);
        out["hits"] = Value::Array(
            matches
                .into_iter()
                .skip(req.offset)
                .map(|(_, path, line, excerpt)| json!({"path":path,"line":line,"excerpt":excerpt}))
                .collect(),
        );
    }
    Ok(out)
}

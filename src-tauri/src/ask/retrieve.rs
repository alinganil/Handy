//! Finds the passages of meetings that answer a question, within a token
//! budget.
//!
//! Notes, tasks and live transcript chunks are indexed by triggers in
//! `meetings.db` (see `ASK_INDEX` in `meetings/store.rs`). Whole transcripts
//! are indexed here, split into passages, because a recording's lives in
//! history.db and a bot's is rewritten as the call goes on. A meeting's
//! chunks, while it has them, stand in for its whole transcript.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

use super::query::{title_match, Intent, QueryPlan, TitleMatch};

/// A transcript passage aims for this many bytes, ending on a sentence.
const PASSAGE_BYTES: usize = 600;
/// A sentence longer than this is cut at a space.
const MAX_PASSAGE_BYTES: usize = 900;
/// Rows read from the index for one question, before ranking.
const MAX_HITS: usize = 300;
/// Ranked hits expanded into excerpts, before the budget is applied.
const MAX_CANDIDATES: usize = 40;
/// Meetings a topic-less question ("What did we decide?") looks through.
const RECENT_MEETINGS: usize = 8;
/// Tokens an excerpt's header line costs in the prompt.
const HEADER_TOKENS: usize = 16;
/// Notes may take this share of a single meeting's budget.
const NOTES_SHARE: f64 = 0.4;

/// What a row of the index is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Summary,
    KeyPoint,
    Decision,
    Task,
    /// Transcript of a recording in progress, as its chunks finish.
    Chunk,
    /// A passage of a finished (or bot's running) transcript.
    Transcript,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::KeyPoint => "key_point",
            Self::Decision => "decision",
            Self::Task => "task",
            Self::Chunk => "chunk",
            Self::Transcript => "transcript",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "summary" => Self::Summary,
            "key_point" => Self::KeyPoint,
            "decision" => Self::Decision,
            "task" => Self::Task,
            "chunk" => Self::Chunk,
            "transcript" => Self::Transcript,
            _ => return None,
        })
    }

    /// Transcript text, which has neighbours worth reading around a hit.
    pub fn is_passage(self) -> bool {
        matches!(self, Self::Chunk | Self::Transcript)
    }

    fn for_intent(intent: Intent) -> &'static [Kind] {
        match intent {
            Intent::Decisions => &[Kind::Decision],
            Intent::Tasks => &[Kind::Task],
            Intent::Summary => &[Kind::Summary, Kind::KeyPoint],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeetingMeta {
    pub id: i64,
    pub title: String,
    pub started_at: i64,
    pub duration_secs: i64,
}

/// One numbered excerpt in the prompt, and the citation it becomes.
#[derive(Clone, Debug, PartialEq)]
pub struct Excerpt {
    pub meeting: MeetingMeta,
    pub kind: Kind,
    pub seq: i64,
    /// Where the hit starts in the recording, when known.
    pub start_secs: Option<f64>,
    /// The hit itself.
    pub core: String,
    /// The hit with the passages around it, when it has neighbours.
    pub context: Option<String>,
}

impl Excerpt {
    /// What goes in the prompt: the context if it was kept, else the hit.
    pub fn text(&self) -> &str {
        self.context.as_deref().unwrap_or(&self.core)
    }
}

/// A rough token count: about four bytes of ASCII per token, and a token
/// per character for scripts like CJK, which tokenizers split finely.
pub fn estimate_tokens(text: &str) -> usize {
    let (ascii, other) = text.chars().fold((0usize, 0usize), |(a, o), c| {
        if c.is_ascii() {
            (a + 1, o)
        } else {
            (a, o + 1)
        }
    });
    ascii.div_ceil(4) + other
}

fn excerpt_cost(text: &str) -> usize {
    estimate_tokens(text) + HEADER_TOKENS
}

/// Keeps excerpts in order until `budget` tokens are spent. An excerpt whose
/// context doesn't fit is kept as just its hit, if that fits.
pub fn fit_budget(excerpts: Vec<Excerpt>, budget: usize) -> Vec<Excerpt> {
    let mut left = budget;
    let mut kept = Vec::new();
    for mut excerpt in excerpts {
        if let Some(context) = &excerpt.context {
            let cost = excerpt_cost(context);
            if cost <= left {
                left -= cost;
                kept.push(excerpt);
                continue;
            }
            excerpt.context = None;
        }
        let cost = excerpt_cost(&excerpt.core);
        if cost <= left {
            left -= cost;
            kept.push(excerpt);
        }
    }
    kept
}

// ---------------------------------------------------------------------------
// Keeping whole transcripts indexed

/// Where a meeting's transcript comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptSource {
    /// In `meetings.transcript`, rewritten as a bot's call goes on.
    Bot,
    /// The history entry a recording was transcribed into.
    History(i64),
}

/// A meeting whose transcript changed since it was last indexed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaleTranscript {
    pub meeting_id: i64,
    pub source: TranscriptSource,
    pub fingerprint: String,
    pub duration_secs: i64,
}

/// Meetings whose transcript needs (re)indexing. A recording's transcript
/// only exists once it's past transcribing; a bot's is compared by length,
/// which only grows while it's in the call.
pub fn stale_transcripts(conn: &Connection) -> Result<Vec<StaleTranscript>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.source, m.history_entry_id, m.status, m.duration_secs,
                length(coalesce(m.transcript, '')), s.fingerprint
         FROM meetings m LEFT JOIN ask_sources s ON s.meeting_id = m.id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    })?;
    let mut stale = Vec::new();
    for row in rows {
        let (id, source, entry, status, duration_secs, bot_len, indexed) = row?;
        let (source, fingerprint) = if source == "bot" {
            (TranscriptSource::Bot, format!("bot:{bot_len}"))
        } else {
            match entry {
                Some(entry) if !matches!(status.as_str(), "recording" | "transcribing") => (
                    TranscriptSource::History(entry),
                    format!("entry:{entry}:{status}"),
                ),
                _ => continue,
            }
        };
        if indexed.as_deref() != Some(fingerprint.as_str()) {
            stale.push(StaleTranscript {
                meeting_id: id,
                source,
                fingerprint,
                duration_secs,
            });
        }
    }
    Ok(stale)
}

/// A bot meeting's stored transcript.
pub fn bot_transcript(conn: &Connection, meeting_id: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT transcript FROM meetings WHERE id = ?1",
            [meeting_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Replaces a meeting's indexed transcript with `text`, split into passages.
pub fn index_transcript(conn: &mut Connection, stale: &StaleTranscript, text: &str) -> Result<()> {
    let tx = conn.transaction()?;
    let title: Option<String> = tx
        .query_row(
            "SELECT title FROM meetings WHERE id = ?1",
            [stale.meeting_id],
            |row| row.get(0),
        )
        .optional()?;
    // Deleted since it was found stale.
    let Some(title) = title else {
        return Ok(());
    };
    tx.execute(
        "DELETE FROM ask_index WHERE meeting_id = ?1 AND kind = 'transcript'",
        [stale.meeting_id],
    )?;
    let passages = split_passages(text, stale.duration_secs);
    {
        let mut insert = tx.prepare(
            "INSERT INTO ask_index (text, title, kind, meeting_id, seq, start_secs)
             VALUES (?1, ?2, 'transcript', ?3, ?4, ?5)",
        )?;
        for (seq, passage) in passages.iter().enumerate() {
            insert.execute(params![
                passage.text,
                title,
                stale.meeting_id,
                seq as i64,
                passage.start_secs
            ])?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO ask_sources (meeting_id, fingerprint) VALUES (?1, ?2)",
        params![stale.meeting_id, stale.fingerprint],
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, PartialEq)]
pub struct Passage {
    pub text: String,
    /// Estimated from the passage's place in the text: transcripts carry no
    /// timestamps, so this assumes people talk at an even pace.
    pub start_secs: Option<f64>,
}

/// Splits a transcript into passages of about `PASSAGE_BYTES`, ending at a
/// sentence or paragraph where one is near.
pub fn split_passages(text: &str, duration_secs: i64) -> Vec<Passage> {
    let total = text.len().max(1) as f64;
    let at =
        |offset: usize| (duration_secs > 0).then(|| duration_secs as f64 * offset as f64 / total);
    let mut passages = Vec::new();
    let mut start: Option<usize> = None;
    let mut end = 0;

    let flush = |start: &mut Option<usize>, end: usize, passages: &mut Vec<Passage>| {
        if let Some(s) = start.take() {
            let piece = text[s..end].trim();
            if !piece.is_empty() {
                passages.push(Passage {
                    text: piece.split_whitespace().collect::<Vec<_>>().join(" "),
                    start_secs: at(s),
                });
            }
        }
    };

    for (offset, sentence) in sentences(text) {
        let sentence_end = offset + sentence.len();
        // A paragraph break is a good place to start a new passage.
        let new_paragraph = start.is_some() && text[end..offset].contains("\n\n");
        if let Some(s) = start {
            if sentence_end - s > PASSAGE_BYTES || (new_paragraph && end - s >= PASSAGE_BYTES / 2) {
                flush(&mut start, end, &mut passages);
            }
        }
        if sentence.len() > MAX_PASSAGE_BYTES {
            flush(&mut start, end, &mut passages);
            for (piece_offset, piece) in hard_split(sentence) {
                start = Some(offset + piece_offset);
                flush(
                    &mut start,
                    offset + piece_offset + piece.len(),
                    &mut passages,
                );
            }
            end = sentence_end;
            continue;
        }
        start.get_or_insert(offset);
        end = sentence_end;
    }
    flush(&mut start, end, &mut passages);
    passages
}

/// Sentences of `text` with their byte offsets. A sentence ends after
/// `.`, `!`, `?` (or their full-width forms) and the space after them, or at
/// a line break.
fn sentences(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next_is_space = chars.peek().is_none_or(|(_, n)| n.is_whitespace());
        let ends = match c {
            '.' | '!' | '?' => next_is_space,
            '。' | '！' | '？' | '\n' => true,
            _ => false,
        };
        if ends {
            let end = i + c.len_utf8();
            if !text[start..end].trim().is_empty() {
                out.push((start, &text[start..end]));
            }
            start = end;
        }
    }
    if !text[start..].trim().is_empty() {
        out.push((start, &text[start..]));
    }
    out
}

/// Cuts an overlong sentence into pieces of about `PASSAGE_BYTES` at spaces.
fn hard_split(sentence: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < sentence.len() {
        let mut end = (start + PASSAGE_BYTES).min(sentence.len());
        while !sentence.is_char_boundary(end) {
            end -= 1;
        }
        if end < sentence.len() {
            if let Some(space) = sentence[start..end].rfind(char::is_whitespace) {
                if space > 0 {
                    end = start + space;
                }
            }
        }
        out.push((start, &sentence[start..end]));
        start = end;
    }
    out
}

// ---------------------------------------------------------------------------
// Retrieval

/// A row read back from the index.
#[derive(Clone, Debug)]
struct Row {
    meeting_id: i64,
    kind: Kind,
    seq: i64,
    start_secs: Option<f64>,
    text: String,
    /// Higher is better.
    score: f64,
}

fn meetings(conn: &Connection) -> Result<HashMap<i64, MeetingMeta>> {
    let mut stmt = conn.prepare("SELECT id, title, started_at, duration_secs FROM meetings")?;
    let metas = stmt
        .query_map([], |row| {
            Ok(MeetingMeta {
                id: row.get(0)?,
                title: row.get(1)?,
                started_at: row.get(2)?,
                duration_secs: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(metas.into_iter().map(|m| (m.id, m)).collect())
}

/// Meetings with transcript chunks: they're still going or still being
/// transcribed, and their chunks are newer, and better timed, than any whole
/// transcript indexed so far.
fn with_chunks(conn: &Connection) -> Result<HashSet<i64>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT meeting_id FROM ask_index WHERE kind = 'chunk' AND meeting_id IS NOT NULL",
    )?;
    let ids = stmt
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

fn read_row(row: &rusqlite::Row<'_>, score: f64) -> rusqlite::Result<Option<Row>> {
    let Some(kind) = Kind::parse(&row.get::<_, String>("kind")?) else {
        return Ok(None);
    };
    Ok(Some(Row {
        meeting_id: row.get("meeting_id")?,
        kind,
        seq: row.get("seq")?,
        start_secs: row.get("start_secs")?,
        text: row.get("text")?,
        score,
    }))
}

/// Rows matching `fts`, best first, scored by bm25 (title counts for less
/// than the text, since every row of a meeting carries it).
fn search(conn: &Connection, fts: &str) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT meeting_id, kind, seq, start_secs, text, bm25(ask_index, 1.0, 0.3) AS rank
         FROM ask_index WHERE ask_index MATCH ?1 AND meeting_id IS NOT NULL
         ORDER BY rank LIMIT ?2",
    )?;
    let rows = stmt
        .query_map(params![fts, MAX_HITS as i64], |row| {
            // bm25 is negative; more negative is better.
            let rank: f64 = row.get("rank")?;
            read_row(row, -rank)
        })?
        .filter_map(|r| r.transpose())
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Every row of one kind in a meeting, in order.
fn rows_of(conn: &Connection, meeting_id: i64, kind: Kind) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT meeting_id, kind, seq, start_secs, text FROM ask_index
         WHERE meeting_id = ?1 AND kind = ?2 ORDER BY seq",
    )?;
    let rows = stmt
        .query_map(params![meeting_id, kind.as_str()], |row| read_row(row, 0.0))?
        .filter_map(|r| r.transpose())
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The passage just before or after `row` in its meeting.
fn neighbour(conn: &Connection, row: &Row, after: bool) -> Result<Option<Row>> {
    let sql = if after {
        "SELECT meeting_id, kind, seq, start_secs, text FROM ask_index
         WHERE meeting_id = ?1 AND kind = ?2 AND seq > ?3 ORDER BY seq LIMIT 1"
    } else {
        "SELECT meeting_id, kind, seq, start_secs, text FROM ask_index
         WHERE meeting_id = ?1 AND kind = ?2 AND seq < ?3 ORDER BY seq DESC LIMIT 1"
    };
    Ok(conn
        .query_row(
            sql,
            params![row.meeting_id, row.kind.as_str(), row.seq],
            |r| read_row(r, 0.0),
        )
        .optional()?
        .flatten())
}

/// 1 for a meeting now, falling towards 0 over a couple of months.
fn recency(started_at: i64, now: i64) -> f64 {
    let age_days = (now - started_at).max(0) as f64 / 86_400.0;
    (-age_days / 30.0).exp()
}

fn excerpt(meeting: &MeetingMeta, row: &Row, context: Option<String>) -> Excerpt {
    Excerpt {
        meeting: meeting.clone(),
        kind: row.kind,
        seq: row.seq,
        start_secs: row.start_secs,
        core: row.text.clone(),
        context,
    }
}

/// Excerpts from every meeting for the question, best first, within
/// `budget` tokens.
pub fn search_all(
    conn: &Connection,
    plan: &QueryPlan,
    budget: usize,
    now: i64,
) -> Result<Vec<Excerpt>> {
    let metas = meetings(conn)?;
    let mut candidates: HashSet<i64> = metas
        .values()
        .filter(|m| plan.range.is_none_or(|r| r.contains(m.started_at)))
        .map(|m| m.id)
        .collect();
    // "In the Q3 sync" narrows to that meeting; one shared word only helps.
    let strong: HashSet<i64> = candidates
        .iter()
        .copied()
        .filter(|id| title_match(&plan.keywords, &metas[id].title) == TitleMatch::Strong)
        .collect();
    if !strong.is_empty() {
        candidates = strong;
    }
    let partial: HashSet<i64> = candidates
        .iter()
        .copied()
        .filter(|id| title_match(&plan.keywords, &metas[id].title) == TitleMatch::Partial)
        .collect();
    let chunked = with_chunks(conn)?;
    let usable = |row: &Row| {
        candidates.contains(&row.meeting_id)
            && !(row.kind == Kind::Transcript && chunked.contains(&row.meeting_id))
    };

    let mut hits: Vec<Row> = match &plan.fts {
        Some(fts) => search(conn, fts)?
            .into_iter()
            .filter(|r| usable(r))
            .collect(),
        None => Vec::new(),
    };
    let best = hits.iter().map(|r| r.score).fold(0.0_f64, f64::max);
    for hit in &mut hits {
        hit.score = if best > 0.0 { hit.score / best } else { 1.0 };
    }

    // Questions about decisions or tasks read those notes from recent
    // meetings, whether or not they share a word with the question.
    let mut recent: Vec<&MeetingMeta> = candidates.iter().map(|id| &metas[id]).collect();
    recent.sort_by_key(|m| std::cmp::Reverse(m.started_at));
    recent.truncate(RECENT_MEETINGS);
    let mut kinds: Vec<Kind> = plan
        .intents
        .iter()
        .flat_map(|i| Kind::for_intent(*i).iter().copied())
        .collect();
    // Nothing to search for and no kind asked for ("What happened
    // yesterday?"): an overview of the meetings in scope.
    if plan.fts.is_none() && kinds.is_empty() {
        kinds = vec![Kind::Summary, Kind::Decision];
    }
    let intent_score = if hits.is_empty() { 1.0 } else { 0.6 };
    for meeting in &recent {
        for kind in &kinds {
            for mut row in rows_of(conn, meeting.id, *kind)? {
                row.score = intent_score;
                hits.push(row);
            }
        }
    }

    for hit in &mut hits {
        let meeting = &metas[&hit.meeting_id];
        let title_boost = if partial.contains(&hit.meeting_id) {
            0.1
        } else {
            0.0
        };
        hit.score = 0.7 * hit.score + 0.2 * recency(meeting.started_at, now) + title_boost;
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));

    let mut seen = HashSet::new();
    let mut excerpts = Vec::new();
    for hit in hits {
        if excerpts.len() >= MAX_CANDIDATES {
            break;
        }
        if !seen.insert((hit.meeting_id, hit.kind, hit.seq)) {
            continue;
        }
        let meeting = &metas[&hit.meeting_id];
        let context = if hit.kind.is_passage() {
            let before = neighbour(conn, &hit, false)?;
            let after = neighbour(conn, &hit, true)?;
            let mut parts = Vec::new();
            for n in before.iter().chain(after.iter()) {
                seen.insert((n.meeting_id, n.kind, n.seq));
            }
            parts.extend(before.map(|r| r.text));
            parts.push(hit.text.clone());
            parts.extend(after.map(|r| r.text));
            (parts.len() > 1).then(|| parts.join(" "))
        } else {
            None
        };
        excerpts.push(excerpt(meeting, &hit, context));
    }
    Ok(fit_budget(excerpts, budget))
}

/// Excerpts from one meeting: its notes, then as much of the transcript as
/// fits. Over budget, passages that match the question come first, then the
/// newest. Returned in the order they happened.
pub fn search_meeting(
    conn: &Connection,
    meeting_id: i64,
    plan: &QueryPlan,
    budget: usize,
) -> Result<Vec<Excerpt>> {
    let metas = meetings(conn)?;
    let Some(meeting) = metas.get(&meeting_id) else {
        return Ok(Vec::new());
    };

    let mut notes = Vec::new();
    for kind in [Kind::Summary, Kind::Decision, Kind::KeyPoint, Kind::Task] {
        notes.extend(rows_of(conn, meeting_id, kind)?);
    }
    let notes: Vec<Excerpt> = notes.iter().map(|r| excerpt(meeting, r, None)).collect();
    let notes = fit_budget(notes, (budget as f64 * NOTES_SHARE) as usize);
    let spent: usize = notes.iter().map(|e| excerpt_cost(e.text())).sum();
    let left = budget.saturating_sub(spent);

    let mut passages = rows_of(conn, meeting_id, Kind::Chunk)?;
    if passages.is_empty() {
        passages = rows_of(conn, meeting_id, Kind::Transcript)?;
    }
    if let Some(minutes) = plan.last_minutes {
        let end = passages
            .iter()
            .filter_map(|r| r.start_secs)
            .fold(meeting.duration_secs as f64, f64::max);
        let from = end - minutes as f64 * 60.0;
        passages.retain(|r| r.start_secs.is_none_or(|s| s >= from));
    }

    let total: usize = passages.iter().map(|r| excerpt_cost(&r.text)).sum();
    let chosen: Vec<&Row> = if total <= left {
        passages.iter().collect()
    } else {
        let mut picked: HashSet<i64> = HashSet::new();
        let mut spent = 0;
        let mut take = |row: &Row, limit: usize, picked: &mut HashSet<i64>| {
            let cost = excerpt_cost(&row.text);
            if !picked.contains(&row.seq) && spent + cost <= limit {
                spent += cost;
                picked.insert(row.seq);
            }
        };
        if let Some(fts) = &plan.fts {
            let kind = passages.first().map(|r| r.kind);
            let by_seq: HashMap<i64, usize> = passages
                .iter()
                .enumerate()
                .map(|(i, r)| (r.seq, i))
                .collect();
            for hit in search(conn, fts)?
                .into_iter()
                .filter(|r| r.meeting_id == meeting_id && Some(r.kind) == kind)
            {
                let Some(&i) = by_seq.get(&hit.seq) else {
                    continue;
                };
                // The hit and the passages either side of it.
                for j in [Some(i), i.checked_sub(1), Some(i + 1)]
                    .into_iter()
                    .flatten()
                {
                    if let Some(row) = passages.get(j) {
                        take(row, left / 2, &mut picked);
                    }
                }
            }
        }
        for row in passages.iter().rev() {
            take(row, left, &mut picked);
        }
        passages
            .iter()
            .filter(|r| picked.contains(&r.seq))
            .collect()
    };

    let mut excerpts = notes;
    excerpts.extend(chosen.into_iter().map(|r| excerpt(meeting, r, None)));
    Ok(excerpts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> MeetingMeta {
        MeetingMeta {
            id: 1,
            title: "Sync".into(),
            started_at: 0,
            duration_secs: 0,
        }
    }

    fn ex(core: &str, context: Option<&str>) -> Excerpt {
        Excerpt {
            meeting: meta(),
            kind: Kind::Transcript,
            seq: 0,
            start_secs: None,
            core: core.into(),
            context: context.map(Into::into),
        }
    }

    #[test]
    fn token_estimate_counts_cjk_per_character() {
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("会議"), 2);
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn budget_keeps_order_and_drops_what_doesnt_fit() {
        let a = "a".repeat(400); // 100 tokens + header
        let b = "b".repeat(4000); // 1000 tokens: too big
        let c = "c".repeat(200); // 50 tokens + header
        let kept = fit_budget(vec![ex(&a, None), ex(&b, None), ex(&c, None)], 200);
        let cores: Vec<_> = kept
            .iter()
            .map(|e| e.core.chars().next().unwrap())
            .collect();
        assert_eq!(cores, vec!['a', 'c']);
    }

    #[test]
    fn budget_falls_back_to_the_hit_without_its_context() {
        let context = "x".repeat(2000);
        let kept = fit_budget(vec![ex("the hit", Some(&context))], 100);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].context, None);
        assert_eq!(kept[0].text(), "the hit");

        let roomy = fit_budget(vec![ex("the hit", Some("before the hit after"))], 100);
        assert_eq!(roomy[0].text(), "before the hit after");
    }

    #[test]
    fn budget_of_zero_keeps_nothing() {
        assert!(fit_budget(vec![ex("a", None)], 0).is_empty());
    }

    #[test]
    fn passages_end_on_sentences_and_estimate_their_time() {
        let sentence = "This is a sentence of about fifty bytes in length. ";
        let text = sentence.repeat(30); // ~1530 bytes
        let passages = split_passages(&text, 300);
        assert!(passages.len() >= 3, "{}", passages.len());
        for p in &passages {
            assert!(p.text.ends_with('.'), "{:?}", p.text);
            assert!(p.text.len() <= PASSAGE_BYTES + 60);
        }
        assert_eq!(passages[0].start_secs, Some(0.0));
        let last = passages.last().unwrap().start_secs.unwrap();
        assert!(last > 150.0 && last < 300.0, "{last}");
        // No duration, no times.
        assert!(split_passages(&text, 0)
            .iter()
            .all(|p| p.start_secs.is_none()));
    }

    #[test]
    fn overlong_sentences_are_cut_at_spaces() {
        let text = "word ".repeat(500); // 2500 bytes, no full stop
        let passages = split_passages(&text, 0);
        assert!(passages.len() >= 4);
        assert!(passages.iter().all(|p| p.text.len() <= PASSAGE_BYTES));
        let rejoined: Vec<_> = passages.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(rejoined.join(" ").split_whitespace().count(), 500);
    }

    #[test]
    fn passages_handle_multibyte_text() {
        let text = "会議は予定どおり始まりました。".repeat(80);
        let passages = split_passages(&text, 60);
        assert!(!passages.is_empty());
        assert!(passages.iter().all(|p| p.text.ends_with('。')));
    }
}

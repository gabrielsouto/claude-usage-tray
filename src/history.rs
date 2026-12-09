//! Reads Claude Code's local transcripts (`~/.claude/projects/**/*.jsonl`)
//! and turns them into the data behind the usage dashboard.
//!
//! Each assistant record in a transcript carries `message.usage` (token
//! counts) and `message.model`. Claude Code writes one record per content
//! block, so the same message id shows up several times with the same usage:
//! we keep one record per message id.
//!
//! The transcripts can add up to hundreds of MB, so parsed records are cached
//! per file (size + mtime) in the app's config dir and only files that
//! changed are read again.

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crate::config::Config;

/// One deduplicated assistant message.
#[derive(Clone, Serialize, Deserialize)]
pub struct Rec {
    pub id: String,
    /// Unix seconds (UTC).
    pub ts: i64,
    pub model: String,
    pub session: String,
    pub project: String,
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    #[serde(default)]
    pub fast: bool,
}

#[derive(Serialize, Deserialize)]
struct FileEntry {
    len: u64,
    mtime: u64,
    recs: Vec<Rec>,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    version: u32,
    files: HashMap<String, FileEntry>,
}

const CACHE_VERSION: u32 = 1;

pub fn projects_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("projects")
}

fn cache_path() -> PathBuf {
    Config::dir().join("history-cache.json")
}

/// Scans every transcript (using the cache for unchanged files) and returns
/// all messages, deduplicated across files, plus the number of files read.
pub fn scan() -> (Vec<Rec>, usize) {
    let root = projects_dir();
    let mut files = Vec::new();
    walk(&root, &mut files);

    let mut cache: Cache = std::fs::read_to_string(cache_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(|c: &Cache| c.version == CACHE_VERSION)
        .unwrap_or_default();

    let mut fresh: HashMap<String, FileEntry> = HashMap::new();
    let mut changed = false;
    for path in &files {
        let Ok(meta) = std::fs::metadata(path) else { continue };
        let len = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let key = path.to_string_lossy().into_owned();
        let entry = match cache.files.remove(&key) {
            Some(e) if e.len == len && e.mtime == mtime => e,
            _ => {
                changed = true;
                FileEntry { len, mtime, recs: parse_file(path, &root) }
            }
        };
        fresh.insert(key, entry);
    }
    // Files that disappeared also invalidate the cache.
    changed |= !cache.files.is_empty();

    if changed {
        let out = Cache { version: CACHE_VERSION, files: fresh };
        if let Ok(json) = serde_json::to_string(&out) {
            let _ = std::fs::create_dir_all(Config::dir());
            let _ = std::fs::write(cache_path(), json);
        }
        fresh = out.files;
    }

    // A resumed or forked session can copy earlier messages into a new
    // file: keep each message id once.
    let mut seen = HashSet::new();
    let mut recs = Vec::new();
    for entry in fresh.into_values() {
        for r in entry.recs {
            if seen.insert(r.id.clone()) {
                recs.push(r);
            }
        }
    }
    recs.sort_by_key(|r| r.ts);
    (recs, files.len())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, out),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "jsonl") => out.push(p),
            _ => {}
        }
    }
}

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    cwd: Option<String>,
    message: Option<Msg>,
}

#[derive(Deserialize)]
struct Msg {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation: Option<CacheCreation>,
    speed: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CacheCreation {
    ephemeral_5m_input_tokens: u64,
    ephemeral_1h_input_tokens: u64,
}

fn parse_file(path: &Path, root: &Path) -> Vec<Rec> {
    let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
    // Fallback project name: the folder under ~/.claude/projects.
    let dir_project = path
        .strip_prefix(root)
        .ok()
        .and_then(|p| p.components().next())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut reader = BufReader::new(f);
    let mut buf = Vec::new();
    let mut by_id: HashMap<String, Rec> = HashMap::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(line) = std::str::from_utf8(&buf) else { continue };
        // Cheap pre-filter: most lines (tool results, snapshots…) are not
        // assistant messages and some are very large.
        if !line.contains("\"assistant\"") || !line.contains("\"usage\"") {
            continue;
        }
        let Ok(l) = serde_json::from_str::<Line>(line) else { continue };
        if l.kind.as_deref() != Some("assistant") {
            continue;
        }
        let Some(msg) = l.message else { continue };
        let Some(u) = msg.usage else { continue };
        let model = msg.model.unwrap_or_default();
        if model.is_empty() || model.starts_with('<') {
            continue; // "<synthetic>" placeholder messages
        }
        let Some(ts) = l
            .timestamp
            .as_deref()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp())
        else {
            continue;
        };
        let id = msg
            .id
            .or(l.request_id)
            .unwrap_or_else(|| format!("{}:{ts}", path.display()));
        let (cw5, cw1h) = match &u.cache_creation {
            Some(c) if c.ephemeral_5m_input_tokens + c.ephemeral_1h_input_tokens > 0 => {
                (c.ephemeral_5m_input_tokens, c.ephemeral_1h_input_tokens)
            }
            _ => (u.cache_creation_input_tokens, 0),
        };
        let project = l
            .cwd
            .as_deref()
            .and_then(|c| c.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| dir_project.clone());
        let rec = Rec {
            id: id.clone(),
            ts,
            model,
            session: l.session_id.unwrap_or_default(),
            project,
            input: u.input_tokens,
            output: u.output_tokens,
            cache_write_5m: cw5,
            cache_write_1h: cw1h,
            cache_read: u.cache_read_input_tokens,
            fast: u.speed.as_deref() == Some("fast"),
        };
        // Streaming can leave earlier copies with partial output counts.
        match by_id.get(&id) {
            Some(prev) if prev.output > rec.output => {}
            _ => {
                by_id.insert(id, rec);
            }
        }
    }
    by_id.into_values().collect()
}

/// API list prices in USD per million tokens:
/// (input, output, cache write 5 min, cache write 1 h, cache read).
/// Checked longest prefix first, so "claude-opus-5-5" wins over "claude-opus-5".
const PRICES: &[(&str, [f64; 5])] = &[
    ("claude-fable-5-2", [8.0, 40.0, 10.0, 16.0, 0.20]),
    ("claude-mythos-5-2", [8.0, 40.0, 10.0, 16.0, 0.20]),
    ("claude-fable-5-1", [10.0, 50.0, 12.5, 20.0, 0.25]),
    ("claude-mythos-5-1", [10.0, 50.0, 12.5, 20.0, 0.25]),
    ("claude-fable-5", [10.0, 50.0, 12.5, 20.0, 1.00]),
    ("claude-mythos-5", [10.0, 50.0, 12.5, 20.0, 1.00]),
    ("claude-opus-5-5", [4.0, 20.0, 5.0, 8.0, 0.20]),
    ("claude-opus-5", [5.0, 25.0, 6.25, 10.0, 0.50]),
    ("claude-opus-4-8", [5.0, 25.0, 6.25, 10.0, 0.50]),
    ("claude-opus-4-7", [5.0, 25.0, 6.25, 10.0, 0.50]),
    ("claude-opus-4-6", [5.0, 25.0, 6.25, 10.0, 0.50]),
    ("claude-opus-4-5", [5.0, 25.0, 6.25, 10.0, 0.50]),
    ("claude-opus-4", [15.0, 75.0, 18.75, 30.0, 1.50]),
    ("claude-sonnet-5-5", [2.0, 10.0, 2.5, 4.0, 0.10]),
    ("claude-sonnet-5", [2.0, 10.0, 2.5, 4.0, 0.20]),
    ("claude-sonnet-4", [3.0, 15.0, 3.75, 6.0, 0.30]),
    ("claude-haiku-5-5", [0.10, 0.50, 0.125, 0.20, 0.01]),
    ("claude-haiku-4-5", [1.0, 5.0, 1.25, 2.0, 0.10]),
];

fn prices(model: &str) -> Option<[f64; 5]> {
    PRICES
        .iter()
        .filter(|(p, _)| model.starts_with(p))
        .max_by_key(|(p, _)| p.len())
        .map(|(_, v)| *v)
}

/// Estimated API cost of one message in USD; `None` for unknown models.
pub fn cost(r: &Rec) -> Option<f64> {
    let p = prices(&r.model)?;
    let base = (r.input as f64 * p[0]
        + r.output as f64 * p[1]
        + r.cache_write_5m as f64 * p[2]
        + r.cache_write_1h as f64 * p[3]
        + r.cache_read as f64 * p[4])
        / 1e6;
    // Fast mode costs 2x the standard rate on every model that offers it.
    Some(if r.fast { base * 2.0 } else { base })
}

/// Builds the JSON embedded in the dashboard. Messages are grouped per
/// (UTC hour, model, session) to keep the page small; the page buckets the
/// hours into local days/hours itself.
pub fn dashboard_json(recs: &[Rec], files: usize, lang: &str) -> String {
    let mut model_cost: HashMap<&str, f64> = HashMap::new();
    for r in recs {
        *model_cost.entry(&r.model).or_default() += cost(r).unwrap_or(0.0);
    }
    // Models ordered by total cost, so colors stay with the same model
    // whatever the page filters.
    let mut models: Vec<&str> = model_cost.keys().copied().collect();
    models.sort_by(|a, b| {
        model_cost[b]
            .partial_cmp(&model_cost[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(b))
    });
    let model_idx: HashMap<&str, usize> = models.iter().enumerate().map(|(i, m)| (*m, i)).collect();

    let mut projects: Vec<&str> = Vec::new();
    let mut project_idx: HashMap<&str, usize> = HashMap::new();
    let mut sessions: Vec<(String, usize)> = Vec::new();
    let mut session_idx: HashMap<(&str, &str), usize> = HashMap::new();

    // (hour, model, session) -> [messages, in, out, cache write, cache read, cost]
    let mut rows: BTreeMap<(i64, usize, usize), [f64; 6]> = BTreeMap::new();
    for r in recs {
        let p = *project_idx.entry(&r.project).or_insert_with(|| {
            projects.push(&r.project);
            projects.len() - 1
        });
        let s = *session_idx.entry((&r.session, &r.project)).or_insert_with(|| {
            sessions.push((r.session.clone(), p));
            sessions.len() - 1
        });
        let hour = r.ts - r.ts.rem_euclid(3600);
        let row = rows.entry((hour, model_idx[r.model.as_str()], s)).or_default();
        row[0] += 1.0;
        row[1] += r.input as f64;
        row[2] += r.output as f64;
        row[3] += (r.cache_write_5m + r.cache_write_1h) as f64;
        row[4] += r.cache_read as f64;
        row[5] += cost(r).unwrap_or(0.0);
    }

    let data = serde_json::json!({
        "lang": lang,
        "generated": chrono::Utc::now().timestamp(),
        "files": files,
        "messages": recs.len(),
        "models": models.iter().map(|m| serde_json::json!({
            "id": m,
            "priced": prices(m).is_some(),
        })).collect::<Vec<_>>(),
        "projects": projects,
        "sessions": sessions.iter().map(|(id, p)| serde_json::json!([id, p])).collect::<Vec<_>>(),
        "rows": rows.iter().map(|((h, m, s), v)| serde_json::json!([
            h, m, s, v[0] as u64, v[1] as u64, v[2] as u64, v[3] as u64, v[4] as u64,
            (v[5] * 1e4).round() / 1e4,
        ])).collect::<Vec<_>>(),
    });
    serde_json::to_string(&data).unwrap_or_else(|_| "{}".into())
}

/// Scans the transcripts, writes `usage.html` into the app's config dir and
/// returns its path.
pub fn write_dashboard(lang: &str) -> std::io::Result<PathBuf> {
    let (recs, files) = scan();
    // `</` inside the JSON would end the <script> element early.
    let json = dashboard_json(&recs, files, lang).replace("</", "<\\/");
    let html = include_str!("dashboard.html").replace("/*__DATA__*/null", &json);
    let path = Config::dir().join("usage.html");
    std::fs::create_dir_all(Config::dir())?;
    std::fs::write(&path, html)?;
    Ok(path)
}

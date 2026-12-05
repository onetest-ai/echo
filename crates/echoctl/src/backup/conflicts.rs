//! Changed on two computers: what a sync couldn't settle by itself, for the user to decide.
//!
//! - The sync merges what it can against the version both computers last agreed on (taken from git's history): fields
//!   of a JSON file, events of a thread's work. What both changed differently — a field set to two values, a file that
//!   can't be merged — is a conflict: the main computer's value shows meanwhile, and a record of both values waits in the
//!   data folder's `.echo/sync-conflicts/<id>.json`, synced like any file, so any computer can settle it.
//! - The user keeps one computer's value (or, for a text file, both): `resolve` writes it — a thread's work through its
//!   own edit (`ledger::human_event`) — and the record goes; the next pass takes both to every computer.

use super::*;

/// The records' folder in the data folder (shared).
pub(super) const DIR: &str = "sync-conflicts";
/// A value larger than this isn't kept in the record (the user keeps the value shown, or the file set aside).
const VALUE_MAX: usize = 256 << 10;

/// What a sync couldn't settle: in `file` (a path in the backup), a field (`path`, a JSON file's keys), a thread's
/// work field (`node`, `field`) or the whole file; this computer's value and the other's; which shows meanwhile.
pub(super) struct Clash {
    pub file: String,
    pub kind: &'static str,
    pub path: Vec<String>,
    pub node: Option<String>,
    pub field: Option<String>,
    pub title: String,
    pub ours: Value,
    pub theirs: Value,
    pub me: String,
    /// The computer that last wrote the file in the repository, by its name there (`git log`).
    pub them_name: Option<String>,
    pub ours_shown: bool,
    /// For a whole file: the hash of the copy left in it, so a choice made after the file changed again is refused.
    pub shown_sha: Option<String>,
}

fn records_dir() -> PathBuf {
    paths::state_dir().join(DIR)
}

/// A value as a record keeps it: as it is, or `{"too_large": true}`.
fn kept(v: Value) -> Value {
    if v.to_string().len() > VALUE_MAX {
        json!({ "too_large": true })
    } else {
        v
    }
}

/// Keep `c` for the user (one record per file and field: a newer clash of the same replaces it): the record's path in
/// the backup and here, so the pass that made it sends it. Its values: this computer's first, then the repository's,
/// `shown` the one in the file now.
pub(super) fn record(c: Clash) -> Result<(String, PathBuf)> {
    let key = format!("{}|{}|{}|{}", c.file, c.path.join("/"), c.node.as_deref().unwrap_or(""), c.field.as_deref().unwrap_or(""));
    let id = hex(&Sha256::digest(key.as_bytes())[..6]);
    let g = group();
    let them_id = c.them_name.as_deref().and_then(|n| {
        // Never this computer (a list from before the other joined could name only this one).
        let same: Vec<&Value> = g.computers.iter().filter(|x| x["name"] == n && x["id"] != c.me.as_str()).collect();
        (same.len() == 1).then(|| same[0]["id"].as_str().unwrap_or("").to_string())
    });
    let r = json!({
        "id": id, "at": chrono::Local::now().to_rfc3339(), "kind": c.kind, "file": c.file, "path": c.path,
        "node": c.node, "field": c.field, "title": c.title, "shown": if c.ours_shown { 0 } else { 1 }, "shown_sha": c.shown_sha,
        "values": [
            { "computer": c.me, "value": kept(c.ours) },
            { "computer": them_id, "name": c.them_name, "value": kept(c.theirs) },
        ],
    });
    fs::create_dir_all(records_dir())?;
    let to = records_dir().join(format!("{id}.json"));
    paths::write_atomic(&to, &serde_json::to_vec_pretty(&r)?)?;
    Ok((format!("data/.echo/{DIR}/{id}.json"), to))
}

/// This computer's id, if it has one yet (never made here).
fn this_id() -> Option<String> {
    fs::read(dir().join("computer.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["id"].as_str().map(str::to_owned))
}

/// Every record waiting, newest first, each value with its computer's name (`this`: this computer; `shown`: in the file
/// now) and its place (`index`, what a choice names).
pub fn list() -> Value {
    if !records_dir().is_dir() {
        return json!([]);
    }
    let g = group();
    let me = this_id();
    let name_of = |id: &str| g.computers.iter().find(|c| c["id"] == id).and_then(|c| c["name"].as_str()).map(str::to_owned);
    let mut v: Vec<Value> = fs::read_dir(records_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| serde_json::from_slice::<Value>(&fs::read(e.path()).ok()?).ok())
        .filter(|r| r["id"].is_string())
        .map(|mut r| {
            let shown = r["shown"].as_u64();
            if let Some(vals) = r["values"].as_array_mut() {
                for (i, x) in vals.iter_mut().enumerate() {
                    let c = x["computer"].as_str().unwrap_or("").to_string();
                    let name = name_of(&c).or_else(|| x["name"].as_str().map(str::to_owned)).unwrap_or_else(|| "Another computer".into());
                    x["name"] = json!(name);
                    x["this"] = json!(me.as_deref().is_some_and(|m| m == c));
                    x["shown"] = json!(shown == Some(i as u64));
                    x["index"] = json!(i);
                }
            }
            r
        })
        .collect();
    v.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
    json!(v)
}

/// Can "both" be kept: a note's text (Markdown or plain text in the data folder), never code or a settings file.
fn both_allowed(file: &str) -> bool {
    file.starts_with("data/") && (file.ends_with(".md") || file.ends_with(".txt"))
}

/// Settle the record `id`: keep one value — its place (`0`, `1`), its computer's id, or its name when only one value has
/// it — or `both` (a note's two texts, one after the other), or `dismiss` (the record goes, nothing changes). Never
/// inside a run Echo started.
pub fn resolve(id: &str, keep: &str) -> Result<Value> {
    not_in_run()?;
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("no such conflict: {id}");
    }
    let path = records_dir().join(format!("{id}.json"));
    let r: Value = serde_json::from_slice(&fs::read(&path).with_context(|| format!("no such conflict: {id}"))?)?;
    if keep == "dismiss" {
        let _ = fs::remove_file(&path);
        return Ok(list());
    }
    let named = list().as_array().into_iter().flatten().find(|x| x["id"] == id).cloned().unwrap_or(Value::Null);
    let vals = named["values"].as_array().cloned().unwrap_or_default();
    let file = r["file"].as_str().unwrap_or("");
    // Only a file the sync carries, as the record's kind says.
    let carried = sync::target_of(file).is_some() && safe_rel(file).is_some_and(|(root, rel)| place(root, &rel.to_string_lossy().replace('\\', "/")) == Some(Place::Shared));
    let fits = match r["kind"].as_str() {
        Some("work") => sync::is_work_log(file),
        Some("field") => file.ends_with(".json"),
        Some("file") => true,
        _ => false,
    };
    if !carried || !fits {
        bail!("that conflict names a file Echo doesn't sync: dismiss it");
    }
    let value = if keep == "both" {
        if !(r["kind"] == "file" && both_allowed(file) && vals.iter().all(|x| x["value"].is_string())) {
            bail!("both copies can be kept only for a note's text: keep one computer's");
        }
        json!(vals.iter().map(|x| format!("— from {} —\n{}\n", x["name"].as_str().unwrap_or(""), x["value"].as_str().unwrap_or("").trim_end())).collect::<Vec<_>>().join("\n"))
    } else {
        let by_index = keep.parse::<usize>().ok().filter(|i| *i < vals.len());
        let by_id: Vec<usize> = (0..vals.len()).filter(|i| vals[*i]["computer"] == keep).collect();
        let by_name: Vec<usize> = (0..vals.len()).filter(|i| vals[*i]["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(keep))).collect();
        let i = by_index.or_else(|| (by_id.len() == 1).then(|| by_id[0])).or_else(|| (by_name.len() == 1).then(|| by_name[0])).ok_or_else(|| {
            anyhow!("keep one of: {} (by its number when two have one name), both or dismiss", vals.iter().enumerate().map(|(i, x)| format!("{i} — {}", x["name"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
        })?;
        // The whole file as it shows now, kept: nothing to write.
        if r["kind"] == "file" && vals[i]["shown"] == true {
            let _ = fs::remove_file(&path);
            return Ok(list());
        }
        vals[i]["value"].clone()
    };
    if value["too_large"] == true {
        bail!("that value was too large to keep in the record: it is in that computer's backup/conflicts/ — copy it back by hand, then dismiss this");
    }
    apply(&r, file, value)?;
    let _ = fs::remove_file(&path);
    Ok(list())
}

/// Write the value the user kept.
fn apply(r: &Value, file: &str, value: Value) -> Result<()> {
    match r["kind"].as_str() {
        Some("work") => {
            let thread = file.strip_prefix("data/projects/").and_then(|p| p.split('/').next()).ok_or_else(|| anyhow!("not a thread's work"))?;
            let node = r["node"].as_str().unwrap_or("");
            let field = r["field"].as_str().unwrap_or("");
            crate::ledger::human_event(thread, &json!({ "op": "edit", "node": node, "set": { field: value } }))?;
            Ok(())
        }
        Some("field") => {
            let to = sync::target_of(file).ok_or_else(|| anyhow!("that file can't be written here"))?;
            let mut doc: Value = serde_json::from_slice(&fs::read(&to)?)?;
            let keys: Vec<String> = r["path"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_owned)).collect();
            let order = serde_json::from_slice::<Ordered>(&fs::read(&to)?).ok();
            set_at(&mut doc, &keys, value);
            sync::write_local(file, &to, pretty_in_order(&doc, order.as_ref(), None).as_bytes())
        }
        _ => {
            let to = sync::target_of(file).ok_or_else(|| anyhow!("that file can't be written here"))?;
            let now = fs::read(&to).ok().map(|b| hex(&Sha256::digest(sync::sealed_form(file, &b))));
            if r["shown_sha"].as_str().is_some_and(|s| now.as_deref() != Some(s)) {
                bail!("that file changed since the conflict was found: look at it again — dismiss this to keep it as it is now");
            }
            let bytes = match value {
                Value::String(s) => s.into_bytes(),
                Value::Null => {
                    // The kept side had no such file.
                    let _ = fs::remove_file(&to);
                    return Ok(());
                }
                v => serde_json::to_vec_pretty(&v)?,
            };
            sync::write_local(file, &to, &bytes)
        }
    }
}

/// Set (or, with the marker of a missing key, remove) the value at `keys` in `doc`.
fn set_at(doc: &mut Value, keys: &[String], value: Value) {
    let Some((last, up)) = keys.split_last() else {
        *doc = value;
        return;
    };
    let mut at = doc;
    for k in up {
        if !at[k.as_str()].is_object() {
            at[k.as_str()] = json!({});
        }
        at = &mut at[k.as_str()];
    }
    if let Some(m) = at.as_object_mut() {
        if value == json!({ MISSING: true }) {
            m.remove(last);
        } else {
            m.insert(last.clone(), value);
        }
    }
}

/// How a record shows a key one side didn't have.
pub(super) const MISSING: &str = "__missing";

/// `base`, `ours`, `theirs` (a JSON file as the computers last agreed, here, there) as one: what only one side changed
/// is taken; what both changed differently is a clash at its keys — `ours` shown when `ours_wins`, else `theirs`.
pub(super) fn merge_json(base: &Value, ours: &Value, theirs: &Value, ours_wins: bool) -> (Value, Vec<(Vec<String>, Value, Value)>) {
    fn go(b: Option<&Value>, o: Option<&Value>, t: Option<&Value>, ours_wins: bool, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Value, Value)>) -> Option<Value> {
        if o == t {
            return o.cloned();
        }
        if o == b {
            return t.cloned();
        }
        if t == b {
            return o.cloned();
        }
        if let (Some(Value::Object(om)), Some(Value::Object(tm))) = (o, t) {
            let bm = b.and_then(Value::as_object);
            let keys: BTreeSet<&String> = om.keys().chain(tm.keys()).collect();
            let mut m = serde_json::Map::new();
            for k in keys {
                path.push(k.clone());
                if let Some(v) = go(bm.and_then(|x| x.get(k)), om.get(k), tm.get(k), ours_wins, path, out) {
                    m.insert(k.clone(), v);
                }
                path.pop();
            }
            return Some(Value::Object(m));
        }
        let shown = |x: Option<&Value>| x.cloned().unwrap_or_else(|| json!({ MISSING: true }));
        out.push((path.clone(), shown(o), shown(t)));
        if ours_wins { o.cloned() } else { t.cloned() }
    }
    let mut out = vec![];
    let v = go(Some(base), Some(ours), Some(theirs), ours_wins, &mut vec![], &mut out).unwrap_or(Value::Null);
    (v, out)
}

use std::collections::BTreeSet;

/// What a file of the backup is, in words: a thread's profile, a client, a call's file, or its path.
pub(super) fn title_of(logical: &str, doc: Option<&Value>) -> String {
    let name = doc.and_then(|d| d["name"].as_str().or(d["title"].as_str())).map(str::to_owned);
    let parts: Vec<&str> = logical.split('/').collect();
    match parts.as_slice() {
        ["data", "projects", _, "profile.json"] => format!("Thread “{}”", name.unwrap_or_else(|| parts[2].to_string())),
        ["data", "projects", "clients.json"] => "Clients".into(),
        ["data", "calls", call, ..] => format!("Call “{call}” · {}", parts.last().unwrap_or(&"")),
        ["data", ".echo", f] => format!("Echo's {f}"),
        _ => logical.split_once('/').map_or(logical.to_string(), |(_, r)| r.to_string()),
    }
}

// ── a merged JSON file in the order its keys were in ───────────────────────────────────────────

/// A JSON document's objects with their keys in the order the text has them (serde_json's `Map` sorts them).
pub(super) enum Ordered {
    Object(Vec<(String, Ordered)>),
    Array(Vec<Ordered>),
    Other,
}

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> std::result::Result<Ordered, A::Error> {
                let mut v = vec![];
                while let Some((k, x)) = m.next_entry::<String, Ordered>()? {
                    v.push((k, x));
                }
                Ok(Ordered::Object(v))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> std::result::Result<Ordered, A::Error> {
                let mut v = vec![];
                while let Some(x) = s.next_element::<Ordered>()? {
                    v.push(x);
                }
                Ok(Ordered::Array(v))
            }
            fn visit_bool<E>(self, _: bool) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Other)
            }
            fn visit_i64<E>(self, _: i64) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Other)
            }
            fn visit_u64<E>(self, _: u64) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Other)
            }
            fn visit_f64<E>(self, _: f64) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Other)
            }
            fn visit_str<E>(self, _: &str) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Other)
            }
            fn visit_unit<E>(self) -> std::result::Result<Ordered, E> {
                Ok(Ordered::Other)
            }
        }
        d.deserialize_any(V)
    }
}

impl Ordered {
    fn key(&self, k: &str) -> Option<&Ordered> {
        match self {
            Ordered::Object(v) => v.iter().find(|(x, _)| x == k).map(|(_, o)| o),
            _ => None,
        }
    }
    fn keys(&self) -> Vec<&str> {
        match self {
            Ordered::Object(v) => v.iter().map(|(k, _)| k.as_str()).collect(),
            _ => vec![],
        }
    }
    fn item(&self, i: usize) -> Option<&Ordered> {
        match self {
            Ordered::Array(v) => v.get(i),
            _ => None,
        }
    }
}

/// `v` as pretty JSON (two spaces, as Echo writes its files), each object's keys in `first`'s order, then `second`'s,
/// then any other as sorted.
pub(super) fn pretty_in_order(v: &Value, first: Option<&Ordered>, second: Option<&Ordered>) -> String {
    fn go(v: &Value, a: Option<&Ordered>, b: Option<&Ordered>, depth: usize, out: &mut String) {
        let pad = |n: usize| "  ".repeat(n);
        match v {
            Value::Object(m) if !m.is_empty() => {
                let mut order: Vec<&str> = vec![];
                for k in a.map(Ordered::keys).unwrap_or_default().into_iter().chain(b.map(Ordered::keys).unwrap_or_default()).chain(m.keys().map(String::as_str)) {
                    if m.contains_key(k) && !order.contains(&k) {
                        order.push(k);
                    }
                }
                out.push_str("{\n");
                for (i, k) in order.iter().enumerate() {
                    out.push_str(&pad(depth + 1));
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push_str(": ");
                    go(&m[*k], a.and_then(|o| o.key(k)), b.and_then(|o| o.key(k)), depth + 1, out);
                    out.push_str(if i + 1 < order.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(depth));
                out.push('}');
            }
            Value::Array(xs) if !xs.is_empty() => {
                out.push_str("[\n");
                for (i, x) in xs.iter().enumerate() {
                    out.push_str(&pad(depth + 1));
                    go(x, a.and_then(|o| o.item(i)), b.and_then(|o| o.item(i)), depth + 1, out);
                    out.push_str(if i + 1 < xs.len() { ",\n" } else { "\n" });
                }
                out.push_str(&pad(depth));
                out.push(']');
            }
            x => out.push_str(&serde_json::to_string(x).unwrap_or_default()),
        }
    }
    let mut out = String::new();
    go(v, first, second, 0, &mut out);
    out
}

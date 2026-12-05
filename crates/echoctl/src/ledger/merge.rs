//! Two copies of a thread's work log made on two computers since they last agreed, as one (the backup's sync,
//! `backup::sync`). The log only ever grows by appends, so the lines both start with are what they agreed on; after
//! them come the other computer's lines, then this computer's it lacks. A node this computer created under an id the
//! other one gave its own node too (both counted the same next `T044`) is given the next free id of its kind, and every
//! event of this computer's that names it follows.

use super::*;

/// Where an event names a node of its own thread: its `id` (a create), `node`, `parent`, `into`, `depends_on`, and the
/// same inside `fields` and `set`. (A link's `target` names a node of another thread; `undo`'s, an event.)
const NODE_FIELDS: [&str; 5] = ["id", "node", "parent", "into", "depends_on"];

/// Rename the nodes `to` names wherever `e` names a node of its own thread (`NODE_FIELDS`).
fn rename_nodes(e: &mut Value, to: &BTreeMap<String, String>) {
    fn one(v: &mut Value, to: &BTreeMap<String, String>) {
        match v {
            Value::String(s) => {
                if let Some(n) = to.get(s.as_str()) {
                    *s = n.clone();
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| one(x, to)),
            _ => {}
        }
    }
    for scope in [None, Some("fields"), Some("set")] {
        let m = match scope {
            None => e.as_object_mut(),
            Some(k) => e.get_mut(k).and_then(Value::as_object_mut),
        };
        if let Some(m) = m {
            for f in NODE_FIELDS.iter().filter(|f| scope.is_none() || **f != "id") {
                if let Some(v) = m.get_mut(*f) {
                    one(v, to);
                }
            }
        }
    }
}

/// A field of one node the user set on both computers to different values since they last agreed: the user decides
/// (`backup::conflicts`). Meanwhile the log shows the main computer's.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldClash {
    pub node: String,
    pub field: String,
    pub ours: Value,
    pub theirs: Value,
}

/// `theirs` and `ours` as one log, with the fields both set differently (`FieldClash`): `ours_wins` (this computer is
/// the main one) keeps this computer's edit last, else this computer's edit of that field leaves the log (kept in the
/// clash, for the user's choice). None when they can't be one log (they don't start alike; or a node this computer
/// made must be renamed and is already linked from another thread, whose log would still name the old id).
pub fn merge_logs(theirs: &str, ours: &str, ours_wins: bool) -> Option<(String, Vec<FieldClash>)> {
    let t: Vec<&str> = theirs.lines().filter(|l| !l.trim().is_empty()).collect();
    let o: Vec<&str> = ours.lines().filter(|l| !l.trim().is_empty()).collect();
    let common = t.iter().zip(&o).take_while(|(a, b)| a == b).count();
    if common == 0 && !t.is_empty() && !o.is_empty() {
        return None;
    }
    // Ids the other log already gives, by kind, and the node each of its creates made (by the create's mid).
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let mut made_by: BTreeMap<String, String> = BTreeMap::new();
    for l in &t {
        let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
        if e["type"] == "create" {
            if let (Some(id), Some(k)) = (e["id"].as_str(), e["kind"].as_str()) {
                taken.insert(id.to_string());
                *count.entry(k.to_string()).or_default() += 1;
                if let Some(m) = e["mid"].as_str() {
                    made_by.insert(m.to_string(), id.to_string());
                }
            }
        }
    }
    // This computer's events since the two agreed: a create the other made too (the same mid: the same evidence) is
    // that node; another under a taken id gets the next free one of its kind.
    let mut renamed: BTreeMap<String, String> = BTreeMap::new();
    let mut events: Vec<Result<Value, &str>> = vec![];
    for l in &o[common..] {
        let Ok(e) = serde_json::from_str::<Value>(l) else {
            events.push(Err(*l));
            continue;
        };
        if e["type"] == "create" {
            if let (Some(id), Some(k)) = (e["id"].as_str(), e["kind"].as_str()) {
                if let Some(theirs_id) = e["mid"].as_str().and_then(|m| made_by.get(m)) {
                    if theirs_id != id {
                        renamed.insert(id.to_string(), theirs_id.clone());
                    }
                    continue;
                }
                let c = count.entry(k.to_string()).or_default();
                *c += 1;
                if taken.contains(id) {
                    let mut n = *c;
                    while taken.contains(&new_id(k, n)) {
                        n += 1;
                    }
                    renamed.insert(id.to_string(), new_id(k, n));
                }
                taken.insert(renamed.get(id).cloned().unwrap_or_else(|| id.to_string()));
            }
        }
        events.push(Ok(e));
    }
    // A renamed node linked to another thread: that thread's log names it by its old id.
    let linked = events.iter().flatten().any(|e| e["type"] == "human" && (e["op"] == "xref" || e["op"] == "unxref") && e["node"].as_str().is_some_and(|n| renamed.contains_key(n)));
    if linked {
        return None;
    }
    // The fields the other computer's events since then set, by node: the last value of each.
    let mut theirs_set: BTreeMap<(String, String), Value> = BTreeMap::new();
    for l in &t[common..] {
        let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
        if let (true, Some(node), Some(set)) = (e["type"] == "human" && e["op"] == "edit", e["node"].as_str(), e["set"].as_object()) {
            for (f, v) in set {
                theirs_set.insert((node.to_string(), f.clone()), v.clone());
            }
        }
    }
    // This computer's last value of each field it set since, by node (its events renamed first): a clash only where the
    // two last values differ.
    let mut ours_last: BTreeMap<(String, String), Value> = BTreeMap::new();
    for e in events.iter_mut().flatten() {
        rename_nodes(e, &renamed);
        if let (true, Some(node), Some(set)) = (e["type"] == "human" && e["op"] == "edit", e["node"].as_str(), e["set"].as_object()) {
            for (f, v) in set {
                ours_last.insert((node.to_string(), f.clone()), v.clone());
            }
        }
    }
    let clashes: BTreeMap<(String, String), FieldClash> = ours_last
        .iter()
        .filter_map(|(k, o)| theirs_set.get(k).filter(|t| *t != o).map(|t| (k.clone(), FieldClash { node: k.0.clone(), field: k.1.clone(), ours: o.clone(), theirs: t.clone() })))
        .collect();
    let have: BTreeSet<&str> = t.iter().copied().collect();
    let mut out: Vec<String> = t.iter().map(|l| l.to_string()).collect();
    for e in events {
        let line = match e {
            Ok(mut v) => {
                // Not the main computer: its edits of a field that clashes leave the log (the clash keeps its value).
                if !ours_wins && v["type"] == "human" && v["op"] == "edit" {
                    let node = v["node"].as_str().unwrap_or("").to_string();
                    if let Some(set) = v["set"].as_object_mut() {
                        set.retain(|f, _| !clashes.contains_key(&(node.clone(), f.clone())));
                        if set.is_empty() {
                            continue;
                        }
                    }
                }
                v.to_string()
            }
            Err(l) => l.to_string(),
        };
        // What the other log has already, as it is (renamed first: the same line may name another node).
        if !have.contains(line.as_str()) && !out[t.len()..].contains(&line) {
            out.push(line);
        }
    }
    Some((format!("{}\n", out.join("\n")), clashes.into_values().collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(l: &Ledger) -> String {
        fs::read_to_string(l.dir.join("events.jsonl")).unwrap()
    }

    #[test]
    fn two_computers_adding_and_editing_work_in_one_thread_keep_both_and_their_new_items_get_ids_of_their_own() {
        let (_env, _root) = crate::paths::testenv::folders("ledger-merge");
        let p = crate::projects::create("Aurora", None, None).unwrap();
        let l = Ledger::of(&p.id).unwrap();
        ensure_first_epic(&l).unwrap();
        let story = human_event(&p.id, &json!({"op": "create", "kind": "story", "title": "Single sign-on", "parent": "E01", "ac": ["SAML works", "Users can log in"]})).unwrap();
        let s_id = story["id"].as_str().unwrap().to_string();
        let shared = human_event(&p.id, &json!({"op": "create", "kind": "task", "title": "Send the SAML config", "parent": s_id, "internal_owner": "Me"})).unwrap();
        let shared_id = shared["id"].as_str().unwrap().to_string();
        let base = lines(&l);
        // The main computer adds a task.
        human_event(&p.id, &json!({"op": "create", "kind": "task", "title": "Book the workshop", "parent": s_id, "internal_owner": "Me"})).unwrap();
        let theirs = lines(&l);
        // The laptop, from the same start, adds a task of its own (the same next id), marks the shared one done and
        // writes a note on its new one.
        fs::write(l.dir.join("events.jsonl"), &base).unwrap();
        let mine = human_event(&p.id, &json!({"op": "create", "kind": "task", "title": "Draft the data-flow diagram", "parent": s_id, "internal_owner": "Me"})).unwrap();
        let mine_id = mine["id"].as_str().unwrap().to_string();
        human_event(&p.id, &json!({"op": "edit", "node": shared_id, "set": {"state": "done"}})).unwrap();
        human_event(&p.id, &json!({"op": "edit", "node": mine_id, "set": {"due": "2026-12-12"}})).unwrap();
        let ours = lines(&l);
        let merged = merge_logs(&theirs, &ours, false).unwrap().0;
        assert!(merged.starts_with(&theirs), "the other computer's log as it was, then this one's");
        fs::write(l.dir.join("events.jsonl"), &merged).unwrap();
        let tree = fold(&l).unwrap();
        let titled = |t: &str| tree.nodes.values().find(|n| n.title == t).unwrap_or_else(|| panic!("{t} in the merged work"));
        let (workshop, diagram) = (titled("Book the workshop"), titled("Draft the data-flow diagram"));
        assert_ne!(workshop.id, diagram.id, "each new task has an id of its own");
        assert_eq!(workshop.id, mine_id, "the log merged into keeps the ids it gave");
        assert_eq!(diagram.due.as_deref(), Some("2026-12-12"), "the laptop's edit follows its task's new id");
        assert_eq!(titled("Send the SAML config").state, "done", "the laptop's edit of a shared task");
        // Merging again, or the other way round once agreed, adds nothing.
        assert_eq!(merge_logs(&merged, &merged, false).unwrap().0, merged);
        assert_eq!(merge_logs(&merged, &theirs, false).unwrap().0, merged);
        // The next task made after the merge takes the next free id.
        let next = human_event(&p.id, &json!({"op": "create", "kind": "task", "title": "Run the pilot", "parent": s_id, "internal_owner": "Me"})).unwrap();
        assert!(tree.nodes.get(next["id"].as_str().unwrap()).is_none(), "{next}");
    }

    #[test]
    fn only_this_threads_node_fields_are_renamed_and_a_renamed_node_linked_to_another_thread_isnt_merged() {
        let base = r#"{"type":"create","id":"E01","kind":"epic","mid":"e"}"#;
        let theirs = format!("{base}
{}
", r#"{"type":"create","id":"T001","kind":"task","mid":"a","fields":{"parent":"E01","title":"T001"}}"#);
        let ours = [
            base,
            r#"{"type":"create","id":"T001","kind":"task","mid":"b","fields":{"parent":"E01","title":"T001"}}"#,
            r#"{"type":"human","op":"edit","node":"T001","set":{"due":"2026-12-12"},"note":"T001","target":"T001"}"#,
        ]
        .join("
");
        let m = merge_logs(&theirs, &ours, true).unwrap().0;
        let last: Vec<Value> = m.lines().skip(2).map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!((last[0]["id"].as_str(), last[0]["fields"]["title"].as_str()), (Some("T002"), Some("T001")), "the id, not a title that happens to read alike");
        assert_eq!((last[1]["node"].as_str(), last[1]["note"].as_str(), last[1]["target"].as_str()), (Some("T002"), Some("T001"), Some("T001")));
        // The same create on both (the same evidence, the same mid): one node, this computer's events follow it.
        let same = format!("{base}
{}
{}", r#"{"type":"create","id":"T002","kind":"task","mid":"a"}"#, r#"{"type":"human","op":"edit","node":"T002","set":{"state":"done"}}"#);
        let m2 = merge_logs(&theirs, &same, true).unwrap().0;
        assert_eq!(m2.lines().count(), 3, "{m2}");
        assert!(m2.lines().last().unwrap().contains(r#""node":"T001""#), "{m2}");
        // Linked from another thread under its old id: not merged.
        let linked = format!("{ours}
{}", r#"{"type":"human","op":"xref","node":"T001","thread":"globex","target":"T009"}"#);
        assert_eq!(merge_logs(&theirs, &linked, true), None);
    }

    #[test]
    fn a_field_set_differently_on_both_is_a_clash_and_the_main_computers_value_shows() {
        let base = r#"{"type":"create","id":"T001","kind":"task","mid":"a"}"#;
        let theirs = format!("{base}\n{}\n", r#"{"type":"human","op":"edit","node":"T001","set":{"due":"2026-12-10","state":"progress"},"mid":"x"}"#);
        let ours = format!("{base}\n{}\n", r#"{"type":"human","op":"edit","node":"T001","set":{"due":"2026-12-12","title":"Renamed"},"mid":"y"}"#);
        // This computer isn't the main one: its due date leaves the log, its title stays; the clash keeps both.
        let (m, c) = merge_logs(&theirs, &ours, false).unwrap();
        assert_eq!(c, vec![FieldClash { node: "T001".into(), field: "due".into(), ours: json!("2026-12-12"), theirs: json!("2026-12-10") }]);
        assert!(m.lines().last().unwrap().contains(r#""set":{"title":"Renamed"}"#), "{m}");
        // It is the main one: its edit stays, last.
        let (m, c) = merge_logs(&theirs, &ours, true).unwrap();
        assert_eq!(c.len(), 1);
        assert!(m.lines().last().unwrap().contains("2026-12-12"), "{m}");
        // This computer set it twice, the second time to the other's value: no clash.
    let twice = format!("{base}\n{}\n{}\n", r#"{"type":"human","op":"edit","node":"T001","set":{"due":"2026-12-01"},"mid":"p"}"#, r#"{"type":"human","op":"edit","node":"T001","set":{"due":"2026-12-10"},"mid":"q"}"#);
    assert!(merge_logs(&theirs, &twice, false).unwrap().1.is_empty());
    // The same value on both: no clash.
        let same = format!("{base}\n{}\n", r#"{"type":"human","op":"edit","node":"T001","set":{"due":"2026-12-10"},"mid":"z"}"#);
        assert!(merge_logs(&theirs, &same, false).unwrap().1.is_empty());
    }

    #[test]
    fn two_logs_that_dont_start_alike_are_not_merged() {
        assert_eq!(merge_logs("{\"a\":1}\n", "{\"b\":1}\n", true), None);
        assert_eq!(merge_logs("", "{\"b\":1}\n", true).map(|m| m.0).as_deref(), Some("{\"b\":1}\n"));
        assert_eq!(merge_logs("{\"a\":1}\n{\"c\":1}\n", "{\"a\":1}\n", true).map(|m| m.0).as_deref(), Some("{\"a\":1}\n{\"c\":1}\n"));
    }
}

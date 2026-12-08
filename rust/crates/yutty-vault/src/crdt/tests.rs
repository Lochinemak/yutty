use proptest::prelude::*;
use serde_json::{Map, Value, json};

use super::model::*;
use super::*;
use crate::json::js_eq;

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn same(a: &State, b: &State) -> bool {
    js_eq(&state_to_local_json(a), &state_to_local_json(b))
}

fn upsert(c: &str, id: &str, v: Value, pos: Option<i64>) -> Mutation {
    Mutation::EntityUpsert { collection: c.into(), entity_id: id.into(), value: obj(v), position: pos.map(Value::from) }
}

fn path(p: &str) -> Vec<String> {
    p.split('/').map(String::from).collect()
}

const T: i64 = 1_700_000_000_000;

#[test]
fn spec_example_allocates_counters_like_the_desktop() {
    let p = obj(json!({
        "hosts": [{"id": "h1", "label": "A", "port": 22}],
        "customGroups": ["prod"],
        "settings": {"terminal": {"fontSize": 14}}
    }));
    let s = apply_batch(&State::default(), "dev-a", T, &snapshot_mutations(&p).unwrap()).unwrap();
    assert_eq!(s.vector["dev-a"], 7);
    let o = &s.dot_origins["dev-a"];
    assert_eq!(o[0], r#"["entity-field","hosts","h1","label"]"#);
    assert_eq!(o[1], r#"["entity-field","hosts","h1","port"]"#);
    assert_eq!(o[2], r#"["entity-position","hosts","h1"]"#);
    assert_eq!(o[3], r#"["entity-presence","hosts","h1"]"#);
    assert_eq!(o[4], r#"["string-entry-position","customGroups","prod"]"#);
    assert_eq!(o[5], r#"["string-entry-presence","customGroups","prod"]"#);
    assert_eq!(o[6], r#"["setting","terminal","fontSize"]"#);
    assert_eq!(s.hlc, Hlc { wall: T as u64, logical: 6 });

    let payload = build_payload(&s, T, true).unwrap();
    assert_eq!(payload["hosts"], json!([{"id": "h1", "label": "A", "port": 22}]));
    assert_eq!(payload["settings"], json!({"terminal": {"fontSize": 14}}));
    let label = &payload["convergentSync"]["state"]["collections"]["hosts"]["entities"]["h1"]["fields"]["label"];
    assert_eq!(label["candidates"][0]["materialized"], json!(true));
    let back = read_payload_state(&payload).unwrap();
    assert!(same(&s, &back));
    // Fully inline is equally readable.
    let inline = build_payload(&s, T, false).unwrap();
    assert!(same(&s, &read_payload_state(&inline).unwrap()));
}

#[test]
fn tampered_snapshot_is_rejected() {
    let p = obj(json!({"hosts": [{"id": "h1", "label": "A"}, {"id": "h2", "label": "B"}]}));
    let s = apply_batch(&State::default(), "d", T, &snapshot_mutations(&p).unwrap()).unwrap();
    let mut payload = build_payload(&s, T, false).unwrap();
    payload["hosts"].as_array_mut().unwrap().swap(0, 1);
    assert!(read_payload_state(&payload).is_err());
    let mut payload = build_payload(&s, T, false).unwrap();
    payload["hosts"][0]["lastConnectedAt"] = json!(5);
    assert!(read_payload_state(&payload).is_err());
    // Unchecked members are free.
    let mut payload = build_payload(&s, T, false).unwrap();
    payload.insert("aiSessions".into(), json!([1]));
    payload.insert("customGroups".into(), json!([5]));
    assert!(read_payload_state(&payload).is_ok());
}

#[test]
fn compacting_a_non_winner_is_refused_by_construction() {
    // Two concurrent writes; only the winner may be compacted.
    let base = apply_batch(&State::default(), "a", T, &[upsert("hosts", "h", json!({"x": 1}), Some(0))]).unwrap();
    let l = apply_batch(&base, "a", T + 1, &[Mutation::EntityFieldSet { collection: "hosts".into(), entity_id: "h".into(), field: "x".into(), value: json!(2) }]).unwrap();
    let r = apply_batch(&base, "b", T + 2, &[Mutation::EntityFieldSet { collection: "hosts".into(), entity_id: "h".into(), field: "x".into(), value: json!(3) }]).unwrap();
    let m = merge_states(&l, &r).unwrap();
    let payload = build_payload(&m, T, true).unwrap();
    let cands = payload["convergentSync"]["state"]["collections"]["hosts"]["entities"]["h"]["fields"]["x"]["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 2);
    let compacted: Vec<_> = cands.iter().filter(|c| c.get("materialized").is_some()).collect();
    assert_eq!(compacted.len(), 1);
    assert_eq!(compacted[0]["dot"]["deviceId"], json!("b"));
    assert_eq!(payload["hosts"][0]["x"], json!(3));
    assert!(same(&m, &read_payload_state(&payload).unwrap()));
}

#[test]
fn concurrent_delete_vs_edit_keeps_the_edit() {
    let base = apply_batch(&State::default(), "a", T, &[upsert("hosts", "h", json!({"label": "x"}), Some(0))]).unwrap();
    let del = apply_batch(&base, "a", T + 100, &[Mutation::EntityDelete { collection: "hosts".into(), entity_id: "h".into() }]).unwrap();
    let edit = apply_batch(&base, "b", T + 1, &[upsert("hosts", "h", json!({"label": "y"}), Some(0))]).unwrap();
    let m = merge_states(&del, &edit).unwrap();
    let p = materialize_payload(&m, 0).unwrap();
    assert_eq!(p["hosts"], json!([{"id": "h", "label": "y"}]));
    assert!(m.collections["hosts"]["h"].presence.as_ref().unwrap().conflicted());

    // A no-op upsert does not refresh presence, so the delete wins.
    let noop = apply_batch(&base, "b", T + 1, &[upsert("hosts", "h", json!({"label": "x"}), Some(0))]).unwrap();
    assert!(same(&noop, &base));
    let m = merge_states(&del, &noop).unwrap();
    assert_eq!(materialize_payload(&m, 0).unwrap()["hosts"], json!([]));
}

#[test]
fn upsert_tombstones_missing_fields() {
    let base = apply_batch(&State::default(), "a", T, &[upsert("hosts", "h", json!({"a": 1, "unknown": true}), None)]).unwrap();
    let next = apply_batch(&base, "a", T, &[upsert("hosts", "h", json!({"a": 1}), None)]).unwrap();
    assert_eq!(materialize_payload(&next, 0).unwrap()["hosts"], json!([{"id": "h", "a": 1}]));
}

#[test]
fn settings_keep_paths_prefix_free() {
    let s = apply_batch(
        &State::default(),
        "a",
        T,
        &[
            Mutation::SettingSet { path: path("terminal"), value: json!(["x"]) },
            Mutation::SettingSet { path: path("terminal/fontSize"), value: json!(14) },
        ],
    )
    .unwrap();
    assert_eq!(materialize_payload(&s, 0).unwrap()["settings"], json!({"terminal": {"fontSize": 14}}));
    let s = apply_batch(&s, "a", T, &[Mutation::SettingDelete { path: path("terminal") }]).unwrap();
    assert!(materialize_payload(&s, 0).unwrap().get("settings").is_none());
}

#[test]
fn concurrent_prefix_paths_pick_the_newest() {
    let base = State::default();
    let a = apply_batch(&base, "a", 100, &[Mutation::SettingSet { path: path("terminal"), value: json!("atomic") }]).unwrap();
    let z = apply_batch(
        &base,
        "z",
        100,
        &[
            Mutation::SettingSet { path: path("terminal/fontSize"), value: json!(14) },
            Mutation::SettingSet { path: path("terminal/fontFamily"), value: json!("Mono") },
        ],
    )
    .unwrap();
    let m = merge_states(&a, &z).unwrap();
    assert_eq!(materialize_payload(&m, 0).unwrap()["settings"], json!({"terminal": {"fontFamily": "Mono", "fontSize": 14}}));
}

#[test]
fn positions_order_numbers_then_strings_then_missing() {
    let ms = vec![
        upsert("hosts", "a", json!({}), Some(10)),
        Mutation::EntityUpsert { collection: "hosts".into(), entity_id: "b".into(), value: Map::new(), position: Some(json!("a")) },
        upsert("hosts", "c", json!({}), Some(2)),
        upsert("hosts", "d", json!({}), None),
        upsert("hosts", "e", json!({}), Some(2)),
        Mutation::EntityUpsert { collection: "hosts".into(), entity_id: "f".into(), value: Map::new(), position: Some(json!(-0.5)) },
    ];
    let s = apply_batch(&State::default(), "x", T, &ms).unwrap();
    let ids: Vec<_> = materialize_payload(&s, 0).unwrap()["hosts"].as_array().unwrap().iter().map(|h| h["id"].clone()).collect();
    assert_eq!(ids, vec![json!("f"), json!("c"), json!("e"), json!("a"), json!("b"), json!("d")]);
}

#[test]
fn lineage_forks_are_refused() {
    let a = apply_batch(&State::default(), "d", T, &[Mutation::SettingSet { path: path("x"), value: json!(1) }]).unwrap();
    let b = apply_batch(&State::default(), "d", T, &[Mutation::SettingSet { path: path("y"), value: json!(1) }]).unwrap();
    assert!(merge_states(&a, &b).unwrap_err().is_lineage_break());
    let c = apply_batch(&State::default(), "d", T, &[Mutation::SettingSet { path: path("x"), value: json!(2) }]).unwrap();
    assert!(matches!(merge_states(&a, &c), Err(CrdtError::ConflictingPayload(_))));
}

#[test]
fn validation_catches_a_removed_register() {
    let s = apply_batch(&State::default(), "d", T, &[Mutation::SettingSet { path: path("x"), value: json!(1) }, Mutation::SettingSet { path: path("y"), value: json!(1) }]).unwrap();
    let mut broken = s.clone();
    broken.settings.remove("/x");
    assert!(validate(&broken).is_err());
    let mut inflated = s.clone();
    *inflated.vector.get_mut("d").unwrap() += 1;
    inflated.dot_origins.get_mut("d").unwrap().push(r#"["setting","x"]"#.into());
    assert!(validate(&inflated).is_err());
}

#[test]
fn diff_omitted_collections_are_unknown() {
    let base = obj(json!({"hosts": [{"id": "h", "label": "x"}], "keys": [{"id": "k"}], "settings": {"a": 1}}));
    let s = apply_batch(&State::default(), "a", T, &snapshot_mutations(&base).unwrap()).unwrap();
    let m = materialize_payload(&s, 0).unwrap();
    // Only hosts is managed here; keys and settings are omitted.
    let next = obj(json!({"hosts": [{"id": "h", "label": "y"}]}));
    let s2 = apply_batch(&s, "b", T + 1, &diff_snapshots(&m, &next)).unwrap();
    let p = materialize_payload(&s2, 0).unwrap();
    assert_eq!(p["keys"], json!([{"id": "k"}]));
    assert_eq!(p["settings"], json!({"a": 1}));
    assert_eq!(p["hosts"], json!([{"id": "h", "label": "y"}]));
    // An empty array is authoritative.
    let s3 = apply_batch(&s2, "b", T + 2, &diff_snapshots(&p, &obj(json!({"keys": []})))).unwrap();
    assert_eq!(materialize_payload(&s3, 0).unwrap()["keys"], json!([]));
}

#[test]
fn local_form_round_trips() {
    let p = obj(json!({"hosts": [{"id": "h", "n": [1, {"z": null}]}], "noteGroups": ["g"], "settings": {"a": {}, "b": {"c": null}}}));
    let s = apply_batch(&State::default(), "a", T, &snapshot_mutations(&p).unwrap()).unwrap();
    let back = read_local_state(&state_to_local_json(&s)).unwrap();
    assert!(same(&s, &back));
    assert_eq!(materialize_payload(&back, 0).unwrap()["settings"], json!({"a": {}, "b": {"c": null}}));
}

// ------------------------------------------------------------- properties

#[derive(Debug, Clone)]
enum Op {
    Upsert(u8, u8, Option<u8>),
    Field(u8, u8, u8),
    FieldDel(u8, u8),
    Delete(u8),
    Setting(u8, u8),
    SettingDel(u8),
    Add(u8, Option<u8>),
    Remove(u8),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0..4u8, 0..3u8, proptest::option::of(0..4u8)).prop_map(|(a, b, c)| Op::Upsert(a, b, c)),
        (0..4u8, 0..3u8, 0..3u8).prop_map(|(a, b, c)| Op::Field(a, b, c)),
        (0..4u8, 0..3u8).prop_map(|(a, b)| Op::FieldDel(a, b)),
        (0..4u8).prop_map(Op::Delete),
        (0..5u8, 0..3u8).prop_map(|(a, b)| Op::Setting(a, b)),
        (0..5u8).prop_map(Op::SettingDel),
        (0..3u8, proptest::option::of(0..3u8)).prop_map(|(a, b)| Op::Add(a, b)),
        (0..3u8).prop_map(Op::Remove),
    ]
}

const PATHS: [&str; 5] = ["t", "t/size", "t/font", "u", "\u{1F600}/~x"];
const IDS: [&str; 4] = ["h1", "h2", "__proto__", "\u{FF61}"];
const FIELDS: [&str; 3] = ["label", "port", "z"];

fn to_mutation(op: &Op) -> Mutation {
    let c = "hosts".to_string();
    match *op {
        Op::Upsert(e, v, p) => Mutation::EntityUpsert {
            collection: c,
            entity_id: IDS[e as usize].into(),
            value: obj(json!({"label": v, "port": 22})),
            position: p.map(Value::from),
        },
        Op::Field(e, f, v) => Mutation::EntityFieldSet { collection: c, entity_id: IDS[e as usize].into(), field: FIELDS[f as usize].into(), value: json!(v) },
        Op::FieldDel(e, f) => Mutation::EntityFieldDelete { collection: c, entity_id: IDS[e as usize].into(), field: FIELDS[f as usize].into() },
        Op::Delete(e) => Mutation::EntityDelete { collection: c, entity_id: IDS[e as usize].into() },
        Op::Setting(p, v) => Mutation::SettingSet { path: path(PATHS[p as usize]), value: json!(v) },
        Op::SettingDel(p) => Mutation::SettingDelete { path: path(PATHS[p as usize]) },
        Op::Add(s, p) => Mutation::StringEntryAdd { collection: "customGroups".into(), value: format!("g{s}"), position: p.map(Value::from) },
        Op::Remove(s) => Mutation::StringEntryDelete { collection: "customGroups".into(), value: format!("g{s}") },
    }
}

/// Three replicas that each edit and occasionally sync with another.
fn replicas(steps: &[(u8, Vec<Op>, Option<u8>)]) -> Vec<State> {
    let devices = ["a", "b", "\u{1F600}"];
    let mut reps = vec![State::default(), State::default(), State::default()];
    for (i, (who, ops, sync_with)) in steps.iter().enumerate() {
        let w = *who as usize % 3;
        let ms: Vec<Mutation> = ops.iter().map(to_mutation).collect();
        reps[w] = apply_batch(&reps[w], devices[w], 1000 + (i as i64 % 4) * 10, &ms).unwrap();
        if let Some(o) = sync_with {
            let o = *o as usize % 3;
            reps[w] = merge_states(&reps[w], &reps[o]).unwrap();
        }
    }
    reps
}

fn steps() -> impl Strategy<Value = Vec<(u8, Vec<Op>, Option<u8>)>> {
    proptest::collection::vec((0..3u8, proptest::collection::vec(op(), 0..4), proptest::option::of(0..3u8)), 1..12)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, .. ProptestConfig::default() })]

    #[test]
    fn merge_is_a_join(st in steps()) {
        let r = replicas(&st);
        let (a, b, c) = (&r[0], &r[1], &r[2]);
        let ab = merge_states(a, b).unwrap();
        prop_assert!(same(&ab, &merge_states(b, a).unwrap()));
        prop_assert!(same(&merge_states(&ab, c).unwrap(), &merge_states(a, &merge_states(b, c).unwrap()).unwrap()));
        prop_assert!(same(&merge_states(a, a).unwrap(), a));
        if dominates(&ab.vector, &c.vector) {
            prop_assert!(same(&merge_states(&ab, c).unwrap(), &ab));
        }
    }

    #[test]
    fn payloads_round_trip(st in steps()) {
        let r = replicas(&st);
        let m = merge_states(&merge_states(&r[0], &r[1]).unwrap(), &r[2]).unwrap();
        for compact in [true, false] {
            let p = build_payload(&m, 5, compact).unwrap();
            let text = serde_json::to_string(&p).unwrap();
            let parsed: Map<String, Value> = serde_json::from_str(&text).unwrap();
            prop_assert!(same(&m, &read_payload_state(&parsed).unwrap()));
        }
        prop_assert!(same(&m, &read_local_state(&state_to_local_json(&m)).unwrap()));
    }

    #[test]
    fn diff_reproduces_the_target(st in steps(), edit in steps()) {
        // Applying diff(materialize(S), N) to S materializes as N (for the
        // collections N carries).
        let s = replicas(&st).remove(0);
        let target = replicas(&edit).remove(1);
        let m = materialize_payload(&s, 0).unwrap();
        let mut n = materialize_payload(&target, 0).unwrap();
        // Materialization omits empty settings, which a diff reads as
        // "unknown"; this test manages settings, so state them.
        n.entry("settings").or_insert_with(|| json!({}));
        let next = apply_batch(&s, "q", 5000, &diff_snapshots(&m, &n)).unwrap();
        let got = materialize_payload(&next, 0).unwrap();
        // Membership and content always match. Order matches only up to the
        // desktop's own rule (unchanged indexes keep their stored position),
        // so compare sorted.
        let sorted = |v: &Value| {
            let mut a: Vec<String> = v.as_array().unwrap().iter().map(|x| serde_json::to_string(x).unwrap()).collect();
            a.sort();
            a
        };
        prop_assert_eq!(sorted(&got["hosts"]), sorted(&n["hosts"]));
        prop_assert_eq!(sorted(&got["customGroups"]), sorted(&n["customGroups"]));
        // Settings match unless S holds a structure conflict (live `t` and
        // `t/size` from concurrent writers). Then one path is hidden, and a
        // diff that deletes the shown one lets the hidden ancestor show
        // again: deleting a path never touches its ancestors
        // (mutations.md §6). That is the desktop's rule too, and Yutty
        // must not differ from it.
        let live: Vec<Vec<String>> = s.settings.iter()
            .filter(|(_, r)| present(Some(r)))
            .map(|(k, _)| decode_setting_path(k).unwrap())
            .collect();
        let overlapping = live.iter().any(|a| live.iter().any(|b| a != b && b.starts_with(a)));
        if !overlapping {
            let empty = json!({});
            let got_settings = got.get("settings").unwrap_or(&empty);
            prop_assert!(js_eq(got_settings, &n["settings"]));
        }
    }
}

// ------------------------------------------------------------ robustness

fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        (-3i64..12).prop_map(Value::from),
        prop_oneof![Just(-0.0f64), Just(1.5), Just(9_007_199_254_740_992.0)].prop_map(|f| json!(f)),
        prop_oneof![Just(""), Just("/a"), Just("/a~2"), Just("hosts"), Just("d"), Just("1"), Just("materialized-winner-v1")]
            .prop_map(|s| Value::String(s.into())),
    ];
    leaf.prop_recursive(5, 64, 6, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            proptest::collection::btree_map(
                prop_oneof![
                    Just("vector"), Just("dotOrigins"), Just("hlc"), Just("collections"), Just("settings"),
                    Just("stringCollections"), Just("hosts"), Just("entities"), Just("fields"), Just("presence"),
                    Just("position"), Just("candidates"), Just("dot"), Just("context"), Just("value"), Just("tombstone"),
                    Just("materialized"), Just("deviceId"), Just("counter"), Just("wallTime"), Just("logical"),
                    Just("d"), Just("1"), Just("/a"), Just("h"), Just("customGroups"), Just("entries"),
                ]
                .prop_map(String::from),
                inner,
                0..5,
            )
            .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// Replaces one node, chosen by `pick`, somewhere inside `v`.
fn graft(v: &mut Value, pick: &mut usize, with: &Value) -> bool {
    if *pick == 0 {
        *v = with.clone();
        return true;
    }
    *pick -= 1;
    match v {
        Value::Array(a) => a.iter_mut().any(|x| graft(x, pick, with)),
        Value::Object(o) => o.values_mut().any(|x| graft(x, pick, with)),
        _ => false,
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, .. ProptestConfig::default() })]

    #[test]
    fn readers_never_panic_on_garbage(junk in arb_json()) {
        let mut p = Map::new();
        p.insert("convergentSync".into(), json!({"schemaVersion": 2, "encoding": "materialized-winner-v1", "state": junk.clone()}));
        let _ = read_payload_state(&p);
        let _ = read_local_state(&junk);
    }

    #[test]
    fn readers_never_panic_on_damaged_valid_files(st in steps(), at in 0usize..4000, junk in arb_json()) {
        let s = replicas(&st).remove(0);
        let mut p = Value::Object(build_payload(&s, 1, true).unwrap());
        let mut pick = at;
        graft(&mut p, &mut pick, &junk);
        if let Value::Object(m) = &p {
            let _ = read_payload_state(m);
        }
    }
}

//! Dev tool for conformance tests. The master password is always read from
//! the environment variable named by `--password-env`, never from argv.
//!
//!   yutty-vault-cli decrypt <file> --password-env VAR          plaintext → stdout
//!   yutty-vault-cli encrypt <plain.json> <out> --password-env VAR
//!                   [--device-id ID] [--version N] [--schema N]
//!   yutty-vault-cli crdt < requests.json                       JSON array in, JSON array out
//!
//! `crdt` requests (states are in the local replica form):
//!   {"op":"apply","state":S|null,"device":D,"now":T,"mutations":[…]}
//!   {"op":"merge","a":S,"b":S}
//!   {"op":"materialize","state":S,"syncedAt":T}
//!   {"op":"payload","state":S,"syncedAt":T,"compact":bool}
//!   {"op":"readPayload","payload":P}
//!   {"op":"diff","baseline":P,"next":P}
//!   {"op":"snapshotMutations","payload":P}
//!   {"op":"resolve","snapshot":P,"hostId":H}
//!     → {"refused":"notFound|proxy|jumpHosts|<transport>"} or the resolved connection
//!   {"op":"pull","state":S|null,"device":D,"file":"<sync file text>"|null,"password":P}
//!     → {"outcome":"merged|noFile|oldFormat","changed":bool,"state":S}, or {"error",…}
//!   {"op":"step","state":S|null,"device":D,"file":F|null,"password":P,"now":T,"allowedDeletions":K?}
//!     → {"state":S,"step":"inSync|upload|confirm|noFile|oldFormat","file"?,"deletions"?,"token"?}
//!   {"op":"s3Authorization","method":M,"uri":U,"headers":[[k,v]…],"payloadHash":H,
//!    "accessKeyId":A,"secret":K,"region":R,"amzDate":T} → the Authorization value
//!   {"op":"hostEdit","snapshot":P,"input":{…},"newId":H,"now":T}
//!     → the snapshot after Yutty's host editor saves `input`
//!   {"op":"conflicts","state":S} → [{"key","address","secret","candidates":[…]}]
//!   {"op":"resolveConflict","state":S,"device":D,"now":T,"key":K,"dot":"dev:n"} → S
//!   {"op":"moveGroup","state":S,"device":D,"now":T,"from":G,"name":N,"parent":P|null}
//!     → S after Yutty renames or moves group G
//! Each answer is {"ok":…} or {"error":"…","lineage":bool}.

use std::process::ExitCode;

use serde_json::{Value, json};
use yutty_vault::{conflicts, groups};
use yutty_vault::crdt::{self, CrdtError, Mutation, State};
use yutty_vault::envelope::{self, WriteMeta};

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let (pos, opts) = split(&args);
    let password = || -> Result<String, String> {
        let var = opts
            .get("password-env")
            .ok_or("--password-env is required")?;
        std::env::var(var).map_err(|_| format!("${var} is not set"))
    };
    match pos.first().map(String::as_str) {
        Some("decrypt") => {
            let path = pos.get(1).ok_or("decrypt <file>")?;
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            let file = envelope::parse_file(&bytes).map_err(|e| e.to_string())?;
            let plain = envelope::decrypt(&file, &password()?).map_err(|e| e.to_string())?;
            print!("{}", String::from_utf8_lossy(&plain));
            Ok(())
        }
        Some("encrypt") => {
            let (input, out) = match (pos.get(1), pos.get(2)) {
                (Some(i), Some(o)) => (i, o),
                _ => return Err("encrypt <plain.json> <out>".into()),
            };
            let plain = std::fs::read(input).map_err(|e| e.to_string())?;
            serde_json::from_slice::<serde_json::Value>(&plain)
                .map_err(|e| format!("plaintext is not JSON: {e}"))?;
            let num = |k: &str| -> Result<Option<u64>, String> {
                opts.get(k)
                    .map(|v| v.parse().map_err(|_| format!("--{k} must be a number")))
                    .transpose()
            };
            let meta = WriteMeta {
                version: num("version")?.unwrap_or(1),
                updated_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
                device_id: opts
                    .get("device-id")
                    .cloned()
                    .unwrap_or_else(|| "yutty-cli".into()),
                device_name: Some("yutty-vault-cli".into()),
                app_version: env!("CARGO_PKG_VERSION").into(),
                sync_schema_version: num("schema")?,
            };
            let file = envelope::encrypt(&plain, &password()?, meta);
            std::fs::write(out, envelope::to_bytes(&file)).map_err(|e| e.to_string())
        }
        Some("crdt") => {
            let input: Value = serde_json::from_reader(std::io::stdin()).map_err(|e| e.to_string())?;
            let reqs = input.as_array().ok_or("expected a JSON array of requests")?;
            let out: Vec<Value> = reqs
                .iter()
                .map(|r| match crdt_op(r) {
                    Ok(v) => json!({ "ok": v }),
                    Err(e) => json!({ "error": e.to_string(), "lineage": e.is_lineage_break() }),
                })
                .collect();
            print!("{}", Value::Array(out));
            Ok(())
        }
        _ => Err("usage: yutty-vault-cli <decrypt|encrypt|crdt> …".into()),
    }
}

fn split(args: &[String]) -> (Vec<String>, std::collections::HashMap<String, String>) {
    let mut pos = Vec::new();
    let mut opts = std::collections::HashMap::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if let Some(k) = a.strip_prefix("--") {
            opts.insert(k.to_string(), it.next().cloned().unwrap_or_default());
        } else {
            pos.push(a.clone());
        }
    }
    (pos, opts)
}

fn bad(m: &str) -> CrdtError {
    CrdtError::Mutation(format!("bad request: {m}"))
}

/// Runs Yutty's host editor save on a snapshot and returns the snapshot after it.
fn host_edit(r: &Value) -> Result<Value, CrdtError> {
    use yutty_vault::hosts::{self, Credential, HostInput, PasswordChange};
    let snapshot = r.get("snapshot").and_then(Value::as_object).ok_or_else(|| bad("snapshot"))?;
    let i = r.get("input").and_then(Value::as_object).ok_or_else(|| bad("input"))?;
    let s = |k: &str| i.get(k).and_then(Value::as_str).map(String::from);
    let input = HostInput {
        id: s("id"),
        label: s("label").unwrap_or_default(),
        hostname: s("hostname").unwrap_or_default(),
        port: i.get("port").and_then(Value::as_u64).unwrap_or(22) as u16,
        username: s("username").unwrap_or_default(),
        group: s("group"),
        auth_method: s("authMethod").unwrap_or_else(|| "auto".into()),
        password: match i.get("password") {
            None | Some(Value::Null) => PasswordChange::Keep,
            Some(Value::String(p)) if p.is_empty() => PasswordChange::Clear,
            Some(Value::String(p)) => PasswordChange::Set(p.clone()),
            Some(_) => return Err(bad("password")),
        },
        credential: match (s("credential").as_deref(), s("credentialId")) {
            (Some("keep") | None, _) => Credential::Keep,
            (Some("manual"), _) => Credential::Manual,
            (Some("key"), Some(id)) => Credential::Key(id),
            (Some("identity"), Some(id)) => Credential::Identity(id),
            _ => return Err(bad("credential")),
        },
        icon: match (s("iconSource"), s("iconColor")) {
            (None, None) => None,
            (src, color) => {
                use yutty_vault::host_icon::{IconColor, IconSource};
                let src = src.unwrap_or_else(|| "auto".into());
                let color = color.unwrap_or_else(|| "auto".into());
                let source = match src.split_once(':') {
                    None if src == "auto" => IconSource::Auto,
                    Some(("os", id)) => IconSource::Os(id.into()),
                    Some(("glyph", id)) => IconSource::Glyph(id.into()),
                    _ => return Err(bad("iconSource")),
                };
                let color = match color.split_once(':') {
                    None if color == "auto" => IconColor::Auto,
                    Some(("palette", id)) => IconColor::Palette(id.into()),
                    Some(("custom", hex)) => IconColor::Custom(hex.into()),
                    _ => return Err(bad("iconColor")),
                };
                Some((source, color))
            }
        },
        direct_proxy: i.get("directProxy").and_then(Value::as_bool).unwrap_or(false),
        startup_command: s("startupCommand"),
    };
    let now = r.get("now").and_then(Value::as_i64).unwrap_or(1);
    let new_id = r.get("newId").and_then(Value::as_str).unwrap_or("new-host");
    let state = crdt::apply_batch(&State::default(), "desk", now, &crdt::snapshot_mutations(snapshot)?)?;
    let (_, ms) = hosts::host_mutations(&state, &input, new_id, now + 1)?;
    let state = crdt::apply_batch(&state, "yutty", now + 1, &ms)?;
    Ok(Value::Object(crdt::materialize_payload(&state, 0)?))
}

fn crdt_op(r: &Value) -> Result<Value, CrdtError> {
    let state = |k: &str| -> Result<State, CrdtError> {
        match r.get(k) {
            None | Some(Value::Null) => Ok(State::default()),
            Some(v) => crdt::read_local_state(v),
        }
    };
    let obj = |k: &str| r.get(k).and_then(Value::as_object).ok_or_else(|| bad(k));
    let int = |k: &str| r.get(k).and_then(Value::as_i64).ok_or_else(|| bad(k));
    match r.get("op").and_then(Value::as_str).unwrap_or("") {
        "apply" => {
            let ms: Vec<Mutation> =
                serde_json::from_value(r.get("mutations").cloned().unwrap_or(Value::Null)).map_err(|e| bad(&e.to_string()))?;
            let device = r.get("device").and_then(Value::as_str).ok_or_else(|| bad("device"))?;
            let next = crdt::apply_batch(&state("state")?, device, int("now")?, &ms)?;
            Ok(crdt::state_to_local_json(&next))
        }
        "merge" => Ok(crdt::state_to_local_json(&crdt::merge_states(&state("a")?, &state("b")?)?)),
        "conflicts" => Ok(Value::Array(conflicts::conflicts(&state("state")?)?.iter().map(conflict_json).collect())),
        "resolveConflict" => {
            let text = |k: &str| r.get(k).and_then(Value::as_str).ok_or_else(|| bad(k));
            let st = state("state")?;
            let m = conflicts::resolve(&st, text("key")?, text("dot")?)?;
            Ok(crdt::state_to_local_json(&crdt::apply_batch(&st, text("device")?, int("now")?, &[m])?))
        }
        "moveGroup" => {
            let text = |k: &str| r.get(k).and_then(Value::as_str).ok_or_else(|| bad(k));
            let st = state("state")?;
            let parent = r.get("parent").and_then(Value::as_str);
            let (_, ms) = groups::move_group(&st, text("from")?, text("name")?, parent).map_err(|e| CrdtError::Mutation(e.to_string()))?;
            Ok(crdt::state_to_local_json(&crdt::apply_batch(&st, text("device")?, int("now")?, &ms)?))
        }
        "materialize" => Ok(Value::Object(crdt::materialize_payload(&state("state")?, int("syncedAt")?)?)),
        "payload" => {
            let compact = r.get("compact").and_then(Value::as_bool).unwrap_or(true);
            Ok(Value::Object(crdt::build_payload(&state("state")?, int("syncedAt")?, compact)?))
        }
        "readPayload" => Ok(crdt::state_to_local_json(&crdt::read_payload_state(obj("payload")?)?)),
        "diff" => serde_json::to_value(crdt::diff_snapshots(obj("baseline")?, obj("next")?)).map_err(|e| bad(&e.to_string())),
        "snapshotMutations" => {
            serde_json::to_value(crdt::snapshot_mutations(obj("payload")?)?).map_err(|e| bad(&e.to_string()))
        }
        "resolve" => {
            use yutty_vault::resolve::{self, ResolveError};
            let host = r.get("hostId").and_then(Value::as_str).ok_or_else(|| bad("hostId"))?;
            Ok(match resolve::resolve(obj("snapshot")?, host) {
                Err(ResolveError::NotFound) => json!({"refused": "notFound"}),
                Err(ResolveError::Proxy) => json!({"refused": "proxy"}),
                Err(ResolveError::JumpHosts) => json!({"refused": "jumpHosts"}),
                Err(ResolveError::Unsupported(t)) => json!({"refused": t}),
                Err(e) => json!({"refused": e.to_string()}),
                Ok(c) => resolved_json(&c),
            })
        }
        "route" => {
            use yutty_vault::resolve::{self, ProxyKind, ResolveError as E};
            let host = r.get("hostId").and_then(Value::as_str).ok_or_else(|| bad("hostId"))?;
            Ok(match resolve::route(obj("snapshot")?, host) {
                Err(e) => json!({"refused": match e {
                    E::NotFound => "notFound".to_string(),
                    E::Unsupported(t) => t,
                    E::ProxyMissing(_) => "proxyMissing".into(),
                    E::ProxyIdentityMissing(_) => "proxyIdentityMissing".into(),
                    E::ProxyIdentityIncomplete(_) => "proxyIdentityIncomplete".into(),
                    E::ProxyUnreadable(_) => "proxyUnreadable".into(),
                    E::ProxyIncomplete(_) => "proxyIncomplete".into(),
                    E::ProxyCommand(_) => "proxyCommand".into(),
                    E::JumpHostMissing(_) => "jumpHost".into(),
                    E::Proxy | E::JumpHosts => unreachable!("route never refuses these"),
                }}),
                Ok(route) => json!({
                    "hops": route.hops.iter().map(|h| {
                        let mut v = resolved_json(&h.resolved);
                        v["hostId"] = json!(h.host_id);
                        v
                    }).collect::<Vec<_>>(),
                    "proxy": route.proxy.map(|p| json!({
                        "type": match p.kind { ProxyKind::Http => "http", ProxyKind::Socks5 => "socks5" },
                        "host": p.host,
                        "port": p.port,
                        "username": p.username,
                        "password": p.password,
                    })),
                }),
            })
        }
        "hostEdit" => host_edit(r),
        // Host icons (docs/protocol/host-icons.md).
        "normalizeOs" => Ok(json!(yutty_vault::host_icon::normalize_os(r.get("raw").and_then(Value::as_str).unwrap_or_default()))),
        "detectOs" => {
            use yutty_vault::host_icon::{self, Detect};
            let ident = r.get("ident").and_then(Value::as_str).unwrap_or_default();
            let skip = r.get("skipProbe").and_then(Value::as_bool).unwrap_or(false);
            Ok(match host_icon::detect_plan(ident, skip) {
                Detect::Known(os) => json!({"os": os, "probed": false}),
                Detect::Nothing => json!({"os": null, "probed": false}),
                Detect::Probe => {
                    let out = r.get("probeOutput").and_then(Value::as_str);
                    json!({"os": out.and_then(host_icon::os_from_probe), "probed": true})
                }
            })
        }
        "hostIcon" => {
            use yutty_vault::host_icon::{self, IconColor};
            let a = host_icon::appearance(obj("host")?);
            let (color, custom) = match a.color {
                IconColor::Auto => (Value::Null, false),
                IconColor::Palette(p) => (json!(p), false),
                IconColor::Custom(h) => (json!(h), true),
            };
            Ok(json!({"os": a.os, "glyph": a.glyph, "color": color, "customColor": custom, "manual": a.manual, "skipProbe": a.skip_probe}))
        }
        "pull" => {
            use yutty_vault::sync::{self, PullOutcome, SyncError};
            let file = r.get("file").and_then(Value::as_str);
            let device = r.get("device").and_then(Value::as_str).ok_or_else(|| bad("device"))?;
            let pw = r.get("password").and_then(Value::as_str).ok_or_else(|| bad("password"))?;
            match sync::pull(&state("state")?, device, file.map(str::as_bytes), pw) {
                Ok((s, o)) => {
                    let (outcome, changed) = match o {
                        PullOutcome::Merged { changed } => ("merged", changed),
                        PullOutcome::NoFile => ("noFile", false),
                        PullOutcome::OldFormat => ("oldFormat", false),
                    };
                    Ok(json!({"outcome": outcome, "changed": changed, "state": crdt::state_to_local_json(&s)}))
                }
                Err(SyncError::Lineage(e)) => Err(e),
                Err(e) => Err(bad(&e.to_string())),
            }
        }
        "step" => {
            use yutty_vault::sync::{self, Step, StepMeta, SyncError};
            let file = r.get("file").and_then(Value::as_str);
            let device = r.get("device").and_then(Value::as_str).ok_or_else(|| bad("device"))?;
            let pw = r.get("password").and_then(Value::as_str).ok_or_else(|| bad("password"))?;
            let fail = |e: SyncError| match e {
                SyncError::Lineage(e) => e,
                e @ SyncError::RolledBack { .. } => bad(&format!("rolledBack: {e}")),
                e => bad(&e.to_string()),
            };
            let remote = sync::open_remote(file.map(str::as_bytes), pw).map_err(fail)?;
            let meta = StepMeta {
                device_name: Some("Yutty conformance"),
                app_version: "Yutty test",
                now_ms: int("now")?,
                allowed_deletions: r.get("allowedDeletions").and_then(Value::as_str),
            };
            let (s, step) = sync::step(&state("state")?, device, &remote, pw, &meta).map_err(fail)?;
            let mut out = json!({"state": crdt::state_to_local_json(&s)});
            let list = |d: &[sync::Deletion]| -> Value {
                d.iter().map(|d| json!({"collection": d.collection, "id": d.id, "label": d.label})).collect()
            };
            match step {
                Step::InSync => out["step"] = json!("inSync"),
                Step::NoFile => out["step"] = json!("noFile"),
                Step::OldFormat => out["step"] = json!("oldFormat"),
                Step::Upload { bytes, deletions } => {
                    out["step"] = json!("upload");
                    out["file"] = json!(String::from_utf8(bytes).map_err(|e| bad(&e.to_string()))?);
                    out["deletions"] = list(&deletions);
                }
                Step::ConfirmDeletions { deletions, token } => {
                    out["step"] = json!("confirm");
                    out["deletions"] = list(&deletions);
                    out["token"] = json!(token);
                }
            }
            Ok(out)
        }
        "s3Authorization" => {
            let s = |k: &str| r.get(k).and_then(Value::as_str).ok_or_else(|| bad(k));
            let headers: Vec<(String, String)> = r
                .get("headers")
                .and_then(Value::as_array)
                .ok_or_else(|| bad("headers"))?
                .iter()
                .filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string())))
                .collect();
            Ok(json!(yutty_vault::s3::authorization(
                s("method")?, s("uri")?, &headers, s("payloadHash")?, s("accessKeyId")?, s("secret")?, s("region")?, s("amzDate")?,
            )))
        }
        other => Err(bad(other)),
    }
}

fn conflict_json(c: &conflicts::Conflict) -> Value {
    use yutty_vault::crdt::model::Addr;
    let address = match &c.addr {
        conflicts::ConflictAddr::SettingStructure(paths) => json!({"kind": "setting-structure", "paths": paths}),
        conflicts::ConflictAddr::Register(a) => match a {
            Addr::Presence { collection, entity } => json!({"kind": "entity-presence", "collection": collection, "entityId": entity}),
            Addr::Position { collection, entity } => json!({"kind": "entity-position", "collection": collection, "entityId": entity}),
            Addr::Field { collection, entity, field } => {
                json!({"kind": "entity-field", "collection": collection, "entityId": entity, "field": field})
            }
            Addr::Setting(path) => json!({"kind": "setting", "path": path}),
            Addr::EntryPresence { collection, value } => json!({"kind": "string-entry-presence", "collection": collection, "value": value}),
            Addr::EntryPosition { collection, value } => json!({"kind": "string-entry-position", "collection": collection, "value": value}),
        },
    };
    let candidates: Vec<Value> = c
        .candidates
        .iter()
        .map(|k| {
            let mut o = json!({"dot": k.dot, "wallTime": k.wall_ms, "tombstone": k.tombstone, "selected": k.selected});
            if let Some(v) = &k.value {
                o["value"] = v.clone();
            }
            if let Some(p) = &k.setting_path {
                o["settingPath"] = json!(p);
            }
            o
        })
        .collect();
    json!({"key": c.key, "address": address, "secret": c.secret, "candidates": candidates})
}

fn resolved_json(c: &yutty_vault::resolve::Resolved) -> Value {
    use yutty_vault::resolve::Method;
    json!({
        "hostname": c.hostname,
        "port": c.port,
        "username": c.username,
        "method": match c.method { Method::Auto => "auto", Method::Password => "password", Method::Key => "key", Method::Certificate => "certificate" },
        "password": c.password,
        "privateKey": c.private_key,
        "passphrase": c.passphrase,
        "requiresMfa": c.requires_mfa,
        "needsCredentials": c.needs_credentials,
        "keepalive": [c.keepalive_interval, c.keepalive_count_max],
    })
}

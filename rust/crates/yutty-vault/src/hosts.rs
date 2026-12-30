//! A typed view of the shared `hosts` collection, and edits expressed as
//! per-field writes. Everything Yutty does not show is left untouched in
//! the state, so desktop-only host settings survive Yutty's edits.

use serde_json::{Map, Value, json};

use crate::crdt::model::{CrdtError, State};
use crate::crdt::{Mutation, materialize::materialize_entities};

/// Values the desktop stores in place of a secret it keeps in OS-bound
/// storage. They are useless on another device and must never be sent.
pub fn is_secret_placeholder(s: &str) -> bool {
    s.starts_with("enc:v")
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostView {
    pub id: String,
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub group: Option<String>,
    pub protocol: String,
    /// `auto`, `password`, `key` or `certificate`.
    pub auth_method: String,
    /// A usable password is saved for this host.
    pub has_password: bool,
    /// A password exists but is bound to another device.
    pub password_elsewhere: bool,
    pub key_id: Option<String>,
    pub identity_id: Option<String>,
    /// Labels of the jump hosts the host is reached through, closest
    /// first (group defaults included). A hop that is gone shows its id.
    pub jump_hosts: Vec<String>,
    /// The proxy the connection starts with, for display: `SOCKS5
    /// host:port`, `HTTP host:port`, `command`, or `missing`.
    pub proxy: Option<String>,
    /// How terminal bytes are decoded: `gb18030` when the host's charset
    /// (or its group's) names it, else `utf-8`.
    pub encoding: &'static str,
    /// The icon: OS (detected or picked), glyph and colour.
    pub appearance: crate::host_icon::Appearance,
    /// Host-level `Direct (no proxy)` override.
    pub direct_proxy: bool,
    /// Host-level startup command (not folded from group).
    pub startup_command: Option<String>,
}

/// The desktop's reading of a `charset`: GB18030 and its subsets, UTF-8, or
/// nothing it recognizes (`None`, shown as UTF-8). A locale such as
/// `zh_CN.GBK@euro` counts by its codeset.
pub fn terminal_encoding(charset: Option<&str>) -> Option<&'static str> {
    let raw = crate::json::js_trim(charset?).to_lowercase();
    if raw.is_empty() {
        return None;
    }
    let codeset = raw.char_indices().filter(|&(_, c)| c == '.').find_map(|(i, _)| {
        let rest = &raw[i + 1..];
        rest.split('@').next().filter(|c| !c.is_empty())
    });
    let token = |v: &str| v.chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect::<String>();
    let tokens: Vec<String> = std::iter::once(raw.as_str()).chain(codeset).map(token).collect();
    if tokens.iter().any(|t| ["gb18030", "gbk", "gb2312", "cp936", "ms936"].contains(&t.as_str())) {
        return Some("gb18030");
    }
    if tokens.iter().any(|t| t == "utf8" || t == "utf") {
        return Some("utf-8");
    }
    None
}

fn s(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(String::from)
}

fn view(o: &Map<String, Value>) -> Option<HostView> {
    let id = s(o, "id")?;
    let password = s(o, "password").filter(|p| !p.is_empty());
    let port = o.get("port").and_then(Value::as_f64).filter(|p| p.fract() == 0.0 && *p >= 1.0 && *p <= 65535.0);
    Some(HostView {
        label: s(o, "label").unwrap_or_default(),
        hostname: s(o, "hostname").unwrap_or_default(),
        port: port.map_or(22, |p| p as u16),
        username: s(o, "username").unwrap_or_default(),
        group: s(o, "group").filter(|g| !g.is_empty()),
        protocol: s(o, "protocol").filter(|p| !p.is_empty()).unwrap_or_else(|| "ssh".into()),
        auth_method: s(o, "authMethod").filter(|p| !p.is_empty()).unwrap_or_else(|| "auto".into()),
        has_password: password.as_deref().is_some_and(|p| !is_secret_placeholder(p)),
        password_elsewhere: password.as_deref().is_some_and(is_secret_placeholder),
        key_id: s(o, "identityFileId").filter(|k| !k.is_empty()),
        identity_id: s(o, "identityId").filter(|k| !k.is_empty()),
        jump_hosts: Vec::new(),
        proxy: None,
        encoding: "utf-8",
        appearance: crate::host_icon::appearance(o),
        direct_proxy: o.get("directProxy") == Some(&Value::Bool(true)),
        startup_command: s(o, "startupCommand").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()),
        id,
    })
}

/// Hosts in the order every device shows them. `protocol` is the transport
/// the host would really use (group defaults, mosh/et, `localhost`).
pub fn host_views(state: &State) -> Vec<HostView> {
    let snapshot = crate::crdt::materialize_payload(state, 0).unwrap_or_default();
    materialize_entities(state.collections.get("hosts"))
        .iter()
        .filter_map(view)
        .map(|mut h| {
            if let Some(e) = crate::resolve::effective_host(&snapshot, &h.id) {
                h.protocol = crate::resolve::transport(&e);
                h.jump_hosts = crate::resolve::chain_ids(&e)
                    .into_iter()
                    .map(|id| {
                        crate::resolve::effective_host(&snapshot, &id)
                            .map(|j| crate::resolve::label_of(&j))
                            .unwrap_or(id)
                    })
                    .collect();
                h.proxy = proxy_note(&e);
                h.encoding = terminal_encoding(e.get("charset").and_then(Value::as_str)).unwrap_or("utf-8");
            }
            h
        })
        .collect()
}

fn proxy_note(e: &Map<String, Value>) -> Option<String> {
    let Some(c) = e.get("proxyConfig").and_then(Value::as_object) else {
        let named = e.get("proxyProfileId").and_then(Value::as_str).is_some_and(|p| !p.is_empty());
        return named.then(|| "missing".to_string());
    };
    let kind = match s(c, "type").as_deref() {
        Some("command") => return Some("command".into()),
        Some("http") => "HTTP",
        Some("socks5") => "SOCKS5",
        _ => "?",
    };
    let host = s(c, "host").unwrap_or_default();
    let port = crate::resolve::valid_port(c.get("port")).map(|p| p.to_string()).unwrap_or_else(|| "?".into());
    Some(format!("{kind} {}:{port}", crate::json::js_trim(&host)))
}

/// The materialized object of one present entity.
pub fn entity(state: &State, collection: &str, id: &str) -> Option<Map<String, Value>> {
    let ents = state.collections.get(collection)?;
    let one = std::iter::once((id.to_string(), ents.get(id)?.clone())).collect();
    materialize_entities(Some(&one)).into_iter().next()
}

#[derive(Debug, Clone, PartialEq)]
pub enum PasswordChange {
    Keep,
    Set(String),
    Clear,
}

/// Which saved credential a host signs in with.
#[derive(Debug, Clone, PartialEq)]
pub enum Credential {
    /// Leave the host's identity and key as they are.
    Keep,
    /// Typed in on the host itself: no identity, no key.
    Manual,
    /// This saved key (`authMethod` becomes `key`).
    Key(String),
    /// This identity's username, method and secrets.
    Identity(String),
}

#[derive(Debug, Clone)]
pub struct HostInput {
    /// `None` creates a host.
    pub id: Option<String>,
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub group: Option<String>,
    pub auth_method: String,
    pub password: PasswordChange,
    pub credential: Credential,
    /// The icon choice; `None` leaves the icon fields alone.
    pub icon: Option<(crate::host_icon::IconSource, crate::host_icon::IconColor)>,
    /// Host-level `Direct (no proxy)` override.
    pub direct_proxy: bool,
    /// Host-level startup command; `None`/blank clears it when changed.
    pub startup_command: Option<String>,
}

/// Fields that make up a host's sign-in; writing any of them also marks
/// the host as using the current auth policy, so neither app reinterprets
/// the choice as a legacy one.
const SIGN_IN: [&str; 6] = ["username", "password", "authMethod", "identityId", "identityFileId", "identityFilePaths"];

fn must_exist(state: &State, collection: &str, id: &str) -> Result<Map<String, Value>, CrdtError> {
    entity(state, collection, id).ok_or_else(|| CrdtError::Mutation(format!("{collection}/{id} does not exist")))
}

/// Writes for one save: a full object for a new host, otherwise only the
/// fields whose shown value changed.
pub fn host_mutations(state: &State, input: &HostInput, new_id: &str, now_ms: i64) -> Result<(String, Vec<Mutation>), CrdtError> {
    let group = input.group.clone().filter(|g| !g.trim().is_empty());
    let startup_command = input
        .startup_command
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(String::from);
    // What the credential choice implies for the plain fields.
    let mut username = input.username.clone();
    let mut auth_method = input.auth_method.clone();
    let mut password = input.password.clone();
    match &input.credential {
        Credential::Identity(i) => {
            let ident = must_exist(state, "identities", i)?;
            username = s(&ident, "username").unwrap_or_default();
            auth_method = s(&ident, "authMethod").filter(|m| !m.is_empty()).unwrap_or_else(|| "password".into());
            password = PasswordChange::Clear;
        }
        Credential::Key(k) => {
            must_exist(state, "keys", k)?;
            auth_method = "key".into();
        }
        Credential::Keep | Credential::Manual => {}
    }

    let Some(id) = &input.id else {
        let mut v = Map::new();
        v.insert("id".into(), json!(new_id));
        v.insert("label".into(), json!(input.label));
        v.insert("hostname".into(), json!(input.hostname));
        v.insert("port".into(), json!(input.port));
        v.insert("username".into(), json!(username));
        v.insert("tags".into(), json!([]));
        v.insert("os".into(), json!("linux"));
        v.insert("protocol".into(), json!("ssh"));
        v.insert("authMethod".into(), json!(auth_method));
        v.insert("authPolicyVersion".into(), json!(1));
        v.insert("createdAt".into(), json!(now_ms));
        if let Some(g) = &group {
            v.insert("group".into(), json!(g));
        }
        if let PasswordChange::Set(p) = &password {
            v.insert("password".into(), json!(p));
        }
        match &input.credential {
            Credential::Identity(i) => {
                v.insert("identityId".into(), json!(i));
            }
            Credential::Key(k) => {
                v.insert("identityFileId".into(), json!(k));
            }
            Credential::Keep | Credential::Manual => {}
        }
        if let Some((source, color)) = &input.icon {
            crate::host_icon::insert_appearance(&mut v, source, color)?;
        }
        if input.direct_proxy {
            v.insert("directProxy".into(), json!(true));
        }
        if let Some(cmd) = &startup_command {
            v.insert("startupCommand".into(), json!(cmd));
        }
        let position = next_position(state, "hosts");
        let m = Mutation::EntityUpsert { collection: "hosts".into(), entity_id: new_id.into(), value: v, position: Some(position) };
        return Ok((new_id.to_string(), vec![m]));
    };

    let current = must_exist(state, "hosts", id)?;
    let shown = view(&current).ok_or_else(|| CrdtError::Mutation(format!("host {id} is malformed")))?;
    let mut out = Vec::new();
    let set = |out: &mut Vec<Mutation>, field: &str, value: Value| {
        out.push(Mutation::EntityFieldSet { collection: "hosts".into(), entity_id: id.clone(), field: field.into(), value });
    };
    let del = |out: &mut Vec<Mutation>, field: &str| {
        if current.contains_key(field) {
            out.push(Mutation::EntityFieldDelete { collection: "hosts".into(), entity_id: id.clone(), field: field.into() });
        }
    };
    if input.label != shown.label {
        set(&mut out, "label", json!(input.label));
    }
    if input.hostname != shown.hostname {
        set(&mut out, "hostname", json!(input.hostname));
    }
    if input.port != shown.port {
        set(&mut out, "port", json!(input.port));
    }
    if username != shown.username {
        set(&mut out, "username", json!(username));
    }
    if auth_method != shown.auth_method {
        set(&mut out, "authMethod", json!(auth_method));
    }
    match &group {
        Some(g) if Some(g) != shown.group.as_ref() => set(&mut out, "group", json!(g)),
        Some(_) => {}
        None => del(&mut out, "group"),
    }
    match &password {
        PasswordChange::Set(p) => set(&mut out, "password", json!(p)),
        PasswordChange::Clear => del(&mut out, "password"),
        PasswordChange::Keep => {}
    }
    let has_identity = current.get("identityId").and_then(Value::as_str).is_some_and(|i| !i.is_empty());
    match &input.credential {
        Credential::Keep => {}
        Credential::Identity(i) => {
            if shown.identity_id.as_ref() != Some(i) {
                set(&mut out, "identityId", json!(i));
            }
            del(&mut out, "identityFileId");
            del(&mut out, "identityFilePaths");
        }
        Credential::Key(k) => {
            if has_identity {
                // An empty ID is a deliberate "no identity": it also keeps a
                // group's identity from coming back.
                set(&mut out, "identityId", json!(""));
            }
            if current.get("identityFileId").and_then(Value::as_str) != Some(k) {
                set(&mut out, "identityFileId", json!(k));
            }
            del(&mut out, "identityFilePaths");
        }
        Credential::Manual => {
            if has_identity {
                set(&mut out, "identityId", json!(""));
            }
            del(&mut out, "identityFileId");
            del(&mut out, "identityFilePaths");
        }
    }
    if let Some((source, color)) = &input.icon {
        out.extend(crate::host_icon::appearance_mutations(id, &current, source, color)?);
    }
    if input.direct_proxy != shown.direct_proxy {
        if input.direct_proxy {
            set(&mut out, "directProxy", json!(true));
        } else {
            del(&mut out, "directProxy");
        }
    }
    if startup_command != shown.startup_command {
        match &startup_command {
            Some(cmd) => set(&mut out, "startupCommand", json!(cmd)),
            None => del(&mut out, "startupCommand"),
        }
    }
    let touches_sign_in = out.iter().any(|m| match m {
        Mutation::EntityFieldSet { field, .. } | Mutation::EntityFieldDelete { field, .. } => SIGN_IN.contains(&field.as_str()),
        _ => false,
    });
    if touches_sign_in && current.get("authPolicyVersion").and_then(Value::as_f64) != Some(1.0) {
        set(&mut out, "authPolicyVersion", json!(1));
    }
    Ok((id.clone(), out))
}

pub(crate) fn next_position(state: &State, collection: &str) -> Value {
    let ents = state.collections.get(collection);
    let max = ents
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(|e| crate::crdt::model::winner_value(e.position.as_ref()).and_then(Value::as_f64))
        .fold(-1.0f64, f64::max);
    crate::json::js_number((max + 1.0).floor())
}

pub fn delete_host(state: &State, id: &str) -> Vec<Mutation> {
    if entity(state, "hosts", id).is_none() {
        return Vec::new();
    }
    vec![Mutation::EntityDelete { collection: "hosts".into(), entity_id: id.into() }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crdt::{apply_batch, materialize_payload};

    fn input(id: Option<&str>) -> HostInput {
        HostInput {
            id: id.map(String::from),
            label: "Box".into(),
            hostname: "10.0.0.1".into(),
            port: 22,
            username: "me".into(),
            group: Some("lab".into()),
            auth_method: "password".into(),
            password: PasswordChange::Set("pw".into()),
            credential: Credential::Manual,
            icon: None,
            direct_proxy: false,
            startup_command: None,
        }
    }

    #[test]
    fn create_then_edit_touches_only_changed_fields() {
        // A desktop host with fields Yutty does not know about.
        let desk = apply_batch(&State::default(), "desk", 1, &[Mutation::EntityUpsert {
            collection: "hosts".into(),
            entity_id: "d1".into(),
            value: json!({"label": "Desk", "hostname": "h", "username": "u", "tags": ["x"], "os": "linux",
                          "fontSize": 13, "proxyConfig": {"type": "socks5"}, "password": "enc:v1:abc"})
                .as_object().unwrap().clone(),
            position: Some(json!(0)),
        }]).unwrap();
        let v = host_views(&desk);
        assert!(v[0].password_elsewhere && !v[0].has_password);
        assert_eq!(v[0].port, 22);

        let (id, ms) = host_mutations(&desk, &input(None), "y1", 5).unwrap();
        let s = apply_batch(&desk, "yut", 5, &ms).unwrap();
        assert_eq!(host_views(&s).iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), vec!["d1", "y1"]);
        assert_eq!(id, "y1");

        // Edit the desktop host: change the label and nothing else.
        let mut edit = input(Some("d1"));
        edit.label = "Renamed".into();
        edit.hostname = "h".into();
        edit.username = "u".into();
        edit.group = None;
        edit.auth_method = "auto".into();
        edit.password = PasswordChange::Keep;
        let (_, ms) = host_mutations(&s, &edit, "", 6).unwrap();
        assert_eq!(ms.len(), 1);
        let s = apply_batch(&s, "yut", 6, &ms).unwrap();
        let p = materialize_payload(&s, 0).unwrap();
        assert_eq!(p["hosts"][0], json!({"id": "d1", "label": "Renamed", "hostname": "h", "username": "u", "tags": ["x"],
            "os": "linux", "fontSize": 13, "proxyConfig": {"type": "socks5"}, "password": "enc:v1:abc"}));

        // Toggle directProxy and set startupCommand on the host; clearing removes them cleanly.
        edit.direct_proxy = true;
        edit.startup_command = Some("  tmux attach  ".into());
        let (_, ms) = host_mutations(&s, &edit, "", 7).unwrap();
        let s = apply_batch(&s, "yut", 7, &ms).unwrap();
        let v = host_views(&s);
        assert!(v[0].direct_proxy);
        assert_eq!(v[0].startup_command.as_deref(), Some("tmux attach"));
        // Unchanged save is a no-op.
        assert!(host_mutations(&s, &edit, "", 8).unwrap().1.is_empty());
        edit.direct_proxy = false;
        edit.startup_command = None;
        let (_, ms) = host_mutations(&s, &edit, "", 9).unwrap();
        let s = apply_batch(&s, "yut", 9, &ms).unwrap();
        let v = host_views(&s);
        assert!(!v[0].direct_proxy && v[0].startup_command.is_none());

        // Deleting is a tombstone; deleting again is nothing.
        let s = apply_batch(&s, "yut", 10, &delete_host(&s, "d1")).unwrap();
        assert!(delete_host(&s, "d1").is_empty());
        assert_eq!(host_views(&s).len(), 1);
    }

    #[test]
    fn credential_choices_move_the_sign_in_fields_together() {
        let base = apply_batch(&State::default(), "desk", 1, &[
            Mutation::EntityUpsert { collection: "keys".into(), entity_id: "k".into(),
                value: json!({"label": "k", "privateKey": "PEM"}).as_object().unwrap().clone(), position: Some(json!(0)) },
            Mutation::EntityUpsert { collection: "identities".into(), entity_id: "i".into(),
                value: json!({"label": "ops", "username": "root", "authMethod": "key", "keyId": "k"}).as_object().unwrap().clone(),
                position: Some(json!(0)) },
            // A legacy host: no authPolicyVersion, a password and file paths.
            Mutation::EntityUpsert { collection: "hosts".into(), entity_id: "h".into(),
                value: json!({"label": "h", "hostname": "x", "username": "u", "password": "pw",
                              "identityFilePaths": ["~/.ssh/id"], "group": "g"}).as_object().unwrap().clone(),
                position: Some(json!(0)) },
        ]).unwrap();
        let mut e = input(Some("h"));
        e.label = "h".into();
        e.hostname = "x".into();
        e.username = "u".into();
        e.group = Some("g".into());
        e.auth_method = "auto".into();
        e.password = PasswordChange::Keep;

        e.credential = Credential::Identity("i".into());
        let (_, ms) = host_mutations(&base, &e, "", 2).unwrap();
        let s = apply_batch(&base, "yut", 2, &ms).unwrap();
        let p = materialize_payload(&s, 0).unwrap();
        assert_eq!(p["hosts"][0], json!({"id": "h", "label": "h", "hostname": "x", "username": "root", "group": "g",
            "authMethod": "key", "identityId": "i", "authPolicyVersion": 1}));
        let r = crate::resolve::resolve(&p, "h").unwrap();
        assert_eq!((r.username.as_str(), r.private_key.as_deref()), ("root", Some("PEM")));

        // Same choice again writes nothing.
        let mut again = e.clone();
        again.username = "root".into();
        again.auth_method = "key".into();
        assert!(host_mutations(&s, &again, "", 3).unwrap().1.is_empty());

        // To a key: the identity becomes a deliberate "none".
        e.credential = Credential::Key("k".into());
        e.username = "me".into();
        let (_, ms) = host_mutations(&s, &e, "", 3).unwrap();
        let s = apply_batch(&s, "yut", 3, &ms).unwrap();
        let p = materialize_payload(&s, 0).unwrap();
        assert_eq!(p["hosts"][0]["identityId"], json!(""));
        assert_eq!(p["hosts"][0]["identityFileId"], json!("k"));
        assert_eq!(p["hosts"][0]["authMethod"], json!("key"));

        // Missing targets are refused.
        e.credential = Credential::Key("nope".into());
        assert!(host_mutations(&s, &e, "", 4).is_err());
    }

    #[test]
    fn charsets_map_to_the_desktops_two_encodings() {
        for (c, want) in [
            ("GBK", Some("gb18030")),
            (" gb-2312 ", Some("gb18030")),
            ("zh_CN.GB18030", Some("gb18030")),
            ("zh_CN.cp936@euro", Some("gb18030")),
            ("x.@y.gbk", Some("gb18030")),
            ("UTF-8", Some("utf-8")),
            ("en_US.utf8", Some("utf-8")),
            ("latin1", None),
            ("", None),
        ] {
            assert_eq!(terminal_encoding(Some(c)), want, "{c}");
        }
        assert_eq!(terminal_encoding(None), None);
    }
}

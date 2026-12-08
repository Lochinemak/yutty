//! Effective connection settings for a saved host
//! (`docs/protocol/resolve.md`, "Minimum subset"): load-time normalization,
//! group-config folding, the credential-bundle gate, identity → host
//! precedence, keys, placeholders, keepalive and transport.
//!
//! Works on the materialized snapshot and never writes anything back.

use serde_json::{Map, Value};

use crate::json::{as_f64, is_js_space, js_trim};

type Obj = Map<String, Value>;

const CRED: [&str; 6] = ["username", "password", "savePassword", "authMethod", "identityFileId", "identityFilePaths"];

/// Fields a host can take from its group, in the order the desktop applies
/// them (`password` before `savePassword` matters). SSH-relevant subset.
const INHERIT: [&str; 20] = [
    "username",
    "password",
    "savePassword",
    "authMethod",
    "identityId",
    "identityFileId",
    "identityFilePaths",
    "port",
    "protocol",
    "agentForwarding",
    "proxyProfileId",
    "proxyConfig",
    "hostChain",
    "startupCommand",
    "legacyAlgorithms",
    "skipEcdsaHostKey",
    "algorithms",
    "environmentVariables",
    "charset",
    "moshEnabled",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Auto,
    Password,
    Key,
    Certificate,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub hostname: String,
    pub port: u16,
    /// Empty only when nothing at all is saved; see [`Resolved::needs_credentials`].
    pub username: String,
    pub method: Method,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub passphrase: Option<String>,
    pub requires_mfa: bool,
    /// Seconds; 0 disables keepalive.
    pub keepalive_interval: u32,
    pub keepalive_count_max: u32,
    /// The vault sets keepalive (host override or synced global values);
    /// otherwise the two values above are the desktop's 30/10 defaults and
    /// a local preference may replace them.
    pub keepalive_from_vault: bool,
    /// No username, password or key: the desktop asks before dialing.
    pub needs_credentials: bool,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ResolveError {
    #[error("host not found")]
    NotFound,
    #[error("{0} hosts are not supported")]
    Unsupported(String),
    #[error("this host connects through a proxy, which is not supported yet")]
    Proxy,
    #[error("this host connects through jump hosts, which are not supported yet")]
    JumpHosts,
}

/// JavaScript truthiness.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => {
            let f = as_f64(n);
            f != 0.0 && !f.is_nan()
        }
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn is_unset(v: Option<&Value>) -> bool {
    matches!(v, None | Some(Value::Null)) || v.and_then(Value::as_str) == Some("")
}

fn non_empty_array(v: Option<&Value>) -> bool {
    v.and_then(Value::as_array).is_some_and(|a| !a.is_empty())
}

fn str_of<'a>(o: &'a Obj, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Value::as_str)
}

/// Device-bound ciphertext (`enc:v1:`, `enc:v2:`): never a usable secret.
pub fn is_placeholder(s: &str) -> bool {
    s.starts_with("enc:v1:") || s.starts_with("enc:v2:")
}

fn usable(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty() && !is_placeholder(s)).map(String::from)
}

/// §2, hosts. In memory only.
fn normalize_host(h: &mut Obj) {
    // The desktop keeps only the first word of a hostname.
    if let Some(Value::String(name)) = h.get("hostname") {
        let first = js_trim(name).split(is_js_space).next().unwrap_or("").to_string();
        h.insert("hostname".into(), first.into());
    }
    if h.get("authPolicyVersion").and_then(Value::as_f64) == Some(1.0) {
        return;
    }
    let agent = h.get("useSshAgent") == Some(&Value::Bool(true));
    let paths = non_empty_array(h.get("identityFilePaths"));
    let key_id = truthy(h.get("identityFileId"));
    let pw = truthy(h.get("password"));
    let save_false = h.get("savePassword") == Some(&Value::Bool(false));
    match h.get("authMethod") {
        Some(Value::String(m)) if m == "password" => {
            if agent || key_id || paths || (!save_false && !pw) {
                h.remove("authMethod");
            }
        }
        None | Some(Value::Null) if !agent => {
            if paths {
                h.insert("authMethod".into(), "key".into());
            } else if !key_id && pw {
                h.insert("authMethod".into(), "password".into());
            }
        }
        _ => {}
    }
    h.insert("authPolicyVersion".into(), 1.into());
}

/// §2, group configs.
fn normalize_group(g: &mut Obj) {
    if matches!(g.get("authMethod"), None | Some(Value::Null))
        && truthy(g.get("password"))
        && !truthy(g.get("identityId"))
        && !truthy(g.get("identityFileId"))
        && !non_empty_array(g.get("identityFilePaths"))
    {
        g.insert("authMethod".into(), "password".into());
    }
}

/// §3.1–3.2: the folded defaults for a group path.
fn group_defaults(group: &str, configs: &[Obj]) -> Obj {
    let segs: Vec<&str> = group.split('/').filter(|s| !s.is_empty()).collect();
    let mut m = Obj::new();
    for n in 1..=segs.len() {
        let prefix = segs[..n].join("/");
        let Some(c) = configs.iter().find(|c| str_of(c, "path") == Some(prefix.as_str())) else { continue };
        if c.contains_key("identityId") {
            CRED.iter().for_each(|k| {
                m.remove(*k);
            });
        } else if CRED.iter().any(|k| c.contains_key(*k)) {
            if truthy(m.get("identityId")) {
                CRED.iter().for_each(|k| {
                    m.remove(*k);
                });
            }
            m.remove("identityId");
        }
        for (k, v) in c {
            if k == "path" || k == "notes" {
                continue;
            }
            if k == "proxyProfileId" {
                m.remove("proxyConfig");
            }
            if k == "proxyConfig" {
                m.remove("proxyProfileId");
            }
            m.insert(k.clone(), v.clone());
        }
    }
    m
}

/// §3.3–3.4 and §3.6: the effective host.
fn overlay(h: &Obj, d: &Obj, settings: Option<&Value>) -> Obj {
    let mut e = h.clone();
    let host_identity = truthy(h.get("identityId"));
    let username_choice = str_of(h, "username").map(js_trim).is_some_and(|u| !u.is_empty() && u != "root");
    let manual = !host_identity
        && (username_choice
            || (h.get("authPolicyVersion").and_then(Value::as_f64) == Some(1.0) && !is_unset(h.get("authMethod")))
            || h.contains_key("password")
            || h.get("savePassword") == Some(&Value::Bool(false))
            || truthy(h.get("identityFileId"))
            || non_empty_array(h.get("identityFilePaths")));
    let gate_closed = host_identity || (truthy(d.get("identityId")) && (str_of(h, "identityId") == Some("") || manual));

    for k in INHERIT {
        let Some(dv) = d.get(k) else { continue };
        if gate_closed && (CRED.contains(&k) || k == "identityId") {
            continue;
        }
        if k == "password" && h.get("savePassword") == Some(&Value::Bool(false)) {
            continue;
        }
        if k == "proxyProfileId" && (!is_unset(h.get("proxyConfig")) || !truthy(Some(dv))) {
            continue;
        }
        if k == "proxyConfig" && !is_unset(h.get("proxyProfileId")) {
            continue;
        }
        let host_unset = if k == "identityId" { matches!(h.get(k), None | Some(Value::Null)) } else { is_unset(h.get(k)) };
        if host_unset {
            e.insert(k.into(), dv.clone());
        }
    }

    if h.get("directProxy") == Some(&Value::Bool(true)) {
        e.remove("proxyProfileId");
        e.remove("proxyConfig");
    } else if !truthy(e.get("proxyProfileId")) && !truthy(e.get("proxyConfig")) {
        let global = settings.and_then(|s| s.get("defaultProxyProfileId")).and_then(Value::as_str).map(js_trim);
        if let Some(g) = global.filter(|g| !g.is_empty()) {
            e.insert("proxyProfileId".into(), g.into());
        }
    }
    e
}

/// §6: the transport the desktop would use.
pub fn transport(e: &Obj) -> String {
    match str_of(e, "protocol").filter(|p| !p.is_empty()) {
        Some(p) if p != "ssh" => p.to_string(),
        _ if truthy(e.get("moshEnabled")) => "mosh".into(),
        _ if truthy(e.get("etEnabled")) => "et".into(),
        _ if str_of(e, "hostname") == Some("localhost") => "local".into(),
        _ => "ssh".into(),
    }
}

fn by_id<'a>(snapshot: &'a Obj, collection: &str, id: &str) -> Option<&'a Obj> {
    snapshot.get(collection)?.as_array()?.iter().filter_map(Value::as_object).find(|o| str_of(o, "id") == Some(id))
}

/// The effective host object (normalization, group defaults, proxy default).
pub fn effective_host(snapshot: &Obj, host_id: &str) -> Option<Obj> {
    let mut h = by_id(snapshot, "hosts", host_id)?.clone();
    normalize_host(&mut h);
    let configs: Vec<Obj> = snapshot
        .get("groupConfigs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .map(|g| {
                    let mut g = g.clone();
                    normalize_group(&mut g);
                    g
                })
                .collect()
        })
        .unwrap_or_default();
    let d = group_defaults(str_of(&h, "group").unwrap_or(""), &configs);
    Some(overlay(&h, &d, snapshot.get("settings")))
}

pub fn resolve(snapshot: &Obj, host_id: &str) -> Result<Resolved, ResolveError> {
    let e = effective_host(snapshot, host_id).ok_or(ResolveError::NotFound)?;
    let t = transport(&e);
    if t != "ssh" {
        return Err(ResolveError::Unsupported(t));
    }
    if truthy(e.get("proxyProfileId")) || truthy(e.get("proxyConfig")) {
        return Err(ResolveError::Proxy);
    }
    if e.get("hostChain").and_then(|c| c.get("hostIds")).is_some_and(|ids| non_empty_array(Some(ids))) {
        return Err(ResolveError::JumpHosts);
    }

    // §4: identity, then host.
    let ident = if truthy(e.get("identityId")) {
        str_of(&e, "identityId").and_then(|i| by_id(snapshot, "identities", i))
    } else {
        None
    };
    let first_text = |k: &str| -> String {
        ident
            .and_then(|i| str_of(i, k))
            .map(js_trim)
            .filter(|s| !s.is_empty())
            .or_else(|| str_of(&e, k).map(js_trim).filter(|s| !s.is_empty()))
            .unwrap_or("")
            .to_string()
    };
    let username = first_text("username");
    let selected: Option<String> = ident
        .and_then(|i| str_of(i, "authMethod"))
        .filter(|s| !s.is_empty())
        .or_else(|| str_of(&e, "authMethod").filter(|s| !s.is_empty()))
        .map(String::from)
        .or_else(|| {
            if e.get("useSshAgent") == Some(&Value::Bool(true)) {
                Some("auto".into())
            } else if non_empty_array(e.get("identityFilePaths")) {
                Some("key".into())
            } else if !truthy(e.get("identityFileId")) {
                Some("auto".into())
            } else {
                None
            }
        });
    let key_id = if selected.as_deref() == Some("password") {
        None
    } else {
        ident
            .and_then(|i| str_of(i, "keyId"))
            .filter(|s| !s.is_empty())
            .or_else(|| str_of(&e, "identityFileId").filter(|s| !s.is_empty()))
    };
    let key = key_id.and_then(|k| by_id(snapshot, "keys", k));
    let password_value = match ident.and_then(|i| i.get("password")) {
        Some(v) if !v.is_null() => Some(v),
        _ => e.get("password"),
    };
    let method = match selected.as_deref() {
        Some("auto") => Method::Auto,
        Some("key") if key_id.is_some() => Method::Key,
        Some("certificate") if key_id.is_some() => Method::Certificate,
        _ if key_id.is_some() => {
            if key.is_some_and(|k| truthy(k.get("certificate"))) { Method::Certificate } else { Method::Key }
        }
        Some("password") => Method::Password,
        Some("key") => Method::Key,
        Some("certificate") => Method::Certificate,
        _ if truthy(password_value) => Method::Password,
        _ => Method::Auto,
    };

    let password = usable(password_value);
    let private_key = key.and_then(|k| usable(k.get("privateKey")));
    let passphrase = key.and_then(|k| usable(k.get("passphrase")));
    let needs_credentials = !truthy(password_value) && key_id.is_none() && username.is_empty();

    // §6 port, §8 keepalive.
    let port = e.get("port").and_then(Value::as_f64).filter(|p| *p >= 1.0 && *p <= 65535.0).map_or(22, |p| p as u16);
    let g = snapshot.get("settings").and_then(|s| s.get("terminalSettings"));
    let num = |o: Option<&Value>, k: &str| o.and_then(|o| o.get(k)).filter(|v| !v.is_null()).and_then(Value::as_f64);
    let gi = num(g, "keepaliveInterval").unwrap_or(30.0);
    let gc = num(g, "keepaliveCountMax").unwrap_or(10.0);
    let host_override = e.get("keepaliveOverride") == Some(&Value::Bool(true));
    let keepalive_from_vault =
        host_override || num(g, "keepaliveInterval").is_some() || num(g, "keepaliveCountMax").is_some();
    let (ki, kc) = if host_override {
        let host = Some(&Value::Object(e.clone()));
        (num(host, "keepaliveInterval").unwrap_or(gi), num(host, "keepaliveCountMax").unwrap_or(gc))
    } else {
        (gi, gc)
    };
    let clamp = |v: f64| if v.is_finite() && v > 0.0 { v.min(u32::MAX as f64) as u32 } else { 0 };

    Ok(Resolved {
        hostname: str_of(&e, "hostname").unwrap_or("").to_string(),
        port,
        username: if username.is_empty() && !needs_credentials { "root".into() } else { username },
        method,
        password,
        private_key,
        passphrase,
        requires_mfa: e.get("requiresMfa") == Some(&Value::Bool(true)),
        keepalive_interval: clamp(ki),
        keepalive_count_max: clamp(kc),
        keepalive_from_vault,
        needs_credentials,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snap(v: Value) -> Obj {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn nearest_group_wins_and_bundles_move_together() {
        let s = snap(json!({
            "hosts": [{"id": "h", "hostname": "x", "group": "/A//B/", "authPolicyVersion": 1}],
            "groupConfigs": [
                {"path": "A", "identityId": "i", "username": "u", "port": 2200},
                {"path": "A/B", "password": "p"},
                {"path": "AB", "port": 1}
            ],
            "identities": [{"id": "i", "username": "iu", "password": "ip"}]
        }));
        let e = effective_host(&s, "h").unwrap();
        // A/B's manual password drops A's identity bundle; port survives.
        assert_eq!(e.get("password"), Some(&json!("p")));
        assert!(e.get("identityId").is_none() && e.get("username").is_none());
        assert_eq!(e.get("port"), Some(&json!(2200)));
        let r = resolve(&s, "h").unwrap();
        assert_eq!((r.port, r.username.as_str(), r.method), (2200, "root", Method::Password));
    }

    #[test]
    fn identity_overrides_host_and_password_method_drops_keys() {
        let s = snap(json!({
            "hosts": [{"id": "h", "hostname": "x", "username": "hu", "password": "hp", "identityId": "i",
                       "identityFileId": "k", "authPolicyVersion": 1}],
            "identities": [{"id": "i", "username": "iu", "authMethod": "password", "password": ""}],
            "keys": [{"id": "k", "privateKey": "KEY"}]
        }));
        let r = resolve(&s, "h").unwrap();
        assert_eq!(r.username, "iu");
        assert_eq!(r.method, Method::Password);
        assert_eq!(r.private_key, None);
        // The identity's "" password wins over the host's ("??" semantics).
        assert_eq!(r.password, None);
    }

    #[test]
    fn host_identity_blocks_group_credentials_and_root_is_not_a_choice() {
        let s = snap(json!({
            "hosts": [
                {"id": "a", "hostname": "x", "group": "G", "username": "root", "authPolicyVersion": 1},
                {"id": "b", "hostname": "x", "group": "G", "username": "bob", "authPolicyVersion": 1}
            ],
            "groupConfigs": [{"path": "G", "identityId": "i"}],
            "identities": [{"id": "i", "username": "gid", "password": "gp"}]
        }));
        assert_eq!(resolve(&s, "a").unwrap().username, "gid");
        // "bob" is a manual choice: the group identity is not used.
        let b = resolve(&s, "b").unwrap();
        assert_eq!((b.username.as_str(), b.password.as_deref()), ("bob", None));
    }

    #[test]
    fn placeholders_are_never_secrets() {
        let s = snap(json!({
            "hosts": [{"id": "h", "hostname": "x", "username": "u", "password": "enc:v1:abc", "identityFileId": "k"}],
            "keys": [{"id": "k", "privateKey": "enc:v2:zzz", "passphrase": "enc:v1:q"}]
        }));
        let r = resolve(&s, "h").unwrap();
        assert_eq!((r.password, r.private_key, r.passphrase), (None, None, None));
        assert_eq!(r.method, Method::Key);
    }

    #[test]
    fn keepalive_falls_back_per_value() {
        let s = snap(json!({
            "hosts": [{"id": "h", "hostname": "x", "keepaliveOverride": true, "keepaliveInterval": 0}],
            "settings": {"terminalSettings": {"keepaliveCountMax": 4}}
        }));
        let r = resolve(&s, "h").unwrap();
        assert_eq!((r.keepalive_interval, r.keepalive_count_max), (0, 4));
        assert!(r.needs_credentials);
    }

    #[test]
    fn unsupported_transports_proxies_and_chains_refuse() {
        let s = snap(json!({
            "hosts": [
                {"id": "l", "hostname": "localhost"},
                {"id": "m", "hostname": "x", "moshEnabled": true},
                {"id": "t", "hostname": "x", "group": "T"},
                {"id": "p", "hostname": "x"},
                {"id": "d", "hostname": "x", "directProxy": true},
                {"id": "c", "hostname": "x", "hostChain": {"hostIds": ["l"]}}
            ],
            "groupConfigs": [{"path": "T", "protocol": "telnet"}],
            "settings": {"defaultProxyProfileId": " prof "}
        }));
        assert_eq!(resolve(&s, "l"), Err(ResolveError::Unsupported("local".into())));
        assert_eq!(resolve(&s, "m"), Err(ResolveError::Unsupported("mosh".into())));
        assert_eq!(resolve(&s, "t"), Err(ResolveError::Unsupported("telnet".into())));
        assert_eq!(resolve(&s, "p"), Err(ResolveError::Proxy));
        assert!(resolve(&s, "d").is_ok());
        assert_eq!(resolve(&s, "nope"), Err(ResolveError::NotFound));
    }

    #[test]
    fn legacy_password_method_without_a_password_becomes_auto() {
        let s = snap(json!({"hosts": [{"id": "h", "hostname": "x", "username": "u", "authMethod": "password"}]}));
        assert_eq!(resolve(&s, "h").unwrap().method, Method::Auto);
    }

    #[test]
    fn hostname_is_its_first_word_by_javascript_whitespace() {
        let s = snap(json!({"hosts": [
            {"id": "a", "hostname": " \u{feff}10.0.0.1 extra", "username": "u"},
            {"id": "b", "hostname": "x\u{85}y", "username": "u"}
        ]}));
        assert_eq!(resolve(&s, "a").unwrap().hostname, "10.0.0.1");
        // U+0085 is whitespace to Rust but not to JavaScript.
        assert_eq!(resolve(&s, "b").unwrap().hostname, "x\u{85}y");
    }
}

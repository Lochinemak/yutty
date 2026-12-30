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
const INHERIT: [&str; 21] = [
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
    "directProxy",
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
    /// Optional command to send automatically after the shell opens.
    pub startup_command: Option<String>,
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
    /// The `String` names the host whose setting is at fault (target or hop).
    #[error("the saved proxy for {0} no longer exists")]
    ProxyMissing(String),
    #[error("the proxy identity for {0} no longer exists")]
    ProxyIdentityMissing(String),
    #[error("the proxy identity for {0} has no username or password")]
    ProxyIdentityIncomplete(String),
    #[error("the proxy password for {0} cannot be read on this device")]
    ProxyUnreadable(String),
    #[error("the proxy settings for {0} are incomplete")]
    ProxyIncomplete(String),
    #[error("{0} uses a proxy command, which Android cannot run")]
    ProxyCommand(String),
    /// A hop that is gone, or that cannot serve as an SSH hop (telnet, …).
    #[error("jump host {0} is missing or cannot be used as a jump host")]
    JumpHostMissing(String),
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

pub(crate) fn str_of<'a>(o: &'a Obj, k: &str) -> Option<&'a str> {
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
        let group_direct = c.get("directProxy") == Some(&Value::Bool(true));
        if group_direct {
            m.remove("proxyProfileId");
            m.remove("proxyConfig");
            m.insert("directProxy".into(), Value::Bool(true));
        }
        for (k, v) in c {
            if k == "path" || k == "notes" || k == "directProxy" {
                continue;
            }
            if group_direct && (k == "proxyProfileId" || k == "proxyConfig") {
                continue;
            }
            if k == "proxyProfileId" {
                m.remove("proxyConfig");
                m.remove("directProxy");
            }
            if k == "proxyConfig" {
                m.remove("proxyProfileId");
                m.remove("directProxy");
            }
            m.insert(k.clone(), v.clone());
        }
    }
    m
}

/// §3.3–3.4 and §3.6: the effective host.
fn overlay(h: &Obj, d: &Obj, snapshot: &Obj) -> Obj {
    let settings = snapshot.get("settings");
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
        // The desktop tests `!== undefined` here: any value the host holds,
        // `""` and `null` included, blocks the group's other proxy field.
        if k == "proxyProfileId" && (h.contains_key("proxyConfig") || !truthy(Some(dv))) {
            continue;
        }
        if k == "proxyConfig" && h.contains_key("proxyProfileId") {
            continue;
        }
        if k == "directProxy"
            && (dv != &Value::Bool(true) || truthy(h.get("proxyProfileId")) || h.contains_key("proxyConfig"))
        {
            continue;
        }
        let host_unset = if k == "identityId" { matches!(h.get(k), None | Some(Value::Null)) } else { is_unset(h.get(k)) };
        if host_unset {
            e.insert(k.into(), dv.clone());
        }
    }

    if e.get("directProxy") == Some(&Value::Bool(true)) {
        e.remove("proxyProfileId");
        e.remove("proxyConfig");
    } else if !truthy(e.get("proxyProfileId")) && !truthy(e.get("proxyConfig")) {
        let global = settings.and_then(|s| s.get("defaultProxyProfileId")).and_then(Value::as_str).map(js_trim);
        // A default that names no saved profile is ignored, not refused.
        if let Some(g) = global.filter(|g| !g.is_empty() && profile(snapshot, g).is_some()) {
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

pub(crate) fn by_id<'a>(snapshot: &'a Obj, collection: &str, id: &str) -> Option<&'a Obj> {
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
    let mut e = overlay(&h, &d, snapshot);
    // §3.6: a profile reference becomes the profile's configuration.
    if !truthy(e.get("proxyConfig"))
        && let Some(config) = str_of(&e, "proxyProfileId")
            .filter(|id| !id.is_empty())
            .and_then(|id| profile(snapshot, id))
            .and_then(|p| p.get("config"))
    {
        e.insert("proxyConfig".into(), config.clone());
    }
    Some(e)
}

fn profile<'a>(snapshot: &'a Obj, id: &str) -> Option<&'a Obj> {
    by_id(snapshot, "proxyProfiles", id)
}

/// One host on its own: refuses hosts that need a proxy or jump hosts.
/// [`route`] is the full connection plan.
pub fn resolve(snapshot: &Obj, host_id: &str) -> Result<Resolved, ResolveError> {
    let e = effective_host(snapshot, host_id).ok_or(ResolveError::NotFound)?;
    let t = transport(&e);
    if t != "ssh" {
        return Err(ResolveError::Unsupported(t));
    }
    if truthy(e.get("proxyProfileId")) || truthy(e.get("proxyConfig")) {
        return Err(ResolveError::Proxy);
    }
    if !chain_ids(&e).is_empty() {
        return Err(ResolveError::JumpHosts);
    }
    Ok(auth(snapshot, &e))
}

pub(crate) fn chain_ids(e: &Obj) -> Vec<String> {
    e.get("hostChain")
        .and_then(|c| c.get("hostIds"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default()
}

/// §4–§8 for one effective host: who to log in as, with what, keepalive.
fn auth(snapshot: &Obj, e: &Obj) -> Resolved {
    let e = e.clone();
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

    let startup_command = str_of(&e, "startupCommand")
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    Resolved {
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
        startup_command,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks5,
}

/// The proxy the first hop is dialed through, credentials resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Proxy {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hop {
    pub host_id: String,
    /// The host's label, or its hostname: for prompts and errors.
    pub label: String,
    pub resolved: Resolved,
}

/// How to reach a host (§9): jump hosts from the client outward, then the
/// target, and the proxy (if any) for the first of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub hops: Vec<Hop>,
    pub proxy: Option<Proxy>,
}

impl Route {
    pub fn target(&self) -> &Hop {
        self.hops.last().expect("a route always has its target")
    }
}

pub(crate) fn label_of(e: &Obj) -> String {
    str_of(e, "label")
        .map(js_trim)
        .filter(|l| !l.is_empty())
        .or_else(|| str_of(e, "hostname"))
        .unwrap_or("")
        .to_string()
}

/// The three checks the desktop makes on every proxy setting before it
/// dials, whether or not that setting ends up being used.
#[derive(Clone, Copy)]
enum ProxyCheck {
    Profile,
    IdentityExists,
    IdentityComplete,
}

const PROXY_CHECKS: [ProxyCheck; 3] = [ProxyCheck::Profile, ProxyCheck::IdentityExists, ProxyCheck::IdentityComplete];

fn check_proxy(snapshot: &Obj, e: &Obj, label: &str, check: ProxyCheck) -> Result<(), ResolveError> {
    let config = e.get("proxyConfig").and_then(Value::as_object);
    match check {
        ProxyCheck::Profile => {
            if config.is_none() && truthy(e.get("proxyProfileId")) {
                return Err(ResolveError::ProxyMissing(label.into()));
            }
        }
        ProxyCheck::IdentityExists | ProxyCheck::IdentityComplete => {
            let Some(id) = config.and_then(|c| str_of(c, "identityId")).filter(|i| !i.is_empty()) else {
                return Ok(());
            };
            match (by_id(snapshot, "identities", id), check) {
                (None, ProxyCheck::IdentityExists) => return Err(ResolveError::ProxyIdentityMissing(label.into())),
                (Some(identity), ProxyCheck::IdentityComplete) => {
                    let user = str_of(identity, "username").map(js_trim).unwrap_or("");
                    let pw = str_of(identity, "password");
                    // A placeholder counts as present: it is reported as
                    // unreadable later, and only if this proxy is used.
                    if user.is_empty() || !pw.is_some_and(|p| is_placeholder(p) || !p.is_empty()) {
                        return Err(ResolveError::ProxyIdentityIncomplete(label.into()));
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// `Number(port)` is an integer in 1..=65535 (strings count, as in JS).
pub(crate) fn valid_port(v: Option<&Value>) -> Option<u16> {
    let n = match v? {
        Value::Number(n) => as_f64(n),
        Value::String(s) => {
            let t = js_trim(s);
            if t.is_empty() { 0.0 } else { t.parse::<f64>().ok()? }
        }
        _ => return None,
    };
    (n.fract() == 0.0 && (1.0..=65535.0).contains(&n)).then_some(n as u16)
}

/// A complete proxy endpoint (`isCompleteProxyConfig`).
fn proxy_complete(e: &Obj) -> bool {
    let Some(c) = e.get("proxyConfig").and_then(Value::as_object) else { return false };
    if str_of(c, "type") == Some("command") {
        return str_of(c, "command").is_some_and(|c| !js_trim(c).is_empty());
    }
    str_of(c, "host").is_some_and(|h| !js_trim(h).is_empty()) && valid_port(c.get("port")).is_some()
}

/// Turns the chosen setting into something Yutty can dial.
fn proxy_of(snapshot: &Obj, c: &Obj, label: &str) -> Result<Proxy, ResolveError> {
    let identity = str_of(c, "identityId").filter(|i| !i.is_empty()).and_then(|i| by_id(snapshot, "identities", i));
    let source = identity.unwrap_or(c);
    let username = str_of(source, "username").map(js_trim).filter(|u| !u.is_empty()).map(String::from);
    let raw_password = str_of(source, "password");
    if username.is_some() && raw_password.is_some_and(is_placeholder) {
        return Err(ResolveError::ProxyUnreadable(label.into()));
    }
    let kind = match str_of(c, "type") {
        Some("http") => ProxyKind::Http,
        Some("socks5") => ProxyKind::Socks5,
        Some("command") => return Err(ResolveError::ProxyCommand(label.into())),
        _ => return Err(ResolveError::ProxyIncomplete(label.into())),
    };
    let host = str_of(c, "host").map(js_trim).unwrap_or("");
    let (Some(port), false) = (valid_port(c.get("port")), host.is_empty()) else {
        return Err(ResolveError::ProxyIncomplete(label.into()));
    };
    Ok(Proxy {
        kind,
        host: host.to_string(),
        port,
        username,
        password: raw_password.filter(|p| !p.is_empty() && !is_placeholder(p)).map(String::from),
    })
}

/// The full connection plan for `host_id` (§9 and §3.6), with the
/// desktop's refusals in the desktop's order.
pub fn route(snapshot: &Obj, host_id: &str) -> Result<Route, ResolveError> {
    let e = effective_host(snapshot, host_id).ok_or(ResolveError::NotFound)?;
    let t = transport(&e);
    if t != "ssh" {
        return Err(ResolveError::Unsupported(t));
    }
    let target_label = label_of(&e);

    // 1. Every hop must exist and be able to serve as an SSH hop. Hops are
    //    dialed over SSH whatever their own transport says.
    let mut jumps: Vec<(String, Obj, String)> = Vec::new();
    for id in chain_ids(&e) {
        let raw = by_id(snapshot, "hosts", &id).ok_or_else(|| ResolveError::JumpHostMissing(id.clone()))?;
        let servable = match raw.get("protocol") {
            None => true,
            Some(Value::String(p)) => matches!(p.as_str(), "ssh" | "mosh" | "et"),
            Some(_) => false,
        };
        if !servable {
            return Err(ResolveError::JumpHostMissing(id));
        }
        let h = effective_host(snapshot, &id).ok_or_else(|| ResolveError::JumpHostMissing(id.clone()))?;
        let label = label_of(&h);
        jumps.push((id, h, label));
    }

    // 2. The target's proxy setting, then 3. every hop's, check by check.
    for check in PROXY_CHECKS {
        check_proxy(snapshot, &e, &target_label, check)?;
    }
    for check in PROXY_CHECKS {
        for (_, h, label) in &jumps {
            check_proxy(snapshot, h, label, check)?;
        }
    }

    // 4. The first hop uses its own complete proxy, else the target's.
    //    Later hops are reached through the previous one, never a proxy.
    let chosen = match jumps.first() {
        Some((_, h, label)) if proxy_complete(h) => h.get("proxyConfig").and_then(Value::as_object).map(|c| (c, label)),
        _ => None,
    }
    .or_else(|| e.get("proxyConfig").and_then(Value::as_object).map(|c| (c, &target_label)));
    let proxy = match chosen {
        Some((c, label)) => Some(proxy_of(snapshot, c, label)?),
        None => None,
    };

    let mut hops: Vec<Hop> = jumps
        .into_iter()
        .map(|(host_id, h, label)| Hop { resolved: auth(snapshot, &h), host_id, label })
        .collect();
    hops.push(Hop { host_id: host_id.to_string(), resolved: auth(snapshot, &e), label: target_label });
    Ok(Route { hops, proxy })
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
            "proxyProfiles": [{"id": "prof", "label": "p", "config": {"type": "socks5", "host": "p", "port": 1080}}],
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

    #[test]
    fn group_direct_proxy_overrides_parent_and_global_default_unless_overridden() {
        let s = snap(json!({
            "hosts": [
                {"id": "in_direct", "hostname": "h1", "username": "u", "group": "Direct"},
                {"id": "child_direct", "hostname": "h2", "username": "u", "group": "Proxied/Direct"},
                {"id": "child_proxied", "hostname": "h3", "username": "u", "group": "Direct/Proxied"},
                {"id": "host_override_proxy", "hostname": "h4", "username": "u", "group": "Direct", "proxyProfileId": "p1"},
                {"id": "host_override_false", "hostname": "h5", "username": "u", "group": "Direct", "directProxy": false},
                {"id": "copresent_direct", "hostname": "h6", "username": "u", "group": "CoPresent"}
            ],
            "groupConfigs": [
                {"path": "Direct", "directProxy": true},
                {"path": "Proxied", "proxyProfileId": "p1"},
                {"path": "Proxied/Direct", "directProxy": true},
                {"path": "Direct/Proxied", "proxyProfileId": "p1"},
                {"path": "CoPresent", "directProxy": true, "proxyProfileId": "p1"}
            ],
            "proxyProfiles": [
                {"id": "p1", "label": "P1", "config": {"type": "socks5", "host": "127.0.0.1", "port": 1080}},
                {"id": "global", "label": "G", "config": {"type": "http", "host": "127.0.0.1", "port": 8080}}
            ],
            "settings": {"defaultProxyProfileId": "global"}
        }));
        assert_eq!(route(&s, "in_direct").unwrap().proxy, None);
        assert_eq!(route(&s, "child_direct").unwrap().proxy, None);
        assert_eq!(route(&s, "child_proxied").unwrap().proxy.unwrap().port, 1080);
        assert_eq!(route(&s, "host_override_proxy").unwrap().proxy.unwrap().port, 1080);
        assert_eq!(route(&s, "host_override_false").unwrap().proxy.unwrap().port, 8080);
        assert_eq!(route(&s, "copresent_direct").unwrap().proxy, None);
    }
}

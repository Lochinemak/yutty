//! Port-forwarding rules as the desktop saves them (collection
//! `portForwardingRules`, docs/protocol/forwarding.md §1). Yutty reads them
//! and never writes them.

use serde_json::{Map, Value};

use crate::json::{as_f64, js_trim};
use crate::resolve::{by_id, str_of};

type Obj = Map<String, Value>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardType {
    Local,
    Remote,
    Dynamic,
}

/// Why a rule cannot be started as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleProblem {
    UnknownType,
    BadLocalPort,
    MissingRemoteHost,
    BadRemotePort,
    /// No host, or one that is not in the vault.
    HostMissing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub id: String,
    pub label: String,
    pub kind: Option<ForwardType>,
    pub local_port: Option<u16>,
    /// `127.0.0.1` when the rule leaves it empty.
    pub bind_address: String,
    pub remote_host: Option<String>,
    pub remote_port: Option<u16>,
    pub host_id: Option<String>,
    pub auto_reconnect: bool,
    pub problem: Option<RuleProblem>,
}

/// `Number.isInteger(n) && 1 <= n <= 65535`, with numeric strings counted
/// as numbers the way the desktop's `Number(...)` does.
fn port(v: Option<&Value>) -> Option<u16> {
    let n = match v? {
        Value::Number(n) => as_f64(n),
        Value::String(s) => js_trim(s).parse::<f64>().ok()?,
        _ => return None,
    };
    (n.fract() == 0.0 && (1.0..=65535.0).contains(&n)).then_some(n as u16)
}

fn rule(snapshot: &Obj, r: &Obj) -> Option<Rule> {
    let id = str_of(r, "id").filter(|i| !i.is_empty())?.to_string();
    let kind = match str_of(r, "type") {
        Some("local") => Some(ForwardType::Local),
        Some("remote") => Some(ForwardType::Remote),
        Some("dynamic") => Some(ForwardType::Dynamic),
        _ => None,
    };
    let local_port = port(r.get("localPort"));
    let remote_host = str_of(r, "remoteHost").map(js_trim).filter(|h| !h.is_empty()).map(String::from);
    let remote_port = port(r.get("remotePort"));
    let host_id = str_of(r, "hostId").filter(|h| !h.is_empty()).map(String::from);
    let bind_address = str_of(r, "bindAddress").map(js_trim).filter(|b| !b.is_empty()).unwrap_or("127.0.0.1").to_string();
    let label = str_of(r, "label").map(js_trim).filter(|l| !l.is_empty()).map(String::from).unwrap_or_else(|| {
        let t = str_of(r, "type").unwrap_or("rule");
        local_port.map_or_else(|| t.to_string(), |p| format!("{t} {p}"))
    });

    let problem = if kind.is_none() {
        Some(RuleProblem::UnknownType)
    } else if local_port.is_none() {
        Some(RuleProblem::BadLocalPort)
    } else if kind != Some(ForwardType::Dynamic) && remote_host.is_none() {
        Some(RuleProblem::MissingRemoteHost)
    } else if kind != Some(ForwardType::Dynamic) && remote_port.is_none() {
        Some(RuleProblem::BadRemotePort)
    } else if host_id.as_deref().and_then(|h| by_id(snapshot, "hosts", h)).is_none() {
        Some(RuleProblem::HostMissing)
    } else {
        None
    };
    Some(Rule {
        id,
        label,
        kind,
        local_port,
        bind_address,
        remote_host,
        remote_port,
        host_id,
        auto_reconnect: r.get("autoReconnect") == Some(&Value::Bool(true)),
        problem,
    })
}

/// Every rule, in the desktop's list order: `order` ascending, rules
/// without one after, then by creation time.
pub fn rules(snapshot: &Obj) -> Vec<Rule> {
    let Some(list) = snapshot.get("portForwardingRules").and_then(Value::as_array) else {
        return Vec::new();
    };
    let num = |r: &Obj, k: &str| r.get(k).and_then(Value::as_f64).filter(|n| n.is_finite());
    let mut found: Vec<(f64, f64, Rule)> = list
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|r| {
            rule(snapshot, r).map(|x| (num(r, "order").unwrap_or(f64::INFINITY), num(r, "createdAt").unwrap_or(0.0), x))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    found.into_iter().map(|(_, _, r)| r).collect()
}

pub fn find(snapshot: &Obj, id: &str) -> Option<Rule> {
    rules(snapshot).into_iter().find(|r| r.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snap(rules: Value) -> Obj {
        json!({"hosts": [{"id": "h", "hostname": "x"}], "portForwardingRules": rules}).as_object().unwrap().clone()
    }

    #[test]
    fn rules_parse_order_and_problems() {
        let s = snap(json!([
            {"id": "b", "type": "dynamic", "localPort": 1080, "bindAddress": "", "hostId": "h", "order": 2, "status": "active"},
            {"id": "a", "label": " web ", "type": "local", "localPort": "8080", "bindAddress": "0.0.0.0", "remoteHost": " db ", "remotePort": 5432, "hostId": "h", "order": 1, "autoReconnect": true},
            {"id": "c", "type": "remote", "localPort": 9000, "remoteHost": "", "remotePort": 80, "hostId": "h"},
            {"id": "d", "type": "local", "localPort": 70000, "hostId": "h"},
            {"id": "e", "type": "dynamic", "localPort": 1081, "hostId": "gone"},
            {"id": "f", "type": "udp", "localPort": 1, "hostId": "h"},
            {"id": "g", "type": "local", "localPort": 1, "remoteHost": "r", "remotePort": 1.5, "hostId": "h"},
            {"label": "no id"},
            "junk"
        ]));
        let r = rules(&s);
        let ids: Vec<&str> = r.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e", "f", "g"]);
        assert_eq!(r[0].label, "web");
        assert_eq!(r[0].local_port, Some(8080));
        assert_eq!(r[0].remote_host.as_deref(), Some("db"));
        assert!(r[0].auto_reconnect);
        assert_eq!(r[0].problem, None);
        assert_eq!((r[1].label.as_str(), r[1].bind_address.as_str(), r[1].problem), ("dynamic 1080", "127.0.0.1", None));
        let problems: Vec<_> = r[2..].iter().map(|r| r.problem).collect();
        assert_eq!(
            problems,
            [
                Some(RuleProblem::MissingRemoteHost),
                Some(RuleProblem::BadLocalPort),
                Some(RuleProblem::HostMissing),
                Some(RuleProblem::UnknownType),
                Some(RuleProblem::BadRemotePort),
            ]
        );
        assert_eq!(find(&s, "e").unwrap().host_id.as_deref(), Some("gone"));
        assert!(rules(&Obj::new()).is_empty());
    }
}

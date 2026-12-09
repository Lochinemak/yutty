//! Host icons: which OS a host runs (detected or picked), an optional
//! generic glyph instead of the OS logo, and an optional colour. The fields
//! and rules are in `docs/protocol/host-icons.md`.

use serde_json::{Map, Value, json};

use crate::crdt::Mutation;
use crate::crdt::model::{CrdtError, State};

pub const LINUX_DISTROS: [&str; 16] = [
    "linux", "ubuntu", "debian", "centos", "rocky", "fedora", "arch", "alpine", "amazon", "opensuse", "redhat",
    "almalinux", "oracle", "kali", "alinux", "openeuler",
];
pub const OTHER_SYSTEMS: [&str; 2] = ["macos", "freebsd"];
pub const VENDORS: [&str; 10] =
    ["cisco", "juniper", "huawei", "h3c", "hpe", "mikrotik", "fortinet", "paloalto", "zyxel", "ruijie"];

pub const GLYPHS: [&str; 20] = [
    "server", "terminal", "database", "cloud", "router", "shield", "code", "box", "globe", "cpu", "hard-drive",
    "network", "wifi", "lock", "key", "monitor", "container", "activity", "zap", "server-cog",
];
pub const PALETTE: [&str; 16] = [
    "blue", "green", "red", "amber", "purple", "cyan", "orange", "slate", "violet", "pink", "rose", "lime", "teal",
    "sky", "indigo", "zinc",
];

/// The OS ids a user can pick by hand, in the editor's order.
pub fn manual_choices() -> Vec<&'static str> {
    LINUX_DISTROS.iter().chain(&OTHER_SYSTEMS).chain(&VENDORS).copied().collect()
}

/// A raw OS name (an os-release `ID`, `uname` output, a stored field) as an
/// OS id, or `""` when it names nothing known.
pub fn normalize_os(raw: &str) -> &'static str {
    let v = crate::json::js_trim(raw).to_lowercase();
    if v.is_empty() {
        return "";
    }
    let has = |s: &str| v.contains(s);
    if v == "darwin" || has("macos") || has("mac os") || has("darwin kernel") {
        return "macos";
    }
    if v == "windows" || v == "win32" {
        return "windows";
    }
    if let Some(rest) = v.strip_prefix("openssh_for_windows")
        && (rest.is_empty() || rest.starts_with('_'))
    {
        return "windows";
    }
    if has("freebsd") {
        return "freebsd";
    }
    let ordered: [(&[&str], &'static str); 15] = [
        (&["ubuntu"], "ubuntu"),
        (&["debian"], "debian"),
        (&["centos"], "centos"),
        (&["rocky"], "rocky"),
        (&["fedora"], "fedora"),
        (&["arch", "manjaro"], "arch"),
        (&["alpine"], "alpine"),
        (&["amzn", "amazon", "aws"], "amazon"),
        (&["opensuse", "suse", "sles"], "opensuse"),
        (&["red hat", "redhat", "rhel"], "redhat"),
        (&["almalinux"], "almalinux"),
        (&["oracle"], "oracle"),
        (&["kali"], "kali"),
        (&["openeuler", "open euler"], "openeuler"),
        (&["alinux", "aliyun", "alibaba cloud"], "alinux"),
    ];
    for (needles, id) in ordered {
        if needles.iter().any(|n| has(n)) {
            return id;
        }
    }
    if let Some(vendor) = VENDORS.iter().find(|&&id| id == v) {
        return vendor;
    }
    if has("linux") {
        return "linux";
    }
    ""
}

pub fn is_vendor(os: &str) -> bool {
    VENDORS.contains(&os)
}

/// The software part of a server identification line (`SSH-2.0-<software>`).
fn software(ident: &str) -> &str {
    let s = ident.trim();
    for p in ["SSH-2.0-", "SSH-1.99-"] {
        if s.len() >= p.len() && s[..p.len()].eq_ignore_ascii_case(p) {
            return &s[p.len()..];
        }
    }
    s
}

fn starts_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// What the identification string alone says: `windows`, a vendor id, or
/// nothing (then the server is asked).
pub fn os_from_ident(ident: &str) -> Option<&'static str> {
    let s = software(ident);
    if let Some(rest) = s.get(..19).filter(|p| p.eq_ignore_ascii_case("OpenSSH_for_Windows")).map(|_| &s[19..])
        && (rest.is_empty() || rest.starts_with('_') || rest.starts_with(' '))
    {
        return Some("windows");
    }
    let word_end = |prefix: &str| {
        s.strip_prefix(prefix).is_some_and(|r| r.is_empty() || !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    let rules: [(&[&str], &'static str); 6] = [
        (&["Cisco-", "Cisco_", "CiscoIOS_"], "cisco"),
        (&["HUAWEI-", "HUAWEI_", "VRP-"], "huawei"),
        (&["H3C-", "H3C_", "H3C ", "H3C\t", "Comware-"], "h3c"),
        (&["mpSSH_"], "hpe"),
        (&["FortiSSH_"], "fortinet"),
        (&["PaloAltoNetworks_", "PaloAltoNetworks-"], "paloalto"),
    ];
    for (prefixes, id) in rules {
        if prefixes.iter().any(|p| starts_ci(s, p)) {
            return Some(id);
        }
    }
    if word_end("CISCO_WLC") {
        return Some("cisco");
    }
    if word_end("NetScreen") {
        return Some("juniper");
    }
    if word_end("ROSSSH") {
        return Some("mikrotik");
    }
    let squeezed = |prefix: &str, rest: &str| {
        starts_ci(s, prefix) && starts_ci(s[prefix.len()..].trim_start(), rest)
    };
    if squeezed("3Com", "OS") {
        return Some("h3c");
    }
    if squeezed("Zyxel", "SSH") {
        return Some("zyxel");
    }
    if starts_ci(s, "RGOS_SSH")
        && s[8..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    {
        return Some("ruijie");
    }
    None
}

/// Servers that allow one channel per connection: a probe would cost them
/// the shell.
pub fn single_channel_server(ident: &str) -> bool {
    let s = software(ident).to_ascii_lowercase();
    ["bhostssh", "term-sshd", "cloudbility", "cloudlinker", "russh"].iter().any(|token| {
        s.match_indices(token).any(|(i, _)| {
            let before = s[..i].chars().next_back();
            let after = s[i + token.len()..].chars().next();
            before.is_none_or(|c| !c.is_ascii_alphanumeric()) && after.is_none_or(|c| !c.is_ascii_alphanumeric())
        })
    })
}

/// What detection does after a login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detect {
    /// The identification line settled it.
    Known(&'static str),
    /// Run [`PROBE_COMMAND`] and read it with [`os_from_probe`].
    Probe,
    /// Learn nothing.
    Nothing,
}

/// The plan for a server identifying itself as `ident`, on a host that
/// [`skip_probe`]s or not.
pub fn detect_plan(ident: &str, skip_probe: bool) -> Detect {
    match os_from_ident(ident) {
        // Known network gear is not reclassified as Windows.
        Some("windows") if skip_probe => {}
        Some(os) => return Detect::Known(os),
        None => {}
    }
    if skip_probe || single_channel_server(ident) { Detect::Nothing } else { Detect::Probe }
}

/// The command whose output [`os_from_probe`] reads.
pub const PROBE_COMMAND: &str = "cat /etc/os-release 2>/dev/null || uname -a";

/// The OS id in the probe's output, if any.
pub fn os_from_probe(output: &str) -> Option<&'static str> {
    let out = crate::json::js_trim(output);
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    // A line `ID=<id>` (any case, quotes optional); `\r` ends a line too.
    let id = out.split(['\n', '\r']).find_map(|line| {
        let v = line.get(..3).filter(|p| p.eq_ignore_ascii_case("ID="))?;
        let v = &line[v.len()..];
        let v = v.strip_prefix('"').unwrap_or(v);
        let v = v.strip_suffix('"').unwrap_or(v);
        (!v.is_empty() && v.chars().all(|c| word(c) || c == '-')).then_some(v)
    });
    let raw = match id {
        Some(v) => v.to_string(),
        None => ["Linux", "Darwin", "FreeBSD"]
            .iter()
            .find(|w| starts_ci(out, w) && out[w.len()..].chars().next().is_none_or(|c| !word(c)))?
            .to_lowercase(),
    };
    match normalize_os(&raw) {
        "" if id.is_some() => Some("linux"),
        "" => None,
        os => Some(os),
    }
}

/// The icon colour, as the editor offers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconColor {
    Auto,
    Palette(String),
    /// `#rrggbb`.
    Custom(String),
}

/// What decides a host's icon: the effective picture for lists, and the
/// raw choices for the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appearance {
    /// The OS id shown (manual pick or detected), or `""`.
    pub os: String,
    /// The OS last detected, or `""`.
    pub detected_os: String,
    /// The source is the user's pick, not detection.
    pub manual: bool,
    /// The OS the user picked (`""` if none).
    pub manual_os: String,
    /// A glyph shown instead of any OS logo.
    pub glyph: Option<String>,
    pub color: IconColor,
    /// Detection must not run a command on this host ([`skip_probe`]).
    pub skip_probe: bool,
}

fn str_field<'a>(o: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Value::as_str)
}

fn is_hex(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn appearance(host: &Map<String, Value>) -> Appearance {
    let detected = normalize_os(str_field(host, "distro").unwrap_or_default());
    let picked = normalize_os(str_field(host, "manualDistro").unwrap_or_default());
    let distro_manual = str_field(host, "distroMode") == Some("manual");
    let glyph = (str_field(host, "iconMode") == Some("custom"))
        .then(|| str_field(host, "iconId").filter(|id| GLYPHS.contains(id)))
        .flatten()
        .map(String::from);
    let palette = str_field(host, "iconColor").filter(|c| PALETTE.contains(c));
    let custom = str_field(host, "iconColorCustom").filter(|c| is_hex(c));
    let color_mode = str_field(host, "iconColorMode");
    let manual_color = color_mode == Some("manual") || (color_mode != Some("auto") && (palette.is_some() || custom.is_some()));
    let color = match (manual_color, custom, palette) {
        (false, ..) => IconColor::Auto,
        (true, Some(hex), _) => IconColor::Custom(hex.to_string()),
        (true, None, p) => IconColor::Palette(p.unwrap_or("blue").to_string()),
    };
    Appearance {
        os: if distro_manual && !picked.is_empty() { picked } else { detected }.to_string(),
        detected_os: detected.to_string(),
        manual: distro_manual || glyph.is_some(),
        manual_os: picked.to_string(),
        glyph,
        color,
        skip_probe: skip_probe(host),
    }
}

/// The editor's choice for one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconSource {
    Auto,
    Os(String),
    Glyph(String),
}

/// The fields the editor's choice stands for: `Some` sets, `None` removes,
/// a field not listed is left alone.
fn wanted(source: &IconSource, color: &IconColor) -> Result<Vec<(&'static str, Option<Value>)>, CrdtError> {
    let bad = |what: &str, v: &str| Err(CrdtError::Mutation(format!("unknown {what} {v:?}")));
    let mut out: Vec<(&'static str, Option<Value>)> = Vec::new();
    match source {
        IconSource::Auto => {
            out.push(("distroMode", Some(json!("auto"))));
            out.push(("iconId", None));
        }
        IconSource::Os(os) => {
            if !manual_choices().contains(&os.as_str()) {
                return bad("OS", os);
            }
            out.push(("distroMode", Some(json!("manual"))));
            out.push(("manualDistro", Some(json!(os))));
            out.push(("iconId", None));
        }
        IconSource::Glyph(g) => {
            if !GLYPHS.contains(&g.as_str()) {
                return bad("glyph", g);
            }
            out.push(("distroMode", Some(json!("manual"))));
            out.push(("iconMode", Some(json!("custom"))));
            out.push(("iconId", Some(json!(g))));
        }
    }
    let glyph = matches!(source, IconSource::Glyph(_));
    match color {
        IconColor::Auto => {
            out.extend([("iconColorMode", None), ("iconColor", None), ("iconColorCustom", None)]);
            if !glyph {
                out.push(("iconMode", None));
            }
        }
        IconColor::Palette(p) => {
            if !PALETTE.contains(&p.as_str()) {
                return bad("colour", p);
            }
            out.extend([
                ("iconColorMode", Some(json!("manual"))),
                ("iconColor", Some(json!(p))),
                ("iconColorCustom", None),
            ]);
        }
        IconColor::Custom(hex) => {
            if !is_hex(hex) {
                return bad("colour", hex);
            }
            out.extend([
                ("iconColorMode", Some(json!("manual"))),
                ("iconColor", None),
                ("iconColorCustom", Some(json!(hex.to_ascii_lowercase()))),
            ]);
        }
    }
    if !glyph && color != &IconColor::Auto {
        out.push(("iconMode", Some(json!("auto"))));
    }
    Ok(out)
}

/// Field writes that make `host` show `source` and `color`; only fields
/// whose value changes are written.
pub fn appearance_mutations(
    host_id: &str,
    host: &Map<String, Value>,
    source: &IconSource,
    color: &IconColor,
) -> Result<Vec<Mutation>, CrdtError> {
    let mut out = Vec::new();
    for (field, value) in wanted(source, color)? {
        match value {
            Some(v) if host.get(field) != Some(&v) => out.push(Mutation::EntityFieldSet {
                collection: "hosts".into(),
                entity_id: host_id.into(),
                field: field.into(),
                value: v,
            }),
            None if host.contains_key(field) => out.push(Mutation::EntityFieldDelete {
                collection: "hosts".into(),
                entity_id: host_id.into(),
                field: field.into(),
            }),
            _ => {}
        }
    }
    Ok(out)
}

/// The same choice as fields of a new host object.
pub fn insert_appearance(v: &mut Map<String, Value>, source: &IconSource, color: &IconColor) -> Result<(), CrdtError> {
    for (field, value) in wanted(source, color)? {
        match value {
            Some(x) => {
                v.insert(field.into(), x);
            }
            None => {
                v.remove(field);
            }
        }
    }
    Ok(())
}

/// Stores a detected OS on a host: nothing when the host is gone, the name
/// is unknown, or it is already stored.
pub fn detected_os_mutations(state: &State, host_id: &str, raw_os: &str) -> Vec<Mutation> {
    let os = normalize_os(raw_os);
    let Some(host) = crate::hosts::entity(state, "hosts", host_id) else {
        return Vec::new();
    };
    if os.is_empty() || str_field(&host, "distro") == Some(os) {
        return Vec::new();
    }
    vec![Mutation::EntityFieldSet {
        collection: "hosts".into(),
        entity_id: host_id.into(),
        field: "distro".into(),
        value: json!(os),
    }]
}

/// Whether a probe on this host would be unwelcome even when the
/// identification string says nothing.
pub fn skip_probe(host: &Map<String, Value>) -> bool {
    str_field(host, "deviceType") == Some("network")
        || is_vendor(normalize_os(str_field(host, "distro").unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crdt::{apply_batch, materialize_payload};

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn os_names_normalize_in_order() {
        for (raw, want) in [
            ("Ubuntu", "ubuntu"),
            ("rhel", "redhat"),
            ("archarm", "arch"),
            ("manjaro-arm", "arch"),
            ("alinux", "alinux"),
            ("Aliyun", "alinux"),
            ("amzn", "amazon"),
            ("sles", "opensuse"),
            ("nixos", ""),
            ("Darwin", "macos"),
            ("OpenSSH_for_Windows_9.5", "windows"),
            ("openssh_for_windowsx", ""),
            ("cisco", "cisco"),
            ("Cisco IOS", ""),
            ("GNU/Linux", "linux"),
            ("  ", ""),
        ] {
            assert_eq!(normalize_os(raw), want, "{raw}");
        }
    }

    #[test]
    fn idents_name_windows_and_vendors() {
        for (ident, want) in [
            ("SSH-2.0-OpenSSH_for_Windows_8.1", Some("windows")),
            ("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3", None),
            ("SSH-2.0-Cisco-1.25", Some("cisco")),
            ("SSH-1.99-Cisco-1.25", Some("cisco")),
            ("SSH-2.0-CISCO_WLC", Some("cisco")),
            ("SSH-2.0-HUAWEI-1.5", Some("huawei")),
            ("SSH-2.0-VRP-3.3", Some("huawei")),
            ("SSH-2.0-Comware-7.1.064", Some("h3c")),
            ("SSH-2.0-3Com OS", Some("h3c")),
            ("SSH-2.0-mpSSH_0.2.1", Some("hpe")),
            ("SSH-2.0-ROSSSH", Some("mikrotik")),
            ("SSH-2.0-rosssh", None),
            ("SSH-2.0-FortiSSH_2.5", Some("fortinet")),
            ("SSH-2.0-PaloAltoNetworks_0.2", Some("paloalto")),
            ("SSH-2.0-Zyxel SSH server", Some("zyxel")),
            ("SSH-2.0-RGOS_SSH", Some("ruijie")),
            ("SSH-2.0-NetScreen", Some("juniper")),
            ("SSH-2.0-dropbear_2022.83", None),
        ] {
            assert_eq!(os_from_ident(ident), want, "{ident}");
        }
        assert!(single_channel_server("SSH-2.0-russh_0.66"));
        assert!(single_channel_server("SSH-2.0-TERM-SSHD"));
        assert!(!single_channel_server("SSH-2.0-russhx"));
        assert!(!single_channel_server("SSH-2.0-OpenSSH_9.6"));
    }

    #[test]
    fn probe_output_gives_the_os() {
        let release = "NAME=\"Rocky Linux\"\nVERSION=\"9.3\"\nID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n";
        assert_eq!(os_from_probe(release), Some("rocky"));
        assert_eq!(os_from_probe("ID=nixos\r\nNAME=NixOS\r\n"), Some("linux"));
        assert_eq!(os_from_probe("Darwin mac.local 23.1.0 Darwin Kernel Version 23.1.0"), Some("macos"));
        assert_eq!(os_from_probe("FreeBSD box 14.0-RELEASE"), Some("freebsd"));
        assert_eq!(os_from_probe("Linux pi 6.1.0 aarch64 GNU/Linux"), Some("linux"));
        assert_eq!(os_from_probe(""), None);
        assert_eq!(os_from_probe("command not found"), None);
    }

    #[test]
    fn appearance_follows_the_rules() {
        let a = appearance(&obj(json!({"distro": "Ubuntu"})));
        assert_eq!((a.os.as_str(), a.manual, a.color.clone()), ("ubuntu", false, IconColor::Auto));
        let a = appearance(&obj(json!({"distro": "debian", "distroMode": "manual", "manualDistro": "alpine"})));
        assert_eq!((a.os.as_str(), a.manual), ("alpine", true));
        let a = appearance(&obj(json!({"distro": "debian", "distroMode": "manual", "manualDistro": ""})));
        assert_eq!(a.os, "debian");
        let a = appearance(&obj(json!({"distro": "debian", "distroMode": "auto", "manualDistro": "alpine"})));
        assert_eq!((a.os.as_str(), a.manual_os.as_str(), a.manual), ("debian", "alpine", false));
        // A colour without a mode counts as manual; "auto" overrides it.
        assert_eq!(appearance(&obj(json!({"iconColor": "teal"}))).color, IconColor::Palette("teal".into()));
        assert_eq!(appearance(&obj(json!({"iconColorMode": "auto", "iconColor": "teal"}))).color, IconColor::Auto);
        assert_eq!(appearance(&obj(json!({"iconColorMode": "manual"}))).color, IconColor::Palette("blue".into()));
        assert_eq!(
            appearance(&obj(json!({"iconColorMode": "manual", "iconColor": "red", "iconColorCustom": "#AbCdEf"}))).color,
            IconColor::Custom("#AbCdEf".into())
        );
        let a = appearance(&obj(json!({"iconMode": "custom", "iconId": "database"})));
        assert_eq!((a.glyph.as_deref(), a.manual), (Some("database"), true));
        assert_eq!(appearance(&obj(json!({"iconMode": "custom", "iconId": "rocket"}))).glyph, None);
    }

    #[test]
    fn edits_write_what_the_desktop_writes() {
        let base = apply_batch(&State::default(), "desk", 1, &[Mutation::EntityUpsert {
            collection: "hosts".into(),
            entity_id: "h".into(),
            value: obj(json!({"label": "h", "hostname": "x", "distro": "debian", "manualDistro": "kali"})),
            position: Some(json!(0)),
        }])
        .unwrap();
        let edit = |s: &State, src: IconSource, color: IconColor| {
            let host = crate::hosts::entity(s, "hosts", "h").unwrap();
            let ms = appearance_mutations("h", &host, &src, &color).unwrap();
            let next = apply_batch(s, "yut", 2, &ms).unwrap();
            (ms.len(), materialize_payload(&next, 0).unwrap()["hosts"][0].clone(), next)
        };

        let (_, h, s) = edit(&base, IconSource::Glyph("router".into()), IconColor::Palette("lime".into()));
        assert_eq!(h, json!({"id": "h", "label": "h", "hostname": "x", "distro": "debian", "manualDistro": "kali",
            "distroMode": "manual", "iconMode": "custom", "iconId": "router", "iconColorMode": "manual", "iconColor": "lime"}));
        // The same choice again writes nothing.
        let (n, ..) = edit(&s, IconSource::Glyph("router".into()), IconColor::Palette("lime".into()));
        assert_eq!(n, 0);

        let (_, h, s) = edit(&s, IconSource::Os("alpine".into()), IconColor::Custom("#00FF88".into()));
        assert_eq!(h, json!({"id": "h", "label": "h", "hostname": "x", "distro": "debian", "manualDistro": "alpine",
            "distroMode": "manual", "iconMode": "auto", "iconColorMode": "manual", "iconColorCustom": "#00ff88"}));

        let (_, h, _) = edit(&s, IconSource::Auto, IconColor::Auto);
        assert_eq!(h, json!({"id": "h", "label": "h", "hostname": "x", "distro": "debian", "manualDistro": "alpine",
            "distroMode": "auto"}));

        let host = crate::hosts::entity(&base, "hosts", "h").unwrap();
        assert!(appearance_mutations("h", &host, &IconSource::Os("windows".into()), &IconColor::Auto).is_err());
        assert!(appearance_mutations("h", &host, &IconSource::Auto, &IconColor::Custom("red".into())).is_err());
    }

    #[test]
    fn detection_writes_only_a_new_value() {
        let s = apply_batch(&State::default(), "desk", 1, &[Mutation::EntityUpsert {
            collection: "hosts".into(),
            entity_id: "h".into(),
            value: obj(json!({"label": "h", "distro": "ubuntu"})),
            position: Some(json!(0)),
        }])
        .unwrap();
        assert!(detected_os_mutations(&s, "h", "ubuntu").is_empty());
        assert!(detected_os_mutations(&s, "h", "plan9").is_empty());
        assert!(detected_os_mutations(&s, "gone", "debian").is_empty());
        let ms = detected_os_mutations(&s, "h", "Debian");
        let s = apply_batch(&s, "yut", 2, &ms).unwrap();
        assert_eq!(materialize_payload(&s, 0).unwrap()["hosts"][0]["distro"], json!("debian"));
        assert!(skip_probe(&obj(json!({"distro": "huawei"}))));
        assert!(skip_probe(&obj(json!({"deviceType": "network"}))));
        assert!(!skip_probe(&obj(json!({"distro": "debian"}))));
    }
}

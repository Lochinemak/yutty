//! The sync file on a WebDAV server (`docs/protocol/webdav.md`): where the
//! file lives, how requests authenticate (Basic, Digest per RFC 7616, or a
//! bearer token) and what a response means. No I/O: the app sends the
//! requests and hands the responses back.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use md5::Md5;
use sha2::{Digest as _, Sha256};

use crate::s3::{Download, SYNC_FILE_NAME};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthType {
    Basic,
    Digest,
    Token,
}

impl AuthType {
    /// The desktop's names (`basic` when absent or unknown).
    pub fn parse(s: Option<&str>) -> AuthType {
        match s {
            Some("digest") => AuthType::Digest,
            Some("token") => AuthType::Token,
            _ => AuthType::Basic,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AuthType::Basic => "basic",
            AuthType::Digest => "digest",
            AuthType::Token => "token",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebDavConfig {
    /// The folder the desktop syncs into, as typed.
    pub endpoint: String,
    pub auth_type: AuthType,
    pub username: String,
    pub password: String,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebDavError {
    #[error("invalid WebDAV settings: {0}")]
    Config(String),
    #[error("the WebDAV server refused the credentials: {0}")]
    Credentials(String),
    #[error("WebDAV request failed: {0}")]
    Http(String),
}

/// The sync file's URL: the endpoint (`https://` added when it has no
/// scheme, trailing slashes removed) followed by `/netcatty-vault.json`.
pub fn file_url(config: &WebDavConfig) -> Result<String, WebDavError> {
    let raw = config.endpoint.trim();
    if raw.is_empty() {
        return Err(WebDavError::Config("the server address is required".into()));
    }
    let lower = raw.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https", &raw[8..])
    } else if lower.starts_with("http://") {
        ("http", &raw[7..])
    } else if raw.contains("://") {
        return Err(WebDavError::Config(format!("unsupported scheme in {raw}")));
    } else {
        ("https", raw)
    };
    let cut = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(cut);
    if authority.is_empty() || authority.contains(['?', '#', ' ', '\\']) {
        return Err(WebDavError::Config(format!("invalid server address {raw}")));
    }
    if authority.contains('@') {
        return Err(WebDavError::Config("put the user name and password in their own fields, not in the address".into()));
    }
    if path.contains(['?', '#']) {
        return Err(WebDavError::Config(format!("the address cannot have a query: {raw}")));
    }
    let path = encode_path(path.trim_end_matches('/'));
    Ok(format!("{scheme}://{authority}{path}/{SYNC_FILE_NAME}"))
}

/// Percent-encodes what cannot appear in a URL path as typed (spaces,
/// non-ASCII), keeping existing `%XX` escapes and the reserved characters.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(b as char),
            b'-' | b'.' | b'_' | b'~' | b'/' | b'%' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b','
            | b';' | b'=' | b':' | b'@' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The request target of `url` (its path), as Digest signs it.
fn request_target(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.find('/').map_or("/", |i| &rest[i..])
}

/// `Authorization: Basic` with the credentials in UTF-8 (RFC 7617).
pub fn basic(username: &str, password: &str) -> String {
    format!("Basic {}", B64.encode(format!("{username}:{password}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestAlgorithm {
    Md5,
    Md5Sess,
    Sha256,
    Sha256Sess,
}

impl DigestAlgorithm {
    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_uppercase().as_str() {
            "MD5" => Some(Self::Md5),
            "MD5-SESS" => Some(Self::Md5Sess),
            "SHA-256" => Some(Self::Sha256),
            "SHA-256-SESS" => Some(Self::Sha256Sess),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Md5Sess => "MD5-sess",
            Self::Sha256 => "SHA-256",
            Self::Sha256Sess => "SHA-256-sess",
        }
    }

    fn sess(self) -> bool {
        matches!(self, Self::Md5Sess | Self::Sha256Sess)
    }

    fn strength(self) -> u8 {
        match self {
            Self::Md5 | Self::Md5Sess => 1,
            Self::Sha256 | Self::Sha256Sess => 2,
        }
    }

    fn hash(self, data: &str) -> String {
        let bytes: Vec<u8> = match self {
            Self::Md5 | Self::Md5Sess => Md5::digest(data.as_bytes()).to_vec(),
            Self::Sha256 | Self::Sha256Sess => Sha256::digest(data.as_bytes()).to_vec(),
        };
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// A server's Digest challenge, with the requests made under its nonce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestChallenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    pub algorithm: DigestAlgorithm,
    /// The server offers `qop=auth`. Without it, the RFC 2069 form is used.
    pub qop_auth: bool,
    /// How many requests used this nonce (`nc`).
    pub count: u32,
}

/// Splits `WWW-Authenticate` values into challenges: the scheme and its
/// parameters (names lower-cased). One value may hold several challenges.
fn challenges(values: &[String]) -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for value in values {
        let s = value.as_bytes();
        let mut i = 0;
        let skip = |i: &mut usize, also_comma: bool| {
            while *i < s.len() && (s[*i] == b' ' || s[*i] == b'\t' || (also_comma && s[*i] == b',')) {
                *i += 1;
            }
        };
        loop {
            skip(&mut i, true);
            if i >= s.len() {
                break;
            }
            let start = i;
            while i < s.len() && !matches!(s[i], b' ' | b'\t' | b',' | b'=') {
                i += 1;
            }
            let word = &value[start..i];
            skip(&mut i, false);
            if i < s.len() && s[i] == b'=' {
                // A parameter of the current challenge.
                i += 1;
                skip(&mut i, false);
                let v = if i < s.len() && s[i] == b'"' {
                    i += 1;
                    let mut v = String::new();
                    while i < s.len() && s[i] != b'"' {
                        if s[i] == b'\\' && i + 1 < s.len() {
                            i += 1;
                        }
                        let ch = value[i..].chars().next().expect("in bounds");
                        v.push(ch);
                        i += ch.len_utf8();
                    }
                    i += 1;
                    v
                } else {
                    let start = i;
                    while i < s.len() && s[i] != b',' {
                        i += 1;
                    }
                    value[start..i].trim().to_string()
                };
                if let Some(last) = out.last_mut() {
                    last.1.push((word.to_ascii_lowercase(), v));
                }
            } else if !word.is_empty() {
                out.push((word.to_string(), Vec::new()));
            } else {
                i += 1;
            }
        }
    }
    out
}

/// The strongest Digest challenge Yutty can answer among `values` (the
/// `WWW-Authenticate` headers of a `401`). `None` when there is none, for
/// instance when the server only offers Basic.
pub fn parse_digest(values: &[String]) -> Option<DigestChallenge> {
    challenges(values)
        .into_iter()
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("digest"))
        .filter_map(|(_, params)| {
            let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            let algorithm = match get("algorithm") {
                None => DigestAlgorithm::Md5,
                Some(a) => DigestAlgorithm::parse(&a)?,
            };
            let qop = get("qop");
            let qop_auth = qop.as_deref().is_some_and(|q| q.split(',').any(|t| t.trim().eq_ignore_ascii_case("auth")));
            // A server that only offers auth-int (body hashing) is not supported.
            if qop.is_some() && !qop_auth {
                return None;
            }
            Some(DigestChallenge {
                realm: get("realm").unwrap_or_default(),
                nonce: get("nonce")?,
                opaque: get("opaque"),
                algorithm,
                qop_auth,
                count: 0,
            })
        })
        .max_by_key(|c| c.algorithm.strength())
}

fn quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The `Authorization: Digest` value for one request (RFC 7616 §3.4),
/// counting it against the challenge's nonce.
pub fn digest(c: &mut DigestChallenge, username: &str, password: &str, method: &str, url: &str, cnonce: &str) -> String {
    c.count += 1;
    let nc = format!("{:08x}", c.count);
    let uri = request_target(url);
    let h = |s: &str| c.algorithm.hash(s);
    let mut ha1 = h(&format!("{username}:{}:{password}", c.realm));
    if c.algorithm.sess() {
        ha1 = h(&format!("{ha1}:{}:{cnonce}", c.nonce));
    }
    let ha2 = h(&format!("{method}:{uri}"));
    let response = if c.qop_auth {
        h(&format!("{ha1}:{}:{nc}:{cnonce}:auth:{ha2}", c.nonce))
    } else {
        h(&format!("{ha1}:{}:{ha2}", c.nonce))
    };
    let mut out = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={}, response=\"{response}\"",
        quote(username),
        quote(&c.realm),
        quote(&c.nonce),
        quote(uri),
        c.algorithm.name(),
    );
    if c.qop_auth {
        out.push_str(&format!(", qop=auth, nc={nc}, cnonce=\"{cnonce}\""));
    }
    if let Some(o) = &c.opaque {
        out.push_str(&format!(", opaque=\"{}\"", quote(o)));
    }
    out
}

/// A fresh client nonce.
pub fn new_cnonce() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// A request for the app to send as is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// The `Authorization` value for a request, when one can be sent before the
/// server asks: Basic and token always; Digest once a challenge is known.
pub fn authorization(config: &WebDavConfig, challenge: Option<&mut DigestChallenge>, method: &str, url: &str) -> Option<String> {
    match config.auth_type {
        AuthType::Basic => Some(basic(&config.username, &config.password)),
        AuthType::Token => Some(format!("Bearer {}", config.token.trim())),
        AuthType::Digest => challenge.map(|c| digest(c, &config.username, &config.password, method, url, &new_cnonce())),
    }
}

fn check(config: &WebDavConfig) -> Result<(), WebDavError> {
    match config.auth_type {
        AuthType::Token if config.token.trim().is_empty() => Err(WebDavError::Config("a token is required".into())),
        _ => Ok(()),
    }
}

/// `GET` of the sync file. With `etag`, asks for `304` when it is unchanged.
pub fn download_request(config: &WebDavConfig, challenge: Option<&mut DigestChallenge>, etag: Option<&str>) -> Result<Request, WebDavError> {
    check(config)?;
    let url = file_url(config)?;
    let mut headers = Vec::new();
    if let Some(a) = authorization(config, challenge, "GET", &url) {
        headers.push(("Authorization".into(), a));
    }
    if let Some(e) = etag.filter(|e| !e.is_empty()) {
        headers.push(("If-None-Match".into(), e.to_string()));
    }
    Ok(Request { method: "GET".into(), url, headers })
}

/// `PUT` replacing the sync file. `if_match` is an `ETag` read before, or
/// `*` (replace only if a file is there: Yutty never creates it).
pub fn upload_request(config: &WebDavConfig, challenge: Option<&mut DigestChallenge>, if_match: Option<&str>) -> Result<Request, WebDavError> {
    check(config)?;
    let url = file_url(config)?;
    // The desktop's content type.
    let mut headers = vec![("Content-Type".to_string(), "application/octet-stream".to_string())];
    if let Some(a) = authorization(config, challenge, "PUT", &url) {
        headers.push(("Authorization".into(), a));
    }
    if let Some(e) = if_match.filter(|e| !e.is_empty()) {
        headers.push(("If-Match".into(), e.to_string()));
    }
    Ok(Request { method: "PUT".into(), url, headers })
}

/// The `If-Match` to send for a file read with `etag`: the tag itself when
/// it is a strong one (`If-Match` compares strongly, so a weak tag would
/// never match), otherwise `*`.
pub fn if_match_for(etag: Option<&str>) -> String {
    match etag.map(str::trim) {
        Some(e) if !e.is_empty() && !e.starts_with("W/") => e.to_string(),
        _ => "*".to_string(),
    }
}

/// Pads `body` with spaces to `min_len`: some servers overwrite in place
/// without truncating, which would leave the tail of a longer old file
/// after the JSON. Parsers ignore trailing whitespace.
pub fn pad(mut body: Vec<u8>, min_len: usize) -> Vec<u8> {
    if body.len() < min_len {
        body.resize(min_len, b' ');
    }
    body
}

fn error_for(status: u16) -> WebDavError {
    let msg = match status {
        401 => "HTTP 401 (wrong user name, password or token)".to_string(),
        403 => "HTTP 403 (no access to this folder)".to_string(),
        507 => "HTTP 507 (the server is out of space)".to_string(),
        s if (300..400).contains(&s) => format!("HTTP {s} (the server redirects; check the address)"),
        s => format!("HTTP {s}"),
    };
    if status == 401 || status == 403 { WebDavError::Credentials(msg) } else { WebDavError::Http(msg) }
}

pub fn classify_download(status: u16, body: Vec<u8>) -> Result<Download, WebDavError> {
    match status {
        200..=299 if body.iter().all(u8::is_ascii_whitespace) => Ok(Download::Missing),
        200..=299 => Ok(Download::File(body)),
        304 => Ok(Download::Unchanged),
        404 => Ok(Download::Missing),
        // The folder is a collection Yutty cannot list: still no file.
        _ => Err(error_for(status)),
    }
}

/// What a `PUT` of the sync file returned.
#[derive(Debug, PartialEq, Eq)]
pub enum Upload {
    Stored,
    /// `412` (the file is not the one we read) or `423` (locked by someone
    /// else): read it again and retry.
    Conflict,
    /// `404`, or `409` (the folder is gone): the file was deleted meanwhile.
    /// Yutty never creates it.
    Gone,
}

pub fn classify_upload(status: u16) -> Result<Upload, WebDavError> {
    match status {
        200..=299 => Ok(Upload::Stored),
        412 | 423 => Ok(Upload::Conflict),
        404 | 409 => Ok(Upload::Gone),
        s => Err(error_for(s)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(endpoint: &str) -> WebDavConfig {
        WebDavConfig {
            endpoint: endpoint.into(),
            auth_type: AuthType::Basic,
            username: "user".into(),
            password: "pässwörd".into(),
            token: String::new(),
        }
    }

    #[test]
    fn urls() {
        assert_eq!(file_url(&cfg(" dav.example.com/remote.php/dav/ ")).unwrap(), "https://dav.example.com/remote.php/dav/netcatty-vault.json");
        assert_eq!(file_url(&cfg("HTTP://10.0.2.2:8080")).unwrap(), "http://10.0.2.2:8080/netcatty-vault.json");
        assert_eq!(file_url(&cfg("https://h/a b/ü//")).unwrap(), "https://h/a%20b/%C3%BC/netcatty-vault.json");
        assert_eq!(file_url(&cfg("https://h/a%20b")).unwrap(), "https://h/a%20b/netcatty-vault.json");
        assert!(file_url(&cfg("")).is_err());
        assert!(file_url(&cfg("ftp://h")).is_err());
        assert!(file_url(&cfg("https://u:p@h/")).is_err());
        assert!(file_url(&cfg("https://h/?x=1")).is_err());
        assert_eq!(request_target("https://h:8443/a/b.json"), "/a/b.json");
    }

    #[test]
    fn basic_is_utf8_and_token_is_bearer() {
        assert_eq!(basic("user", "pässwörd"), "Basic dXNlcjpww6Rzc3fDtnJk");
        let mut c = cfg("h");
        let r = download_request(&c, None, Some("\"e1\"")).unwrap();
        assert_eq!(r.headers[0], ("Authorization".into(), "Basic dXNlcjpww6Rzc3fDtnJk".into()));
        assert_eq!(r.headers[1], ("If-None-Match".into(), "\"e1\"".into()));
        c.auth_type = AuthType::Token;
        assert!(download_request(&c, None, None).is_err());
        c.token = " t0k ".into();
        let r = upload_request(&c, None, Some("*")).unwrap();
        assert_eq!(r.method, "PUT");
        assert!(r.headers.contains(&("Authorization".into(), "Bearer t0k".into())));
        assert!(r.headers.contains(&("If-Match".into(), "*".into())));
        // Digest without a challenge yet: no header, the server will ask.
        c.auth_type = AuthType::Digest;
        assert!(download_request(&c, None, None).unwrap().headers.is_empty());
    }

    #[test]
    fn digest_rfc7616_examples() {
        // RFC 7616 §3.9.1, MD5 and SHA-256 with the same inputs.
        let header = |alg: &str| {
            vec![format!(
                "Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", algorithm={alg}, nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\""
            )]
        };
        let cnonce = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
        let mut c = parse_digest(&header("MD5")).unwrap();
        let out = digest(&mut c, "Mufasa", "Circle of Life", "GET", "http://www.example.org/dir/index.html", cnonce);
        assert!(out.contains("response=\"8ca523f5e9506fed4657c9700eebdbec\""), "{out}");
        assert!(out.contains("nc=00000001") && out.contains("uri=\"/dir/index.html\"") && out.contains("opaque=\"FQhe"));
        let mut c = parse_digest(&header("SHA-256")).unwrap();
        let out = digest(&mut c, "Mufasa", "Circle of Life", "GET", "http://www.example.org/dir/index.html", cnonce);
        assert!(out.contains("response=\"753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1\""), "{out}");
        // The count goes up with each request under one nonce.
        digest(&mut c, "Mufasa", "Circle of Life", "GET", "http://www.example.org/", cnonce);
        assert_eq!(c.count, 2);
    }

    #[test]
    fn digest_rfc2617_example_and_challenge_parsing() {
        let mut c = parse_digest(&[r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#.into()]).unwrap();
        let out = digest(&mut c, "Mufasa", "Circle Of Life", "GET", "http://h/dir/index.html", "0a4f113b");
        assert!(out.contains("response=\"6629fae49393a05397450978507c4ef1\""), "{out}");
        // Without qop: the RFC 2069 form.
        let mut c = parse_digest(&["Digest realm=\"r\", nonce=\"n\"".into()]).unwrap();
        assert!(!c.qop_auth);
        assert!(!digest(&mut c, "u", "p", "GET", "http://h/x", "c").contains("qop="));
        // Basic only, no nonce, unknown algorithm, auth-int only: nothing to answer.
        assert!(parse_digest(&["Basic realm=\"x\"".into()]).is_none());
        assert!(parse_digest(&["Digest realm=\"x\"".into()]).is_none());
        assert!(parse_digest(&["Digest realm=\"x\", nonce=\"n\", algorithm=SHA-512-256".into()]).is_none());
        assert!(parse_digest(&["Digest realm=\"x\", nonce=\"n\", qop=\"auth-int\"".into()]).is_none());
        // Several challenges, in one header or several: the strongest wins.
        let both = parse_digest(&[
            "Basic realm=\"b\", Digest realm=\"r\", nonce=\"n1\", algorithm=MD5, qop=\"auth\"".into(),
            "Digest realm=\"r\", nonce=\"n2\", algorithm=SHA-256, qop=\"auth\", stale=false".into(),
        ])
        .unwrap();
        assert_eq!((both.nonce.as_str(), both.algorithm), ("n2", DigestAlgorithm::Sha256));
        let one = parse_digest(&["Basic realm=\"b\", Digest realm=\"r \\\"q\\\"\", nonce=\"n1\"".into()]).unwrap();
        assert_eq!((one.realm.as_str(), one.nonce.as_str()), ("r \"q\"", "n1"));
    }

    #[test]
    fn responses_and_preconditions() {
        assert_eq!(classify_download(200, b"{}".to_vec()).unwrap(), Download::File(b"{}".to_vec()));
        assert_eq!(classify_download(200, b"  \n".to_vec()).unwrap(), Download::Missing);
        assert_eq!(classify_download(404, vec![]).unwrap(), Download::Missing);
        assert_eq!(classify_download(304, vec![]).unwrap(), Download::Unchanged);
        assert!(matches!(classify_download(401, vec![]), Err(WebDavError::Credentials(_))));
        assert!(matches!(classify_download(301, vec![]), Err(WebDavError::Http(m)) if m.contains("redirect")));
        assert_eq!(classify_upload(204).unwrap(), Upload::Stored);
        assert_eq!(classify_upload(412).unwrap(), Upload::Conflict);
        assert_eq!(classify_upload(409).unwrap(), Upload::Gone);
        assert!(matches!(classify_upload(507), Err(WebDavError::Http(_))));
        assert_eq!(if_match_for(Some("\"e1\"")), "\"e1\"");
        assert_eq!(if_match_for(Some("W/\"e1\"")), "*");
        assert_eq!(if_match_for(None), "*");
        assert_eq!(pad(b"ab".to_vec(), 4), b"ab  ");
        assert_eq!(pad(b"abc".to_vec(), 2), b"abc");
    }
}

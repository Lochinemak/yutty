//! The sync file on S3-compatible storage (`docs/protocol/s3.md`): where the
//! object lives, signed requests (AWS Signature Version 4, from the public
//! AWS specification) and what a response means. No I/O: the app sends the
//! request and hands the response back.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

pub const SYNC_FILE_NAME: &str = "netcatty-vault.json";
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    pub prefix: Option<String>,
    /// Path-style addressing (the desktop's default).
    pub force_path_style: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum S3Error {
    #[error("invalid S3 settings: {0}")]
    Config(String),
    #[error("S3 refused the credentials: {0}")]
    Credentials(String),
    #[error("S3 request failed: {0}")]
    Http(String),
}

/// A request for the app to send as is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRequest {
    pub method: String,
    pub url: String,
    /// Every header to send (the HTTP stack adds `Host` from the URL).
    pub headers: Vec<(String, String)>,
}

/// `<prefix>/netcatty-vault.json`, the prefix trimmed of whitespace and of
/// leading and trailing slashes.
pub fn object_key(config: &S3Config) -> String {
    let prefix = config.prefix.as_deref().unwrap_or("").trim().trim_matches('/');
    if prefix.is_empty() { SYNC_FILE_NAME.to_string() } else { format!("{prefix}/{SYNC_FILE_NAME}") }
}

fn region(config: &S3Config) -> &str {
    let r = config.region.trim();
    if r.is_empty() { "us-east-1" } else { r }
}

/// Percent-encodes everything but `A-Z a-z 0-9 - _ . ~`, keeping `/`
/// between segments.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

struct Endpoint {
    scheme: &'static str,
    /// `host[:port]`, default ports dropped, host lower-cased.
    authority: String,
    /// No trailing slash; empty or starting with `/`.
    path: String,
}

fn endpoint(config: &S3Config) -> Result<Endpoint, S3Error> {
    let raw = config.endpoint.trim();
    let raw = if raw.is_empty() { format!("https://s3.{}.amazonaws.com", region(config)) } else { raw.to_string() };
    let lower = raw.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https", &raw[8..])
    } else if lower.starts_with("http://") {
        ("http", &raw[7..])
    } else if raw.contains("://") {
        return Err(S3Error::Config(format!("unsupported endpoint scheme in {raw}")));
    } else {
        ("https", raw.as_str())
    };
    let cut = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(cut);
    if authority.is_empty() || authority.contains(['@', '?', '#', ' ']) || path.contains(['?', '#']) {
        return Err(S3Error::Config(format!("invalid endpoint {raw}")));
    }
    let mut authority = authority.to_ascii_lowercase();
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    if let Some(host) = authority.strip_suffix(default_port) {
        authority = host.to_string();
    }
    Ok(Endpoint { scheme, authority, path: path.trim_end_matches('/').to_string() })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// `YYYYMMDD'T'HHMMSS'Z'` for a Unix time.
pub fn amz_date(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs = unix_secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// The `Authorization` value for one request. `headers` are the headers to
/// sign (names in any case); `canonical_uri` is the already-encoded path.
#[allow(clippy::too_many_arguments)]
pub fn authorization(
    method: &str,
    canonical_uri: &str,
    headers: &[(String, String)],
    payload_hash: &str,
    access_key_id: &str,
    secret_access_key: &str,
    region: &str,
    amz_date: &str,
) -> String {
    let mut h: Vec<(String, String)> =
        headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    h.sort();
    let canonical_headers: String = h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed: Vec<&str> = h.iter().map(|(k, _)| k.as_str()).collect();
    let signed = signed.join(";");
    let canonical = format!("{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed}\n{payload_hash}");
    let date = &amz_date[..8];
    let scope = format!("{date}/{region}/s3/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha256_hex(canonical.as_bytes()));
    let k = hmac(format!("AWS4{secret_access_key}").as_bytes(), date);
    let k = hmac(&k, region);
    let k = hmac(&k, "s3");
    let k = hmac(&k, "aws4_request");
    let signature = hex(&hmac(&k, &to_sign));
    format!("AWS4-HMAC-SHA256 Credential={access_key_id}/{scope}, SignedHeaders={signed}, Signature={signature}")
}

/// A signed `GET` of the sync file. With `etag`, asks for `304` when the
/// object is unchanged.
pub fn download_request(config: &S3Config, unix_secs: i64, etag: Option<&str>) -> Result<SignedRequest, S3Error> {
    let mut req = signed_request(config, "GET", unix_secs, EMPTY_SHA256, vec![])?;
    if let Some(e) = etag.filter(|e| !e.is_empty()) {
        req.headers.push(("if-none-match".into(), e.to_string()));
    }
    Ok(req)
}

/// A signed `PUT` replacing the sync file with `body`. With `if_match`, the
/// store refuses (`412`) when the object is no longer the one we read.
/// Like the desktop: `Content-Type: application/json`, no checksum headers.
pub fn upload_request(config: &S3Config, unix_secs: i64, body: &[u8], if_match: Option<&str>) -> Result<SignedRequest, S3Error> {
    // Signed like the AWS CLI signs them.
    let mut extra = vec![("content-type".to_string(), "application/json".to_string())];
    if let Some(e) = if_match.filter(|e| !e.is_empty()) {
        extra.push(("if-match".to_string(), e.to_string()));
    }
    signed_request(config, "PUT", unix_secs, &sha256_hex(body), extra)
}

fn signed_request(
    config: &S3Config,
    method: &str,
    unix_secs: i64,
    payload_hash: &str,
    extra: Vec<(String, String)>,
) -> Result<SignedRequest, S3Error> {
    let bucket = config.bucket.trim();
    if bucket.is_empty() {
        return Err(S3Error::Config("bucket is required".into()));
    }
    if config.access_key_id.trim().is_empty() || config.secret_access_key.is_empty() {
        return Err(S3Error::Config("access key and secret are required".into()));
    }
    let ep = endpoint(config)?;
    let key = encode_path(&object_key(config));
    let (host, path) = if config.force_path_style {
        (ep.authority.clone(), format!("{}/{}/{key}", ep.path, encode_path(bucket)))
    } else {
        if bucket.contains(['/', ':', '@']) {
            return Err(S3Error::Config("bucket name cannot be used as a host name".into()));
        }
        (format!("{}.{}", bucket.to_ascii_lowercase(), ep.authority), format!("{}/{key}", ep.path))
    };
    let date = amz_date(unix_secs);
    let mut signed = vec![
        ("host".to_string(), host.clone()),
        ("x-amz-content-sha256".to_string(), payload_hash.to_string()),
        ("x-amz-date".to_string(), date.clone()),
    ];
    if let Some(t) = config.session_token.as_deref().filter(|t| !t.trim().is_empty()) {
        signed.push(("x-amz-security-token".to_string(), t.trim().to_string()));
    }
    signed.extend(extra);
    let auth = authorization(
        method,
        &path,
        &signed,
        payload_hash,
        config.access_key_id.trim(),
        &config.secret_access_key,
        region(config),
        &date,
    );
    let mut headers: Vec<(String, String)> = signed.into_iter().filter(|(k, _)| k != "host").collect();
    headers.push(("authorization".into(), auth));
    Ok(SignedRequest { method: method.into(), url: format!("{}://{host}{path}", ep.scheme), headers })
}

/// What a `GET` of the sync file returned.
#[derive(Debug, PartialEq, Eq)]
pub enum Download {
    /// `304`: the object is what we read last time.
    Unchanged,
    /// No object (or an empty one): the desktop has not synced here.
    Missing,
    File(Vec<u8>),
}

fn xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some(xml[start..end].trim()).filter(|s| !s.is_empty())
}

pub fn classify_download(status: u16, body: Vec<u8>) -> Result<Download, S3Error> {
    match status {
        200..=299 if body.iter().all(u8::is_ascii_whitespace) => Ok(Download::Missing),
        200..=299 => Ok(Download::File(body)),
        304 => Ok(Download::Unchanged),
        404 => Ok(Download::Missing),
        _ => Err(error_for(status, &String::from_utf8_lossy(&body))),
    }
}

/// What a `PUT` of the sync file returned.
#[derive(Debug, PartialEq, Eq)]
pub enum Upload {
    /// Stored; the new object's `ETag` comes from the response header.
    Stored,
    /// `412`/`409`: someone replaced the file since we read it (or a
    /// concurrent conditional write won). Read it again and retry.
    Conflict,
    /// `404` to a conditional write: the object was deleted meanwhile. We
    /// never create the file, so this ends the cycle.
    Gone,
    /// The store does not implement `If-Match`. Retry without it; the
    /// verification download still catches concurrent writers.
    IfMatchUnsupported,
}

pub fn classify_upload(status: u16, body: &[u8], conditional: bool) -> Result<Upload, S3Error> {
    let text = String::from_utf8_lossy(body);
    let code = xml_tag(&text, "Code");
    match status {
        200..=299 => Ok(Upload::Stored),
        409 | 412 if conditional => Ok(Upload::Conflict),
        404 if conditional => Ok(Upload::Gone),
        501 if conditional => Ok(Upload::IfMatchUnsupported),
        400 if conditional && code == Some("NotImplemented") => Ok(Upload::IfMatchUnsupported),
        _ => Err(error_for(status, &text)),
    }
}

fn error_for(status: u16, text: &str) -> S3Error {
    let msg = xml_tag(text, "Message").or_else(|| xml_tag(text, "Code")).map(str::to_string);
    let msg = msg.unwrap_or_else(|| format!("HTTP {status}"));
    if status == 401 || status == 403 { S3Error::Credentials(msg) } else { S3Error::Http(msg) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(endpoint: &str, path_style: bool) -> S3Config {
        S3Config {
            endpoint: endpoint.into(),
            region: "eu-west-3".into(),
            bucket: "my-bucket".into(),
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
            prefix: Some(" /a/b/ ".into()),
            force_path_style: path_style,
        }
    }

    #[test]
    fn keys_urls_and_dates() {
        let mut c = cfg("minio.lan:9000/", true);
        assert_eq!(object_key(&c), "a/b/netcatty-vault.json");
        c.prefix = Some("a//b".into());
        assert_eq!(object_key(&c), "a//b/netcatty-vault.json");
        c.prefix = None;
        let r = download_request(&c, 0, Some("\"abc\"")).unwrap();
        assert_eq!(r.url, "https://minio.lan:9000/my-bucket/netcatty-vault.json");
        assert!(r.headers.contains(&("if-none-match".into(), "\"abc\"".into())));
        assert_eq!(download_request(&cfg("HTTPS://S3.Example.com:443", false), 0, None).unwrap().url,
            "https://my-bucket.s3.example.com/a/b/netcatty-vault.json");
        assert_eq!(download_request(&cfg("", true), 0, None).unwrap().url,
            "https://s3.eu-west-3.amazonaws.com/my-bucket/a/b/netcatty-vault.json");
        assert!(download_request(&cfg("ftp://x", true), 0, None).is_err());
        assert!(download_request(&cfg("http://u@x", true), 0, None).is_err());

        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(951_782_400), "20000229T000000Z");
        assert_eq!(amz_date(1_796_750_992), "20261208T172952Z");
    }

    // Vectors captured from the AWS CLI (botocore), an independent signer,
    // against a local recorder (conformance/s3.test.ts repeats this live).
    #[test]
    fn signatures_match_botocore() {
        let h = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let a = authorization(
            "GET",
            "/base/my-bucket/pre%20fix/%C3%BC%2B%3D/netcatty-vault.json",
            &h(&[("Host", "127.0.0.1:9911"), ("x-amz-checksum-mode", "ENABLED"), ("X-Amz-Content-SHA256", EMPTY_SHA256),
                 ("X-Amz-Date", "20261208T172952Z")]),
            EMPTY_SHA256, "AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "eu-west-3", "20261208T172952Z",
        );
        assert_eq!(a, "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261208/eu-west-3/s3/aws4_request, \
            SignedHeaders=host;x-amz-checksum-mode;x-amz-content-sha256;x-amz-date, \
            Signature=27d8f2a279ae3194ce142b4452edf1bcfe06f326db8a41a9a2f91f166bf9dd80");
        let a = authorization(
            "GET",
            "/b/netcatty-vault.json",
            &h(&[("Host", "127.0.0.1:9912"), ("x-amz-checksum-mode", "ENABLED"), ("X-Amz-Content-SHA256", EMPTY_SHA256),
                 ("X-Amz-Date", "20261208T173001Z"), ("X-Amz-Security-Token", "FQoGZXIvYXdzEXAMPLE//token=")]),
            EMPTY_SHA256, "AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "us-east-1", "20261208T173001Z",
        );
        assert!(a.ends_with("Signature=d8446afa5ff3b800ca9b9a8653540bff73033dbb4705439fd1d756c5b6d41af5"), "{a}");
        // The encoder agrees with botocore's path.
        assert_eq!(encode_path("base/my-bucket/pre fix/ü+=/netcatty-vault.json"),
            "base/my-bucket/pre%20fix/%C3%BC%2B%3D/netcatty-vault.json");
    }

    #[test]
    fn responses() {
        assert_eq!(classify_download(404, vec![]), Ok(Download::Missing));
        assert_eq!(classify_download(200, b" \n".to_vec()), Ok(Download::Missing));
        assert_eq!(classify_download(304, vec![]), Ok(Download::Unchanged));
        assert_eq!(classify_download(200, b"{}".to_vec()), Ok(Download::File(b"{}".to_vec())));
        assert_eq!(classify_download(403, b"<Error><Code>AccessDenied</Code><Message>nope</Message></Error>".to_vec()),
            Err(S3Error::Credentials("nope".into())));
        assert_eq!(classify_download(500, b"oops".to_vec()), Err(S3Error::Http("HTTP 500".into())));

        assert_eq!(classify_upload(200, b"", true), Ok(Upload::Stored));
        assert_eq!(classify_upload(412, b"", true), Ok(Upload::Conflict));
        assert_eq!(classify_upload(409, b"", true), Ok(Upload::Conflict));
        assert_eq!(classify_upload(404, b"", true), Ok(Upload::Gone));
        assert_eq!(classify_upload(501, b"", true), Ok(Upload::IfMatchUnsupported));
        assert_eq!(classify_upload(400, b"<Error><Code>NotImplemented</Code></Error>", true), Ok(Upload::IfMatchUnsupported));
        assert_eq!(classify_upload(412, b"", false), Err(S3Error::Http("HTTP 412".into())));
        assert_eq!(classify_upload(403, b"<Error><Code>SignatureDoesNotMatch</Code></Error>", true),
            Err(S3Error::Credentials("SignatureDoesNotMatch".into())));
    }

    // A conditional PUT signed by the AWS CLI (botocore) against a recorder.
    #[test]
    fn upload_matches_botocore() {
        let mut c = cfg("http://127.0.0.1:9931", true);
        c.prefix = Some("a b".into());
        let r = upload_request(&c, 1_796_752_216, br#"{"meta":{}}"#, Some("\"abc\"")).unwrap();
        assert_eq!((r.method.as_str(), r.url.as_str()), ("PUT", "http://127.0.0.1:9931/my-bucket/a%20b/netcatty-vault.json"));
        let get = |k: &str| r.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("x-amz-content-sha256"), Some("e687ef92c8b55cc7615daca748f6f7e97140d6de2260fc05f3b623ac4552653f"));
        assert_eq!(get("authorization"), Some("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261208/eu-west-3/s3/aws4_request, \
            SignedHeaders=content-type;host;if-match;x-amz-content-sha256;x-amz-date, \
            Signature=dea53684af9f87450a5a8315da181bf1d3477a7adc86f94e36e918283478fd33"));
        assert_eq!(get("if-match"), Some("\"abc\""));
        assert!(!upload_request(&c, 0, b"", None).unwrap().headers.iter().any(|(n, _)| n == "if-match"));
    }
}

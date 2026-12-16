//! OAuth 2.0 sign-in on the Mac: authorization code with PKCE and a 127.0.0.1 redirect, the
//! device flow, and refresh. Requests go through /usr/bin/curl with the form on stdin, so no
//! secret appears in a process list.

use super::{Provider, Token, now};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The fixed loopback redirect. Register http://127.0.0.1:47823/callback with the provider.
pub(crate) const REDIRECT_PORT: u16 = 47823;

pub(crate) fn redirect_uri() -> String {
    format!("http://127.0.0.1:{REDIRECT_PORT}/callback")
}

pub(crate) fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        let take = chunk.len() + 1;
        for i in 0..take {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

pub(crate) fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("system random source");
    b
}

pub(crate) fn pkce_verifier() -> String {
    b64url(&random(32))
}

pub(crate) fn pkce_challenge(verifier: &str) -> String {
    b64url(&Sha256::digest(verifier.as_bytes()))
}

/// Percent-encoding for a URL query or a form body (everything but the unreserved set).
pub(crate) fn pct(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn unpct(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// key=value pairs of a query string or form body.
pub(crate) fn parse_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (unpct(k), unpct(v))
        })
        .collect()
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{}={}", pct(k), pct(v))).collect::<Vec<_>>().join("&")
}

/// POST a form and read the JSON answer (a form-encoded answer is turned into a JSON object).
pub(crate) fn post_form(url: &str, pairs: &[(&str, &str)]) -> Result<(u16, Value), String> {
    // -q first: no curlrc, and no environment (proxies, CURL_HOME), so nothing can trace or
    // redirect the codes, secrets and tokens this carries.
    let mut child = Command::new("/usr/bin/curl")
        .env_clear()
        .args(["-q", "-sS", "--max-time", "30", "--proto", "=https,http", "--proto-redir", "=https", "-X", "POST"])
        .args(["-H", "Accept: application/json", "-H", "Content-Type: application/x-www-form-urlencoded"])
        .args(["--data-binary", "@-", "-w", "\n%{http_code}", "--"])
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(form(pairs).as_bytes()).map_err(|e| format!("curl: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Could not reach {}: {}", host_of(url), err.lines().next().unwrap_or("curl failed").trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    let code = code.trim().parse::<u16>().unwrap_or(0);
    let value = serde_json::from_str::<Value>(body).unwrap_or_else(|_| {
        Value::Object(parse_query(body.trim()).into_iter().map(|(k, v)| (k, Value::String(v))).collect())
    });
    Ok((code, value))
}

fn host_of(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or(url).split(['/', '?']).next().unwrap_or(url)
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn num_of(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
}

/// The provider's error, if the answer is one.
pub(crate) fn error_of(v: &Value) -> Option<String> {
    if v.get("ok") == Some(&Value::Bool(false)) {
        return Some(str_of(v, "error").unwrap_or("refused").to_string());
    }
    let e = str_of(v, "error")?;
    Some(match str_of(v, "error_description") {
        Some(d) => format!("{e}: {d}"),
        None => e.to_string(),
    })
}

/// A token from the provider's answer. `old_refresh` is kept when the provider does not rotate it.
pub(crate) fn parse_token(v: &Value, t: u64, old_refresh: &str) -> Result<Token, String> {
    if let Some(e) = error_of(v) {
        return Err(e);
    }
    // Slack puts a user token under authed_user.
    let src = match v.get("authed_user") {
        Some(u) if str_of(v, "access_token").is_none() && str_of(u, "access_token").is_some() => u,
        _ => v,
    };
    let access = str_of(src, "access_token").ok_or("The provider's answer had no access token.")?;
    if !access.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err("The provider's access token has characters DeskVM does not send.".into());
    }
    let expires_at = num_of(src, "expires_in").filter(|s| *s > 0).map(|s| t + s).unwrap_or(0);
    Ok(Token {
        access_token: access.to_string(),
        refresh_token: str_of(src, "refresh_token").unwrap_or(old_refresh).to_string(),
        expires_at,
        token_type: str_of(src, "token_type").unwrap_or("bearer").to_string(),
        scope: str_of(src, "scope").unwrap_or("").to_string(),
        connected_at: t,
        bound: String::new(), // set when stored
    })
}

pub(crate) fn open_browser(url: &str) {
    // Only web pages: a provider's reply must not open files or other apps.
    let base = url.split(['?', '#']).next().unwrap_or("");
    if url.len() <= 8192 && url.bytes().all(|b| b.is_ascii_graphic()) && super::valid_url(base) {
        let _ = Command::new("/usr/bin/open").arg(url).status();
    }
}

/// The authorization URL for the code flow.
pub(crate) fn authorize_url(p: &Provider, state: &str, challenge: &str) -> String {
    let sep = if p.authorize_url.contains('?') { '&' } else { '?' };
    let mut url = format!(
        "{}{sep}response_type=code&client_id={}&redirect_uri={}&state={}&code_challenge={}&code_challenge_method=S256",
        p.authorize_url,
        pct(&p.client_id),
        pct(&redirect_uri()),
        pct(state),
        pct(challenge)
    );
    if !p.scopes.is_empty() {
        url += &format!("&{}={}", p.scope_param, pct(&p.scopes));
    }
    for (k, v) in &p.extra_auth {
        url += &format!("&{}={}", pct(k), pct(v));
    }
    url
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>DeskVM</title><body style=\"font:15px -apple-system;margin:3em\">";

fn reply(stream: &mut std::net::TcpStream, status: &str, text: &str) {
    let body = format!("{PAGE}<p>{text}</p>");
    let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

/// Authorization code with PKCE: the Mac's browser signs in and comes back to 127.0.0.1.
pub(crate) fn code_flow(p: &Provider, secret: &str, browser: bool, say: &dyn Fn(&str)) -> Result<Token, String> {
    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT))
        .map_err(|e| format!("Could not listen on 127.0.0.1:{REDIRECT_PORT} for the sign-in ({e}). Is another sign-in open?"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let verifier = pkce_verifier();
    let state = super::hex(&random(16));
    let url = authorize_url(p, &state, &pkce_challenge(&verifier));
    if browser {
        open_browser(&url);
        say(&format!("Finish signing in to {} in your browser.", p.title));
    } else {
        say(&format!("Open this page on this Mac to sign in to {}: {url}", p.title));
    }
    let deadline = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if Instant::now() > deadline {
            return Err("The sign-in took longer than 5 minutes. Try again.".into());
        }
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = vec![0u8; 8192];
        let mut n = 0;
        while n < buf.len() {
            match stream.read(&mut buf[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => {
                    n += k;
                    if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
            }
        }
        let head = String::from_utf8_lossy(&buf[..n]);
        let target = head.lines().next().and_then(|l| l.split(' ').nth(1)).unwrap_or("");
        let Some(query) = target.strip_prefix("/callback?") else {
            reply(&mut stream, "404 Not Found", "Not here.");
            continue;
        };
        let q = parse_query(query);
        let get = |k: &str| q.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        if get("state").as_deref() != Some(state.as_str()) {
            reply(&mut stream, "400 Bad Request", "This sign-in does not match the one DeskVM started.");
            continue;
        }
        if let Some(e) = get("error") {
            reply(&mut stream, "200 OK", "The sign-in was not completed. You can close this tab.");
            return Err(match get("error_description") {
                Some(d) => format!("{e}: {d}"),
                None => e,
            });
        }
        let Some(code) = get("code") else {
            reply(&mut stream, "400 Bad Request", "No authorization code.");
            continue;
        };
        reply(&mut stream, "200 OK", &format!("Signed in to {}. You can close this tab and go back to DeskVM.", p.title));
        break code;
    };
    let redirect = redirect_uri();
    let (_, v) = post_form(
        &p.token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("client_id", &p.client_id),
            ("client_secret", secret),
            ("code_verifier", &verifier),
        ],
    )?;
    parse_token(&v, now(), "")
}

/// The device flow: the owner enters a short code on the provider's page.
pub(crate) fn device_flow(p: &Provider, secret: &str, browser: bool, say: &dyn Fn(&str)) -> Result<Token, String> {
    if p.device_url.is_empty() {
        return Err(format!("{} has no device sign-in.", p.title));
    }
    let (_, v) = post_form(&p.device_url, &[("client_id", &p.client_id), ("scope", &p.scopes)])?;
    if let Some(e) = error_of(&v) {
        return Err(e);
    }
    let device_code = str_of(&v, "device_code").ok_or("The provider did not start a device sign-in.")?.to_string();
    let user_code = str_of(&v, "user_code").unwrap_or("").to_string();
    let page = str_of(&v, "verification_uri").or_else(|| str_of(&v, "verification_url")).ok_or("The provider gave no sign-in page.")?.to_string();
    let mut interval = num_of(&v, "interval").unwrap_or(5).clamp(1, 60);
    let deadline = Instant::now() + Duration::from_secs(num_of(&v, "expires_in").unwrap_or(900).min(1800));
    if browser {
        open_browser(str_of(&v, "verification_uri_complete").unwrap_or(&page));
    }
    say(&format!("Enter the code {user_code} at {page} to connect {}.", p.title));
    loop {
        std::thread::sleep(Duration::from_secs(interval));
        if Instant::now() > deadline {
            return Err("The code expired before the sign-in finished. Try again.".into());
        }
        let (_, v) = post_form(
            &p.token_url,
            &[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", &device_code),
                ("client_id", &p.client_id),
                ("client_secret", secret),
            ],
        )?;
        match str_of(&v, "error") {
            Some("authorization_pending") => continue,
            Some("slow_down") => interval += 5,
            _ => return parse_token(&v, now(), ""),
        }
    }
}

/// A new access token from the refresh token.
pub(crate) fn refresh(p: &Provider, secret: &str, t: &Token) -> Result<Token, String> {
    let (_, v) = post_form(
        &p.token_url,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &t.refresh_token),
            ("client_id", &p.client_id),
            ("client_secret", secret),
        ],
    )?;
    let mut fresh = parse_token(&v, now(), &t.refresh_token)?;
    fresh.connected_at = t.connected_at;
    if fresh.scope.is_empty() {
        fresh.scope = t.scope.clone();
    }
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pkce_matches_rfc7636() {
        // RFC 7636 appendix B.
        assert_eq!(pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let v = pkce_verifier();
        assert_eq!(v.len(), 43);
        assert!(v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
        assert_ne!(v, pkce_verifier());
    }

    #[test]
    fn base64url_has_no_padding() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn query_round_trip() {
        let q = parse_query("code=a%2Fb+c&state=x&empty=&bad=%zz");
        assert_eq!(q[0], ("code".into(), "a/b c".into()));
        assert_eq!(q[2], ("empty".into(), "".into()));
        assert_eq!(q[3].1, "%zz");
        assert_eq!(pct("a b/c~"), "a%20b%2Fc~");
        assert_eq!(form(&[("a", "1"), ("secret", ""), ("b", "x y")]), "a=1&b=x%20y");
    }

    #[test]
    fn tokens_are_read_from_each_provider_shape() {
        let t = parse_token(&json!({"access_token":"gho_1","token_type":"bearer","scope":"repo"}), 100, "").unwrap();
        assert_eq!((t.access_token.as_str(), t.expires_at, t.refresh_token.as_str()), ("gho_1", 0, ""));
        let t = parse_token(&json!({"access_token":"a","expires_in":3600,"refresh_token":"r2"}), 100, "r1").unwrap();
        assert_eq!((t.expires_at, t.refresh_token.as_str()), (3700, "r2"));
        let t = parse_token(&json!({"access_token":"a","expires_in":"60"}), 100, "r1").unwrap();
        assert_eq!((t.expires_at, t.refresh_token.as_str()), (160, "r1"));
        let slack = json!({"ok":true,"authed_user":{"access_token":"xoxp-1","scope":"chat:write"}});
        assert_eq!(parse_token(&slack, 1, "").unwrap().access_token, "xoxp-1");
        assert!(parse_token(&json!({"ok":false,"error":"invalid_code"}), 1, "").unwrap_err().contains("invalid_code"));
        assert!(parse_token(&json!({"error":"bad_verification_code","error_description":"expired"}), 1, "").unwrap_err().contains("expired"));
        assert!(parse_token(&json!({"access_token":"a\r\nb"}), 1, "").is_err());
        assert!(parse_token(&json!({}), 1, "").is_err());
    }

    /// A one-request HTTP server on 127.0.0.1 answering `reply`; the join handle returns the request.
    fn serve_once(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/token", l.local_addr().unwrap().port());
        let h = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = c.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).into_owned();
                if let Some(pos) = text.find("\r\n\r\n") {
                    let len = text[..pos]
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break;
                    }
                }
            }
            write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
            String::from_utf8_lossy(&buf).into_owned()
        });
        (url, h)
    }

    #[test]
    fn refresh_keeps_an_unrotated_refresh_token() {
        let (url, h) = serve_once(r#"{"access_token":"new","expires_in":3600}"#);
        let mut p = super::super::preset("gitlab").unwrap();
        p.token_url = url;
        p.client_id = "cid".into();
        let old = Token { access_token: "old".into(), refresh_token: "r-1".into(), expires_at: 1, connected_at: 7, scope: "api".into(), ..Default::default() };
        let t = refresh(&p, "sec ret", &old).unwrap();
        let req = h.join().unwrap();
        assert!(req.starts_with("POST /token HTTP/1.1"), "{req}");
        assert!(req.ends_with("grant_type=refresh_token&refresh_token=r-1&client_id=cid&client_secret=sec%20ret"), "{req}");
        assert_eq!((t.access_token.as_str(), t.refresh_token.as_str(), t.connected_at, t.scope.as_str()), ("new", "r-1", 7, "api"));
        assert!(t.expires_at > now());
    }

    #[test]
    fn code_flow_checks_state_and_exchanges_with_the_verifier() {
        let (url, h) = serve_once(r#"{"access_token":"tok","refresh_token":"ref","expires_in":60,"token_type":"bearer"}"#);
        let mut p = super::super::preset("gitlab").unwrap();
        p.authorize_url = "http://127.0.0.1:1/authorize".into();
        p.token_url = url;
        p.client_id = "cid".into();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let flow = std::thread::spawn(move || code_flow(&p, "", false, &|m| tx.send(m.to_string()).unwrap()));
        let msg = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let page = msg.split_once(": ").unwrap().1.to_string();
        assert!(page.starts_with("http://127.0.0.1:1/authorize?response_type=code&client_id=cid"));
        let q = parse_query(page.split_once('?').unwrap().1);
        let state = q.iter().find(|(k, _)| k == "state").unwrap().1.clone();
        let challenge = q.iter().find(|(k, _)| k == "code_challenge").unwrap().1.clone();
        let visit = |path: &str| {
            let mut c = std::net::TcpStream::connect(("127.0.0.1", REDIRECT_PORT)).unwrap();
            write!(c, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = c.read_to_string(&mut out);
            out
        };
        assert!(visit("/callback?code=evil&state=other").starts_with("HTTP/1.1 400"));
        assert!(visit(&format!("/callback?code=abc&state={state}")).contains("Signed in"));
        let t = flow.join().unwrap().unwrap();
        assert_eq!((t.access_token.as_str(), t.refresh_token.as_str()), ("tok", "ref"));
        let req = h.join().unwrap();
        let form = parse_query(req.rsplit_once("\r\n\r\n").unwrap().1);
        let get = |k: &str| form.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default();
        assert_eq!((get("grant_type").as_str(), get("code").as_str()), ("authorization_code", "abc"));
        assert_eq!(get("redirect_uri"), redirect_uri());
        assert_eq!(pkce_challenge(&get("code_verifier")), challenge);
        assert!(get("client_secret").is_empty());
    }

    #[test]
    fn authorize_url_carries_pkce_and_scopes() {
        let mut p = super::super::preset("slack").unwrap();
        p.client_id = "123.456".into();
        p.scopes = "chat:write".into();
        let u = authorize_url(&p, "st", "ch");
        assert!(u.starts_with("https://slack.com/oauth/v2/authorize?response_type=code&client_id=123.456"));
        assert!(u.contains("&user_scope=chat%3Awrite") && u.contains("code_challenge=ch&code_challenge_method=S256"));
        assert!(u.contains(&format!("redirect_uri={}", pct(&redirect_uri()))));
    }
}

//! What trunk-pro asks web servers for: one client ([`agent`]) and one way of
//! saying why there's no answer. The registries and GitHub's releases, the
//! directory, license lookups, RadioReference, the corpus, Cloudflare Access's
//! keys. (An internet stream is a radio: it plays for days, over a client of
//! its own, [`crate::radio::stream`].)

use std::time::Duration;

use serde_json::Value;
use ureq::http::Response;
use ureq::Body;

/// A client that gives up after `limit` (None: never; a file of any size). An
/// error status is an answer like any other: its body says why ([`Answer::refused`]).
pub fn agent(limit: impl Into<Option<Duration>>) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(limit.into()).user_agent(concat!("trunk-pro/", env!("CARGO_PKG_VERSION"))).http_status_as_error(false).build().into()
}

/// `whom` couldn't be asked, or its answer broke off, for the user.
pub fn unreachable(whom: &str, e: impl std::fmt::Display) -> String {
    format!("Couldn't reach {whom} ({e}).")
}

/// Why [`agent`]'s request to `whom` has no answer, for the user: none in time, or it couldn't be reached.
fn no_answer(whom: &str, e: ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => format!("No answer from {whom} in time."),
        e => unreachable(whom, e),
    }
}

/// What a server answered.
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Answer {
    /// `r`'s status and body, at most `limit` bytes; `whom` was asked.
    pub fn read(whom: &str, limit: u64, r: Result<Response<Body>, ureq::Error>) -> Result<Answer, String> {
        let mut r = r.map_err(|e| no_answer(whom, e))?;
        let body = r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| no_answer(whom, e))?;
        Ok(Answer { status: r.status().as_u16(), body })
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Its body as JSON (null: it isn't).
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// Why it isn't what was asked for, for the user, after `what` failed ("The license lookup
    /// failed"): too many requests, the `error` our own services give, or its status.
    pub fn refused(&self, what: &str) -> String {
        match (self.status, self.json()["error"].as_str()) {
            (429, _) => format!("{what}: too many requests from this address for now. Try again later."),
            (_, Some(why)) => format!("{what}: {why}"),
            (status, None) => format!("{what}: HTTP {status}"),
        }
    }
}

/// GET `url`: its body, at most `limit` bytes.
pub fn get(url: &str, limit: u64, timeout: impl Into<Option<Duration>>) -> Result<Vec<u8>, String> {
    find(url, limit, timeout)?.ok_or_else(|| format!("{url}: HTTP 404"))
}

/// GET `url`: its body, at most `limit` bytes. None: there's nothing there (404).
pub fn find(url: &str, limit: u64, timeout: impl Into<Option<Duration>>) -> Result<Option<Vec<u8>>, String> {
    // (GitHub's API is asked for the version of its answers it says to ask for; the others don't mind.)
    let a = Answer::read(url, limit, agent(timeout).get(url).header("Accept", "application/vnd.github+json, */*").call())?;
    match a.status {
        404 => Ok(None),
        _ if a.ok() => Ok(Some(a.body)),
        _ => Err(a.refused(url)),
    }
}

/// POST `body` to `url`: what `whom` (whose it is, for the user) answered, at most `limit` bytes.
pub fn post(whom: &str, url: &str, body: &Value, limit: u64, timeout: Duration) -> Result<Answer, String> {
    Answer::read(whom, limit, agent(timeout).post(url).header("Content-Type", "application/json").send(body.to_string()))
}

/// A server on this computer that answers one request with `status` and `body`, for tests: its address.
#[cfg(test)]
pub fn answering(status: u16, body: &'static str) -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        // (All of a small request: its head, then as much body as it says.)
        let (mut got, mut buf) = (Vec::new(), [0; 4096]);
        loop {
            let n = s.read(&mut buf).unwrap();
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).to_lowercase();
            let Some((head, sent)) = text.split_once("\r\n\r\n") else { continue };
            let wants = head.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap());
            if n == 0 || sent.len() >= wants {
                break;
            }
        }
        write!(s, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(5);

    /// Every caller hears the same of the same failure: our own services' reason, their limit, a
    /// bare status, and no answer at all.
    #[test]
    fn a_failure_is_said_one_way() {
        let say = |status, body| post("the service", &answering(status, body), &serde_json::json!({ "a": 1 }), 1000, S).unwrap().refused("The lookup failed");
        assert_eq!(say(400, r#"{"error":"No such thing."}"#), "The lookup failed: No such thing.");
        assert_eq!(say(429, r#"{"error":"slow down"}"#), "The lookup failed: too many requests from this address for now. Try again later.");
        assert_eq!(say(502, "<html>"), "The lookup failed: HTTP 502");
        let e = post("the service", "http://127.0.0.1:1/", &Value::Null, 1000, S).err().unwrap();
        assert!(e.starts_with("Couldn't reach the service ("), "{e}");
        // (Connected, and never answered.)
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let e = post("the service", &format!("http://{}", silent.local_addr().unwrap()), &Value::Null, 1000, Duration::from_millis(100)).err().unwrap();
        assert_eq!(e, "No answer from the service in time.");
    }

    /// What isn't there is none, by its status and not by a "404" in some other error's words.
    #[test]
    fn not_there_is_no_failure() {
        let at = answering(404, "no");
        assert_eq!(find(&at, 1000, S), Ok(None));
        assert_eq!(find(&answering(200, "yes"), 1000, S), Ok(Some(b"yes".to_vec())));
        let at = answering(500, r#"{"error":"job 404 failed"}"#);
        assert_eq!(find(&at, 1000, S), Err(format!("{at}: job 404 failed")));
        let at = answering(404, "no");
        assert_eq!(get(&at, 1000, S), Err(format!("{at}: HTTP 404")));
    }
}

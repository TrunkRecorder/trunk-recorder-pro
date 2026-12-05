//! The Docker Engine API, over its Unix socket (plain HTTP/1.1, one request a connection), and
//! [`replace`]: a container made again from its image, pulled anew, as `docker compose pull` and
//! `up -d` would make it, but from the container itself (no compose file needed, and one run with
//! `docker run` is the same), the old one put back if the new one doesn't come up.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

/// How long the new container has to come up (healthy, with a health check; else running).
const COME_UP: Duration = Duration::from_secs(120);
/// Without a health check: running this long, not restarted, is up.
const STEADY: Duration = Duration::from_secs(20);
/// The label Docker's build gives the image's version (docker/metadata-action's).
const VERSION_LABEL: &str = "org.opencontainers.image.version";
/// The label Compose keeps the image a container was made from in (it makes it again when that's not the service's).
const COMPOSE_IMAGE_LABEL: &str = "com.docker.compose.image";

/// The Docker daemon, at its socket.
#[derive(Clone, Debug)]
pub struct Docker {
    pub socket: PathBuf,
}

impl Docker {
    /// `DOCKER_HOST` (unix://…) when it's set, else `/var/run/docker.sock`.
    pub fn from_env() -> Docker {
        let socket = std::env::var("DOCKER_HOST").ok().and_then(|h| h.strip_prefix("unix://").map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("/var/run/docker.sock"));
        Docker { socket }
    }

    /// `method path` with JSON `body`: the status and the body (chunked or not).
    fn call(&self, method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<(u16, Vec<u8>), String> {
        let mut s = UnixStream::connect(&self.socket).map_err(|e| format!("no Docker at {} ({e}); is /var/run/docker.sock mounted?", self.socket.display()))?;
        s.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let head = format!("{method} {path} HTTP/1.1\r\nHost: docker\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len());
        s.write_all(head.as_bytes()).and_then(|_| s.write_all(body.as_bytes())).map_err(|e| e.to_string())?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).map_err(|e| format!("Docker didn't answer {method} {path} ({e})"))?;
        parse_response(&raw)
    }

    /// `call`, a 2xx answer's JSON (none: Null); otherwise Docker's message.
    fn json(&self, method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value, String> {
        let (status, bytes) = self.call(method, path, body, timeout)?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            Ok(v)
        } else {
            Err(v["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("Docker said {status} to {method} {path}")))
        }
    }

    pub fn inspect_container(&self, name: &str) -> Result<Value, String> {
        self.json("GET", &format!("/containers/{name}/json"), None, Duration::from_secs(30))
    }

    fn inspect_image(&self, name: &str) -> Result<Value, String> {
        self.json("GET", &format!("/images/{name}/json"), None, Duration::from_secs(30))
    }

    /// Pull `image` (a tag): an error in Docker's progress is the pull's.
    fn pull(&self, image: &str) -> Result<(), String> {
        let (repo, tag) = split_ref(image);
        let q = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
        let (status, bytes) = self.call("POST", &format!("/images/create?fromImage={}&tag={}", q(repo), q(tag)), None, Duration::from_secs(1800))?;
        let text = String::from_utf8_lossy(&bytes);
        let error = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find_map(|v| v["error"].as_str().map(str::to_string));
        match (status, error) {
            (_, Some(e)) => Err(format!("Pulling {image}: {e}")),
            (200..300, None) => Ok(()),
            (s, None) => Err(format!("Pulling {image}: Docker said {s}")),
        }
    }

    fn create(&self, name: &str, body: &Value) -> Result<String, String> {
        let v = self.json("POST", &format!("/containers/create?name={name}"), Some(body), Duration::from_secs(60))?;
        v["Id"].as_str().map(str::to_string).ok_or_else(|| "Docker made no container".into())
    }

    fn connect(&self, network: &str, id: &str, endpoint: &Value) -> Result<(), String> {
        self.json("POST", &format!("/networks/{network}/connect"), Some(&json!({ "Container": id, "EndpointConfig": endpoint })), Duration::from_secs(30)).map(drop)
    }

    fn start(&self, id: &str) -> Result<(), String> {
        self.json("POST", &format!("/containers/{id}/start"), None, Duration::from_secs(60)).map(drop)
    }

    fn stop(&self, id: &str, wait_s: u64) -> Result<(), String> {
        self.json("POST", &format!("/containers/{id}/stop?t={wait_s}"), None, Duration::from_secs(wait_s + 30)).map(drop)
    }

    fn rename(&self, id: &str, name: &str) -> Result<(), String> {
        self.json("POST", &format!("/containers/{id}/rename?name={name}"), None, Duration::from_secs(30)).map(drop)
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        self.json("DELETE", &format!("/containers/{id}?force=true"), None, Duration::from_secs(60)).map(drop)
    }
}

/// An HTTP/1.1 response read to its end: the status and the body, de-chunked.
fn parse_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("Docker's answer has no end of headers")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or("Docker's answer has no status")?;
    let body = &raw[split + 4..];
    let chunked = head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    Ok((status, if chunked { dechunk(body) } else { body.to_vec() }))
}

/// A chunked body's chunks, joined (what's there of it, if it's cut short).
fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = b.windows(2).position(|w| w == b"\r\n") {
        let size = usize::from_str_radix(String::from_utf8_lossy(&b[..eol]).split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = eol + 2;
        let end = (start + size).min(b.len());
        out.extend_from_slice(&b[start..end]);
        b = b.get(end + 2..).unwrap_or(&[]);
    }
    out
}

/// An image reference's repository and tag (none given: "latest").
pub fn split_ref(image: &str) -> (&str, &str) {
    let name = image.split('@').next().unwrap_or(image);
    match name.rfind(':') {
        Some(i) if !name[i..].contains('/') => (&name[..i], &name[i + 1..]),
        _ => (name, "latest"),
    }
}

/// Why `image` can't be updated by pulling it again: pinned to a digest, an image id, or a
/// version tag ("0.6.3", "v0.6"; the compose file would put the old one back). A tag that moves
/// (`latest`, `edge`) is pulled again.
pub fn pinned(image: &str) -> Option<String> {
    if image.is_empty() || image.starts_with("sha256:") || image.contains('@') {
        return Some(format!("The recorder's container was made from {}, a fixed image: the update agent can't update it. Make it from …:latest (the compose file's image) to update from here.", if image.is_empty() { "an image with no name" } else { image }));
    }
    let (repo, tag) = split_ref(image);
    version_like(tag).then(|| format!("The recorder runs {image}, pinned to {tag}: the update agent installs releases on {repo}:latest. To install one, change the version in your compose file and run docker compose up -d, or use :latest."))
}

/// Whether `s` names a version ("0.6.3", "v0.6"), not a tag that moves ("latest", "edge").
fn version_like(s: &str) -> bool {
    s.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit())
}

/// The version an install puts in place: the pulled image's version label when it's a version
/// (an `edge` build's label is the branch's name), otherwise `asked`, the release GitHub named.
fn installed_version(image: &Value, asked: &str) -> String {
    let label = image["Config"]["Labels"][VERSION_LABEL].as_str().filter(|v| version_like(v));
    label.map_or(asked, |v| v.trim_start_matches('v')).to_string()
}

/// The body to make container `old` again from `image` (pulled, its id `image_id`): its own
/// settings, without those it only had from its old image (`old_image`), so the new image's
/// defaults (its version label, its command, its environment's PATH) are the new one's; its
/// host settings; and its first network (the others are joined once it's made: [`networks`]).
fn create_body(old: &Value, old_image: &Value, image: &str, image_id: &str) -> Value {
    let mut config = old["Config"].clone();
    let from_image = &old_image["Config"];
    let id = old["Id"].as_str().unwrap_or("");
    if let Some(c) = config.as_object_mut() {
        c.insert("Image".into(), json!(image));
        for key in ["Cmd", "Entrypoint", "WorkingDir", "User", "Healthcheck", "StopSignal", "Shell", "OnBuild"] {
            if c.get(key).is_some_and(|v| *v == from_image[key]) {
                c.remove(key);
            }
        }
        if let Some(Value::Array(env)) = c.get_mut("Env") {
            let theirs: Vec<&Value> = from_image["Env"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
            env.retain(|e| !theirs.contains(&e));
        }
        for key in ["Labels", "ExposedPorts", "Volumes"] {
            if let Some(Value::Object(m)) = c.get_mut(key) {
                m.retain(|k, v| from_image[key].get(k) != Some(v));
            }
        }
        if let Some(Value::Object(labels)) = c.get_mut("Labels")
            && labels.contains_key(COMPOSE_IMAGE_LABEL)
        {
            labels.insert(COMPOSE_IMAGE_LABEL.into(), json!(image_id));
        }
        // Docker's own: the old container's id as its host name, and its MAC address.
        if c.get("Hostname").and_then(Value::as_str).is_some_and(|h| !h.is_empty() && id.starts_with(h)) {
            c.remove("Hostname");
        }
        c.remove("MacAddress");
    }
    let mut body = config;
    body["HostConfig"] = old["HostConfig"].clone();
    if let Some((name, endpoint)) = networks(old).into_iter().next() {
        body["NetworkingConfig"] = json!({ "EndpointsConfig": { name: endpoint } });
    }
    body
}

/// The networks `old` is on, as a new container joins them (the one it runs in first): its
/// aliases (without Docker's own, its id), addresses asked for, links and options. None with the
/// host's network or another container's.
fn networks(old: &Value) -> Vec<(String, Value)> {
    let mode = old["HostConfig"]["NetworkMode"].as_str().unwrap_or("");
    if mode == "host" || mode == "none" || mode.starts_with("container:") {
        return Vec::new();
    }
    let id = old["Id"].as_str().unwrap_or("");
    let Some(nets) = old["NetworkSettings"]["Networks"].as_object() else { return Vec::new() };
    let mut out: Vec<(String, Value)> = nets
        .iter()
        .map(|(name, n)| {
            let aliases: Vec<&Value> = n["Aliases"].as_array().into_iter().flatten().filter(|a| a.as_str().is_none_or(|a| !id.starts_with(a))).collect();
            let mut e = Map::new();
            for (k, v) in [("Aliases", json!(aliases)), ("IPAMConfig", n["IPAMConfig"].clone()), ("Links", n["Links"].clone()), ("DriverOpts", n["DriverOpts"].clone())] {
                if !v.is_null() {
                    e.insert(k.into(), v);
                }
            }
            (name.clone(), Value::Object(e))
        })
        .collect();
    out.sort_by_key(|(name, _)| name != mode);
    out
}

/// Wait for container `id` to come up: healthy, with a health check; else running [`STEADY`]
/// without a restart. Err: how it didn't.
fn come_up(docker: &Docker, id: &str) -> Result<(), String> {
    let began = Instant::now();
    while began.elapsed() < COME_UP {
        std::thread::sleep(Duration::from_secs(2));
        let c = docker.inspect_container(id)?;
        let state = &c["State"];
        match state["Status"].as_str().unwrap_or("") {
            "exited" | "dead" => return Err(format!("it stopped (exit code {})", state["ExitCode"])),
            _ if c["RestartCount"].as_u64().unwrap_or(0) > 0 => return Err("it restarted".into()),
            _ => {}
        }
        match state["Health"]["Status"].as_str() {
            Some("healthy") => return Ok(()),
            Some("unhealthy") => return Err("its health check failed".into()),
            Some(_) => {}
            None if state["Running"] == true && began.elapsed() >= STEADY => return Ok(()),
            None => {}
        }
    }
    Err(format!("it wasn't up in {} s", COME_UP.as_secs()))
}

/// Make container `target` again from its image, pulled anew, for release `version`: Ok what was
/// installed, Err why not (the old one is running again). `say` hears each step.
pub fn replace(docker: &Docker, target: &str, version: &str, say: &dyn Fn(&str)) -> Result<String, String> {
    let old = docker.inspect_container(target)?;
    let (id, name) = (old["Id"].as_str().unwrap_or(target).to_string(), old["Name"].as_str().unwrap_or(target).trim_start_matches('/').to_string());
    let image = old["Config"]["Image"].as_str().unwrap_or("").to_string();
    if let Some(why) = pinned(&image) {
        return Err(why);
    }
    say(&format!("Pulling {image}"));
    docker.pull(&image)?;
    let pulled = docker.inspect_image(&image)?;
    let pulled_id = pulled["Id"].as_str().unwrap_or("").to_string();
    if pulled_id == old["Image"].as_str().unwrap_or("") {
        return Err(format!("{image} is still the image running: v{version} isn't on Docker Hub yet. Try again later."));
    }
    let installed = installed_version(&pulled, version);
    let old_image = docker.inspect_image(old["Image"].as_str().unwrap_or("")).unwrap_or(Value::Null);
    say(&format!("Making the container for v{installed}"));
    let (temp, backup) = (format!("{name}-update"), format!("{name}-before-update"));
    // (Left by an install that didn't finish.)
    let _ = docker.remove(&temp);
    let new = docker.create(&temp, &create_body(&old, &old_image, &image, &pulled_id))?;
    let undo_new = |why: String| {
        let _ = docker.remove(&new);
        Err(why)
    };
    for (net, endpoint) in networks(&old).into_iter().skip(1) {
        if let Err(e) = docker.connect(&net, &new, &endpoint) {
            return undo_new(format!("Joining {net}: {e}"));
        }
    }
    say("Stopping the recorder");
    let wait_s = old["Config"]["StopTimeout"].as_u64().unwrap_or(30);
    if let Err(e) = docker.stop(&id, wait_s) {
        return undo_new(format!("Stopping {name}: {e}"));
    }
    // The old one keeps its settings under another name until the new one is up.
    let _ = docker.remove(&backup);
    let swapped = docker.rename(&id, &backup).and_then(|_| docker.rename(&new, &name));
    say(&format!("Starting v{installed}"));
    match swapped.and_then(|_| docker.start(&new)).and_then(|_| come_up(docker, &new)) {
        Ok(()) => {
            if let Err(e) = docker.remove(&id) {
                log::warn!("Update agent: the old container ({backup}) wasn't removed ({e})");
            }
            Ok(format!("Installed v{installed}"))
        }
        Err(e) => {
            say("Putting the one before back");
            let _ = docker.remove(&new);
            let back = docker.rename(&id, &name).and_then(|_| docker.start(&id));
            Err(match back {
                Ok(()) => format!("v{installed} didn't start ({e}); the version before is running again."),
                Err(b) => format!("v{installed} didn't start ({e}), and the version before didn't either ({b}): start it with docker start {backup}."),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_updated_only_on_latest() {
        assert_eq!(split_ref("robotastic/trunk-recorder-pro"), ("robotastic/trunk-recorder-pro", "latest"));
        assert_eq!(split_ref("localhost:5000/trp:0.6.3"), ("localhost:5000/trp", "0.6.3"));
        assert_eq!(split_ref("localhost:5000/trp"), ("localhost:5000/trp", "latest"));
        assert_eq!(pinned("robotastic/trunk-recorder-pro:latest"), None);
        assert_eq!(pinned("robotastic/trunk-recorder-pro"), None);
        assert!(pinned("robotastic/trunk-recorder-pro:0.6.3").unwrap().contains("pinned to 0.6.3"));
        assert!(pinned("robotastic/trunk-recorder-pro:0.6").is_some() && pinned("trp:v0.6.3").is_some());
        assert_eq!(pinned("robotastic/trunk-recorder-pro:edge"), None, "a tag that moves");
        assert!(pinned("robotastic/trunk-recorder-pro@sha256:abc").is_some());
        assert!(pinned("sha256:abc").is_some() && pinned("").is_some());
    }

    /// What an install says it put in place: the image's version label, unless it isn't a
    /// version (an edge build's), when it's the release GitHub named.
    #[test]
    fn the_version_installed_is_the_label_s_only_when_it_is_a_version() {
        let labelled = |v: &str| json!({ "Config": { "Labels": { VERSION_LABEL: v } } });
        assert_eq!(installed_version(&labelled("0.6.5"), "0.6.4"), "0.6.5");
        assert_eq!(installed_version(&labelled("v0.6.5"), "0.6.4"), "0.6.5");
        assert_eq!(installed_version(&labelled("edge"), "0.6.5"), "0.6.5");
        assert_eq!(installed_version(&labelled("main"), "0.6.5"), "0.6.5");
        assert_eq!(installed_version(&json!({ "Config": { "Labels": null } }), "0.6.5"), "0.6.5", "no label");
    }

    #[test]
    fn a_response_is_read_chunked_or_not() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"Id\":\"x\"}";
        assert_eq!(parse_response(plain).unwrap(), (200, b"{\"Id\":\"x\"}".to_vec()));
        let chunked = b"HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"mes\r\nb\r\nsage\":\"no\"}\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), (404, b"{\"message\":\"no\"}".to_vec()));
    }

    /// The container made again keeps what it was given (its command, environment, labels, ports,
    /// volumes, networks) and leaves what it only had from the old image to the new one.
    #[test]
    fn the_container_is_made_again_with_its_own_settings() {
        let old = json!({
            "Id": "0123456789abcdef", "Name": "/trunk-pro", "Image": "sha256:old",
            "Config": {
                "Hostname": "0123456789ab", "Image": "robotastic/trunk-recorder-pro:latest",
                "Env": ["PATH=/usr/bin", "HOME=/data", "TZ=America/New_York"],
                "Cmd": ["serve", "--no-open", "--bind", "0.0.0.0"], "Entrypoint": ["trunk-pro"], "WorkingDir": "/data",
                "Labels": { "org.opencontainers.image.version": "0.6.3", "com.docker.compose.service": "trunk-pro", "com.docker.compose.image": "sha256:old" },
                "ExposedPorts": { "8080/tcp": {} }, "Volumes": { "/data": {} }
            },
            "HostConfig": { "Binds": ["/srv/trp/data:/data"], "PortBindings": { "8080/tcp": [{ "HostPort": "8080" }] }, "RestartPolicy": { "Name": "unless-stopped" }, "NetworkMode": "trp_default" },
            "NetworkSettings": { "Networks": {
                "other": { "Aliases": ["x"] },
                "trp_default": { "Aliases": ["trunk-pro", "0123456789ab"], "IPAMConfig": null }
            } }
        });
        let image = json!({ "Config": {
            "Env": ["PATH=/usr/bin", "HOME=/data"], "Cmd": ["serve", "--no-open", "--bind", "0.0.0.0"], "Entrypoint": ["trunk-pro"], "WorkingDir": "/data",
            "Labels": { "org.opencontainers.image.version": "0.6.3" }, "ExposedPorts": { "8080/tcp": {} }, "Volumes": { "/data": {} }
        } });
        let b = create_body(&old, &image, "robotastic/trunk-recorder-pro:latest", "sha256:new");
        assert_eq!(b["Env"], json!(["TZ=America/New_York"]), "its own environment only");
        assert_eq!(b["Labels"], json!({ "com.docker.compose.service": "trunk-pro", "com.docker.compose.image": "sha256:new" }), "the new image's version label, Compose's own kept");
        for gone in ["Cmd", "Entrypoint", "WorkingDir", "Hostname", "ExposedPorts"] {
            assert!(b.get(gone).is_none_or(|v| v.as_object().is_some_and(Map::is_empty)), "{gone}: {b}");
        }
        assert_eq!(b["HostConfig"], old["HostConfig"], "ports, folders, restart policy");
        assert_eq!(b["NetworkingConfig"], json!({ "EndpointsConfig": { "trp_default": { "Aliases": ["trunk-pro"] } } }), "its own network first, without Docker's alias");
        assert_eq!(networks(&old).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["trp_default", "other"]);
        let mut given = old.clone();
        given["Config"]["Cmd"] = json!(["serve", "--start"]);
        assert_eq!(create_body(&given, &image, "i", "sha256:new")["Cmd"], json!(["serve", "--start"]), "a command given is kept");
    }
}

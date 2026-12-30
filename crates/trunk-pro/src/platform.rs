//! The computer the recorder runs on: CPU (the machine's and ours), memory
//! and its pressure, the recordings' disk, temperature, the network's
//! traffic, whether the internet answers and how far off the clock is
//! ([`Probes`], [`crate::clock`]). Container-aware:
//! inside Docker the CPU and memory limits are the cgroup's, and the disks
//! are the mounted volumes. Whatever this platform can't tell is left out
//! and listed in `unavailable` with why, so the dashboard greys it out.
//!
//! Reports into the same [`Sink`] as the engine (series `plat/…`, `net/…`,
//! `clock/…`).

use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sysinfo::{Components, Disks, Networks, Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use trunk_core::metrics::Sink;

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Disks and temperatures change slowly: this often.
const SLOW_EVERY: Duration = Duration::from_secs(30);

/// When this recorder started, Unix s: the first time this is asked (`serve` asks at once). Stop and Start don't change
/// it. Not the OS's record of the process: an update can go on in the same one ([`crate::update::restart::in_place`]), and
/// what's asked is how long this version has been running.
pub fn started_at() -> u64 {
    static AT: OnceLock<u64> = OnceLock::new();
    *AT.get_or_init(|| crate::clock::unix_s() as u64)
}

/// The room there is for files in `dir`, bytes. None: it can't be told.
pub fn free_space(dir: &Path) -> Option<u64> {
    if let Some((_, free)) = crate::spool::statvfs(dir) {
        return Some(free);
    }
    // (Windows: the disk its path is on.)
    let dir = std::path::absolute(dir).ok()?;
    let disks = Disks::new_with_refreshed_list();
    disks.list().iter().filter(|d| dir.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len()).map(|d| d.available_space())
}

/// Whether process `pid` is there, and running (not one that has ended and waits to be asked how).
pub fn process_runs(pid: u32) -> bool {
    process_began(pid).is_some()
}

/// When process `pid`, which is there and running, began, Unix s (0: the system doesn't say, as of another user's on Windows).
pub fn process_began(pid: u32) -> Option<u64> {
    let (pid, mut sys) = (Pid::from_u32(pid), System::new());
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    sys.process(pid).filter(|p| !matches!(p.status(), sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead)).map(|p| p.start_time())
}

/// End process `pid` at once, without its say.
pub fn end_process(pid: u32) {
    let (pid, mut sys) = (Pid::from_u32(pid), System::new());
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    if let Some(p) = sys.process(pid) {
        p.kill();
    }
}

/// Whether what started this process still runs. (Not another that was given its number since: that began later.)
#[cfg(windows)]
pub fn starter_runs() -> bool {
    let (me, mut sys) = (Pid::from_u32(std::process::id()), System::new());
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[me]), true, ProcessRefreshKind::nothing());
    let Some(me) = sys.process(me) else { return false };
    me.parent().and_then(|p| process_began(p.as_u32())).is_some_and(|began| began <= me.start_time())
}

/// What kind of container we're in, if any.
pub fn container() -> Option<&'static str> {
    if Path::new("/run/.containerenv").exists() {
        return Some("podman");
    }
    if Path::new("/.dockerenv").exists() {
        return Some("docker");
    }
    let cg = std::fs::read_to_string("/proc/1/cgroup").unwrap_or_default();
    container_from_cgroup(&cg)
}

fn container_from_cgroup(cg: &str) -> Option<&'static str> {
    if cg.contains("kubepods") {
        Some("kubernetes")
    } else if cg.contains("docker") || cg.contains("containerd") {
        Some("docker")
    } else if cg.contains("lxc") {
        Some("lxc")
    } else {
        None
    }
}

/// This computer's name as its owner sees it: macOS's Computer Name ("Luke's Mac mini"), Linux's
/// pretty host name (`hostnamectl --pretty`), else the host name's first label. Asked once a run
/// (every connection's `hello` has it; asking macOS is a process each time).
pub fn computer_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(ask_computer_name).clone()
}

fn ask_computer_name() -> String {
    let named = if cfg!(target_os = "macos") {
        std::process::Command::new("scutil").args(["--get", "ComputerName"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        std::fs::read_to_string("/etc/machine-info").ok().and_then(|s| pretty_hostname(&s))
    };
    let named = named.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
    named.unwrap_or_else(|| System::host_name().unwrap_or_default().split('.').next().unwrap_or("").to_string())
}

/// `PRETTY_HOSTNAME` in /etc/machine-info (shell quoting: `PRETTY_HOSTNAME="Shack Pi"`).
fn pretty_hostname(info: &str) -> Option<String> {
    let v = info.lines().find_map(|l| l.trim().strip_prefix("PRETTY_HOSTNAME="))?;
    Some(v.trim().trim_matches(['"', '\'']).replace("\\\"", "\""))
}

/// cgroup v2 `cpu.max` ("max 100000" or "150000 100000") as cores; v1's quota and period.
fn cpu_limit_cores() -> Option<f64> {
    if let Ok(s) = std::fs::read_to_string("/sys/fs/cgroup/cpu.max") {
        return parse_cpu_max(&s);
    }
    let q: f64 = std::fs::read_to_string("/sys/fs/cgroup/cpu/cpu.cfs_quota_us").ok()?.trim().parse().ok()?;
    let p: f64 = std::fs::read_to_string("/sys/fs/cgroup/cpu/cpu.cfs_period_us").ok()?.trim().parse().ok()?;
    (q > 0.0 && p > 0.0).then(|| q / p)
}

fn parse_cpu_max(s: &str) -> Option<f64> {
    let mut it = s.split_whitespace();
    let (q, p) = (it.next()?, it.next()?);
    let (q, p): (f64, f64) = (q.parse().ok()?, p.parse().ok()?);
    (p > 0.0).then(|| q / p)
}

/// Time the cgroup was held back for its CPU limit, µs (v2 `cpu.stat`).
fn throttled_us() -> Option<u64> {
    let s = std::fs::read_to_string("/sys/fs/cgroup/cpu.stat").ok()?;
    s.lines().find_map(|l| l.strip_prefix("throttled_usec ")).and_then(|v| v.trim().parse().ok())
}

/// Linux PSI: share of the last 10 s some task waited for memory, %.
fn memory_psi() -> Option<f64> {
    let s = std::fs::read_to_string("/sys/fs/cgroup/memory.pressure").or_else(|_| std::fs::read_to_string("/proc/pressure/memory")).ok()?;
    parse_psi(&s)
}

fn parse_psi(s: &str) -> Option<f64> {
    let line = s.lines().find(|l| l.starts_with("some"))?;
    line.split_whitespace().find_map(|f| f.strip_prefix("avg10=")).and_then(|v| v.parse().ok())
}

/// macOS: the kernel's memory pressure level (1 normal, 2 warning, 4 critical) as 0, 1, 2.
#[cfg(target_os = "macos")]
fn memory_level() -> Option<f64> {
    let mut v: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    let name = c"kern.memorystatus_vm_pressure_level";
    let r = unsafe { libc::sysctlbyname(name.as_ptr(), &mut v as *mut _ as *mut libc::c_void, &mut len, std::ptr::null_mut(), 0) };
    (r == 0).then_some(match v {
        4 => 2.0,
        2 => 1.0,
        _ => 0.0,
    })
}
#[cfg(not(target_os = "macos"))]
fn memory_level() -> Option<f64> {
    None
}

/// Raspberry Pi firmware: under-voltage / throttling now (bits 0–3 of get_throttled).
fn pi_throttled() -> Option<u32> {
    let s = std::fs::read_to_string("/sys/devices/platform/soc/soc:firmware/get_throttled").ok()?;
    u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok().map(|v| v & 0xF)
}

/// How something checked again and again has been answering (an internet
/// target here, the time server in [`crate::clock`]): the one place that
/// keeps the tries and when it went down and came back.
#[derive(Clone, Debug, Default)]
pub struct Answers {
    pub ok: Option<bool>,
    pub rtt_ms: Option<f64>,
    pub last_ok: Option<f64>,
    pub last_fail: Option<f64>,
    /// When it went down (Unix s), while down.
    pub down_since: Option<f64>,
    pub tries: u64,
    pub fails: u64,
}

impl Answers {
    /// It answered (`ok`, in `rtt_ms`) or not at `now` (Unix s). (Whether hosts are down is the
    /// computer's problem, `hostsDown`, judged from the rows: its events are that list's.)
    pub fn note(&mut self, ok: bool, rtt_ms: Option<f64>, now: f64) {
        self.tries += 1;
        let was = self.ok.replace(ok);
        self.rtt_ms = rtt_ms;
        if ok {
            self.last_ok = Some(now);
            self.down_since = None;
        } else {
            self.fails += 1;
            self.last_fail = Some(now);
            if was != Some(false) {
                self.down_since = Some(now);
            }
        }
    }

    /// Its row for the interface, as `target`.
    pub fn row(&self, target: &str) -> Value {
        json!({
            "target": target, "ok": self.ok, "rttMs": self.rtt_ms.map(|r| (r * 10.0).round() / 10.0),
            "lastOk": self.last_ok, "lastFail": self.last_fail, "downSince": self.down_since, "tries": self.tries, "fails": self.fails,
        })
    }
}

/// The connectivity probes: a TCP connect to each target (no ICMP: that
/// needs privileges), timed, and how long a name took to resolve.
#[derive(Default)]
pub struct Probes {
    probes: Mutex<Vec<(String, Answers)>>,
    dns_ms: Mutex<Option<f64>>,
}

impl Probes {
    /// Probe the targets `plan()` names now (`host:port`), as often as it
    /// says, on a thread of their own, for as long as `going` says. A target taken off the list (all of
    /// them, with the checks off) is forgotten; one added is tried at once.
    pub fn start(plan: impl Fn() -> (Vec<String>, Duration) + Send + 'static, going: impl Fn() -> bool + Send + 'static) -> Arc<Probes> {
        let p = Arc::new(Probes::default());
        let p2 = p.clone();
        let _ = std::thread::Builder::new().name("net-probe".into()).spawn(move || {
            let mut next = Instant::now();
            while going() {
                let (targets, every) = plan();
                if p2.keep(&targets) {
                    next = Instant::now();
                }
                if !targets.is_empty() && Instant::now() >= next {
                    for t in &targets {
                        let (ok, rtt, dns) = probe(t);
                        if let Some(d) = dns {
                            *p2.dns_ms.lock().unwrap() = Some(d);
                        }
                        if let Some((_, a)) = p2.probes.lock().unwrap().iter_mut().find(|(x, _)| x == t) {
                            a.note(ok, rtt, crate::clock::unix_s());
                        }
                    }
                    next = Instant::now() + every;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        p
    }

    /// Make the rows `targets`, in order, keeping what's been heard of those
    /// that stay: whether the list changed.
    fn keep(&self, targets: &[String]) -> bool {
        let mut v = self.probes.lock().unwrap();
        if v.iter().map(|(t, _)| t).eq(targets) {
            return false;
        }
        let mut old = std::mem::take(&mut *v);
        *v = targets.iter().map(|t| old.iter().position(|(x, _)| x == t).map_or_else(|| (t.clone(), Answers::default()), |i| old.swap_remove(i))).collect();
        if v.is_empty() {
            *self.dns_ms.lock().unwrap() = None;
        }
        true
    }

    fn report(&self, sink: &mut dyn Sink) -> Vec<Value> {
        let v = self.probes.lock().unwrap();
        let mut up = 0;
        let mut known = 0;
        let mut best: Option<f64> = None;
        let mut rows = Vec::new();
        for (target, p) in v.iter() {
            if let Some(ok) = p.ok {
                known += 1;
                up += ok as u32;
                if ok {
                    best = Some(best.map_or(p.rtt_ms.unwrap_or(0.0), |b: f64| b.min(p.rtt_ms.unwrap_or(b))));
                }
            }
            rows.push(p.row(target));
        }
        if known > 0 {
            sink.gauge("net/up", up as f64 / known as f64);
        }
        if let Some(b) = best {
            sink.gauge("net/rtt", b);
        }
        if let Some(d) = *self.dns_ms.lock().unwrap() {
            sink.gauge("net/dns", d);
        }
        rows
    }
}

/// (answered, connect time ms, name lookup ms).
fn probe(target: &str) -> (bool, Option<f64>, Option<f64>) {
    let t = Instant::now();
    let addrs: Vec<_> = match target.to_socket_addrs() {
        Ok(a) => a.collect(),
        Err(_) => return (false, None, None),
    };
    let named = target.rsplit_once(':').is_some_and(|(h, _)| h.parse::<std::net::IpAddr>().is_err() && !h.starts_with('['));
    let dns = named.then(|| t.elapsed().as_secs_f64() * 1000.0);
    for a in addrs.iter().take(2) {
        let t = Instant::now();
        if TcpStream::connect_timeout(a, PROBE_TIMEOUT).is_ok() {
            return (true, Some(t.elapsed().as_secs_f64() * 1000.0), dns);
        }
    }
    (false, None, dns)
}

/// A folder to watch the free space of: what it's for, and where.
pub struct Watched {
    pub name: &'static str,
    pub path: PathBuf,
}

pub struct Platform {
    sys: System,
    disks: Disks,
    nets: Networks,
    comps: Components,
    pid: Option<Pid>,
    watched: Vec<Watched>,
    pub probes: Arc<Probes>,
    clock: Arc<crate::clock::Clock>,
    container: Option<&'static str>,
    cpu_limit: Option<f64>,
    last_slow: Option<Instant>,
    disk_rows: Vec<Value>,
    temp: Option<f64>,
    net_rx: u64,
    net_tx: u64,
    net_err: u64,
}

impl Platform {
    /// The folder watched as `name` is at `path` now (the config changed).
    pub fn watch(&mut self, name: &str, path: &Path) {
        if let Some(w) = self.watched.iter_mut().find(|w| w.name == name && w.path != path) {
            w.path = path.to_path_buf();
            self.last_slow = None;
        }
    }

    pub fn new(watched: Vec<Watched>, probes: Arc<Probes>, clock: Arc<crate::clock::Clock>) -> Platform {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        Platform {
            sys,
            disks: Disks::new_with_refreshed_list(),
            nets: Networks::new_with_refreshed_list(),
            comps: Components::new_with_refreshed_list(),
            pid: sysinfo::get_current_pid().ok(),
            watched,
            probes,
            clock,
            container: container(),
            cpu_limit: cpu_limit_cores(),
            last_slow: None,
            disk_rows: Vec::new(),
            temp: None,
            net_rx: 0,
            net_tx: 0,
            net_err: 0,
        }
    }

    /// Every network interface's addresses, as last sampled (tunnels' too: a tailnet's is on one).
    pub fn addresses(&self) -> Vec<(String, std::net::IpAddr)> {
        self.nets.list().iter().flat_map(|(name, n)| n.ip_networks().iter().map(move |a| (name.clone(), a.addr))).collect()
    }

    /// The disk a path is on: the mount point that is its longest prefix.
    fn disk_of(&self, path: &Path) -> Option<&sysinfo::Disk> {
        let p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.disks.list().iter().filter(|d| p.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len())
    }

    /// Sample everything into `sink` and return the `platform` message's
    /// body. `detail`: include per-core and per-interface figures.
    pub fn sample(&mut self, sink: &mut dyn Sink, detail: bool) -> Value {
        let mut unavailable: Vec<Value> = Vec::new();
        let mut missing = |field: &str, why: &str| unavailable.push(json!({ "field": field, "why": why }));
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let ncpu = self.sys.cpus().len().max(1) as f64;
        // Inside a container with a CPU limit, the machine's CPU means little: share of the limit.
        let cap_cores = self.cpu_limit.map_or(ncpu, |l| l.min(ncpu));
        let total = self.sys.global_cpu_usage() as f64;
        sink.gauge("plat/cpu", total);
        if let Some(pid) = self.pid {
            self.sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, ProcessRefreshKind::nothing().with_cpu().with_memory());
            if let Some(p) = self.sys.process(pid) {
                let cores = p.cpu_usage() as f64 / 100.0;
                sink.gauge("plat/proCores", cores);
                sink.gauge("plat/proCpu", 100.0 * cores / cap_cores);
                sink.gauge("plat/proMem", p.memory() as f64);
            }
        } else {
            missing("proCpu", "this platform doesn't say which process we are");
        }
        let (mem_total, mem_avail) = match self.sys.cgroup_limits() {
            Some(c) if c.total_memory > 0 && c.total_memory < self.sys.total_memory() => (c.total_memory, c.free_memory),
            _ => (self.sys.total_memory(), self.sys.available_memory()),
        };
        if mem_total > 0 {
            sink.gauge("plat/mem", 100.0 * (1.0 - mem_avail as f64 / mem_total as f64));
            sink.gauge("plat/memAvail", mem_avail as f64);
        }
        if self.sys.total_swap() > 0 {
            sink.gauge("plat/swap", 100.0 * self.sys.used_swap() as f64 / self.sys.total_swap() as f64);
        }
        match (memory_psi(), memory_level()) {
            (Some(p), _) => sink.gauge("plat/memPsi", p),
            (None, Some(l)) => sink.gauge("plat/memLevel", l),
            (None, None) => missing("memPressure", "not reported on this platform"),
        }
        let la = System::load_average();
        if la.one > 0.0 {
            sink.gauge("plat/load1", la.one);
        } else if cfg!(windows) {
            missing("load", "Windows has no load average");
        }
        if let Some(t) = throttled_us() {
            sink.counter("plat/throttledUs", t);
        }
        if let Some(t) = pi_throttled() {
            sink.gauge("plat/piThrottled", t as f64);
        }
        // Network: every interface but loopback.
        self.nets.refresh(true);
        let (mut rx, mut tx, mut err) = (0u64, 0u64, 0u64);
        let mut ifaces = Vec::new();
        for (name, n) in self.nets.list() {
            if name == "lo" || name.starts_with("lo0") || name.starts_with("utun") || name.starts_with("awdl") || name.starts_with("llw") {
                continue;
            }
            rx += n.total_received();
            tx += n.total_transmitted();
            err += n.total_errors_on_received() + n.total_errors_on_transmitted();
            if detail && (n.total_received() > 0 || n.total_transmitted() > 0) {
                ifaces.push(json!({ "name": name, "rx": n.received(), "tx": n.transmitted(), "state": format!("{:?}", n.operational_state()) }));
            }
        }
        self.net_rx = self.net_rx.max(rx);
        self.net_tx = self.net_tx.max(tx);
        self.net_err = self.net_err.max(err);
        sink.counter("net/rx", rx);
        sink.counter("net/tx", tx);
        sink.counter("net/errors", err);
        let probes = self.probes.report(sink);
        let clock = self.clock.report(sink, &mut missing);
        // The slow ones.
        if self.last_slow.is_none_or(|t| t.elapsed() >= SLOW_EVERY) {
            self.last_slow = Some(Instant::now());
            self.disks.refresh(true);
            self.comps.refresh(true);
            self.disk_rows = self
                .watched
                .iter()
                .filter_map(|w| {
                    let d = self.disk_of(&w.path)?;
                    Some(json!({ "name": w.name, "path": w.path.display().to_string(), "mount": d.mount_point().display().to_string(), "totalBytes": d.total_space(), "freeBytes": d.available_space() }))
                })
                .collect();
            self.temp = hottest(self.comps.list().iter().filter_map(|c| Some((c.label(), c.temperature()?))));
        }
        for d in &self.disk_rows {
            let (total, free) = (d["totalBytes"].as_f64().unwrap_or(0.0), d["freeBytes"].as_f64().unwrap_or(0.0));
            if total > 0.0 {
                let n = d["name"].as_str().unwrap_or("disk");
                sink.gauge(&format!("plat/disk/{n}/free"), free);
                sink.gauge(&format!("plat/disk/{n}/freePct"), 100.0 * free / total);
            }
        }
        if self.disk_rows.is_empty() {
            missing("disk", "couldn't find the recordings folder's disk");
        }
        match self.temp {
            Some(t) => sink.gauge("plat/temp", t),
            None => missing("temp", if self.container.is_some() { "no sensors inside the container" } else { "no temperature sensors reported" }),
        }
        json!({
            "os": System::long_os_version().or_else(System::name).unwrap_or_else(|| std::env::consts::OS.to_string()),
            "arch": System::cpu_arch(),
            "host": System::host_name(),
            "cores": ncpu as u32,
            "container": self.container,
            "cpuLimitCores": self.cpu_limit,
            "memTotal": mem_total,
            "uptimeS": System::uptime(),
            "disks": self.disk_rows,
            "probes": probes,
            "clock": clock,
            "perCore": if detail { Some(self.sys.cpus().iter().map(|c| c.cpu_usage().round()).collect::<Vec<_>>()) } else { None },
            "interfaces": if detail { Some(ifaces) } else { None },
            "unavailable": unavailable,
        })
    }
}

/// The hottest of the sensors' readings (`label`, °C), as the computer's temperature: those that read nothing
/// (0, or not a number) left out, and a motherboard monitoring chip's spare thermistor inputs. A Nuvoton (nct67xx)
/// chip's AUXTIN0–3 (`nct6791 AUXTIN1`) is wired to whatever the board maker chose, often nothing, and then reads
/// whatever the open input gives: 110 °C on an ASRock X299 board with its CPU at 45 °C. The CPU, the drives, the
/// GPU and the chip's own SYSTIN / CPUTIN still count.
fn hottest<'a>(readings: impl IntoIterator<Item = (&'a str, f32)>) -> Option<f64> {
    let spare = |label: &str| label.split_whitespace().any(|w| w.starts_with("AUXTIN"));
    readings.into_iter().filter(|(l, t)| t.is_finite() && *t > 0.0 && !spare(l)).map(|(_, t)| t as f64).reduce(f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Its row says when it went down (the first failure in a row), and when it came back.
    #[test]
    fn answers_say_when_it_goes_down_and_comes_back() {
        let mut a = Answers::default();
        a.note(true, Some(20.0), 100.0);
        a.note(false, None, 115.0);
        a.note(false, None, 130.0);
        assert_eq!((a.ok, a.down_since), (Some(false), Some(115.0)), "down since its first failure");
        a.note(true, Some(25.0), 160.0);
        assert_eq!((a.tries, a.fails, a.last_ok, a.last_fail, a.down_since), (4, 2, Some(160.0), Some(130.0), None));
        assert_eq!(a.row("pool.ntp.org")["rttMs"], 25.0);
    }

    /// The list edited while running: what's heard of a host that stays is
    /// kept, one taken off is forgotten, and an emptied list (the checks off)
    /// reports nothing.
    #[test]
    fn probes_follow_the_list() {
        let p = Probes::default();
        let hosts = |h: &[&str]| h.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(p.keep(&hosts(&["a:1", "b:2"])));
        assert!(!p.keep(&hosts(&["a:1", "b:2"])), "the same list: no change");
        p.probes.lock().unwrap()[1].1.note(true, Some(5.0), 1.0);
        assert!(p.keep(&hosts(&["b:2", "c:3"])));
        let rows = p.report(&mut Keys::default());
        assert_eq!(rows.iter().map(|r| r["target"].as_str().unwrap()).collect::<Vec<_>>(), ["b:2", "c:3"]);
        assert_eq!((rows[0]["tries"].as_u64(), rows[1]["tries"].as_u64()), (Some(1), Some(0)), "b:2 kept what it heard");
        assert!(p.keep(&[]));
        let mut k = Keys::default();
        assert!(p.report(&mut k).is_empty() && k.0.is_empty());
    }

    #[test]
    fn checks_off_ask_nothing() {
        let mut m = trunk_app::config::MonitorSettings::default();
        assert_eq!(m.checks(), (Vec::new(), Duration::from_secs(15)), "no hosts checked by default");
        (m.check_hosts, m.check_every_s) = (vec![" 10.0.0.1:443 ".into(), "".into()], 1);
        assert_eq!(m.checks(), (vec!["10.0.0.1:443".to_string()], Duration::from_secs(5)), "trimmed, and 5 s at least");
        assert_eq!(m.time_server().as_deref(), Some("pool.ntp.org"));
        m.network_checks = false;
        assert_eq!((m.checks().0.len(), m.time_server()), (0, None));
    }

    #[test]
    fn cgroup_files() {
        assert_eq!(parse_cpu_max("150000 100000\n"), Some(1.5));
        assert_eq!(parse_cpu_max("max 100000\n"), None);
        assert_eq!(parse_psi("some avg10=1.25 avg60=0.50 avg300=0.10 total=123\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"), Some(1.25));
        assert_eq!(container_from_cgroup("0::/system.slice/docker-abc.scope\n"), Some("docker"));
        assert_eq!(container_from_cgroup("0::/kubepods/burstable/pod1\n"), Some("kubernetes"));
        assert_eq!(container_from_cgroup("0::/init.scope\n"), None);
    }

    #[test]
    fn machine_info() {
        assert_eq!(pretty_hostname("CHASSIS=desktop\nPRETTY_HOSTNAME=\"Shack Pi\"\n").as_deref(), Some("Shack Pi"));
        assert_eq!(pretty_hostname("PRETTY_HOSTNAME=radiobox\n").as_deref(), Some("radiobox"));
        assert_eq!(pretty_hostname("CHASSIS=server\n"), None);
    }

    #[derive(Default)]
    struct Keys(Vec<String>);
    impl Sink for Keys {
        fn counter(&mut self, n: &str, _: u64) {
            self.0.push(n.into());
        }
        fn gauge(&mut self, n: &str, _: f64) {
            self.0.push(n.into());
        }
    }

    #[test]
    fn samples_this_machine() {
        let mut p = Platform::new(vec![Watched { name: "data", path: std::env::temp_dir() }], Arc::new(Probes::default()), Default::default());
        let mut k = Keys::default();
        let v = p.sample(&mut k, true);
        assert!(k.0.contains(&"plat/cpu".to_string()));
        assert!(k.0.contains(&"plat/mem".to_string()));
        assert!(v["cores"].as_u64().unwrap() >= 1);
        assert!(v["perCore"].is_array());
    }

    #[test]
    fn an_unconnected_auxtin_isnt_the_computers_temperature() {
        // rdio's sensors (ASRock X299): AUXTIN1 reads 110 °C with nothing on it.
        let r = [
            ("nvme Composite", 32.9),
            ("nct6791 SYSTIN", 30.0),
            ("nct6791 CPUTIN", 35.0),
            ("nct6791 AUXTIN0", 22.0),
            ("nct6791 AUXTIN1", 110.0),
            ("nct6791 PCH_CHIP_TEMP", 0.0),
            ("amdgpu edge", 30.0),
            ("r8169 MAC Temperature", 51.9),
            ("coretemp Package id 0", 45.0),
            ("acpitz temp1", f32::NAN),
        ];
        assert_eq!(hottest(r), Some(51.9f32 as f64));
        // A real overheat still shows.
        assert_eq!(hottest([("coretemp Package id 0", 98.0), ("nct6791 AUXTIN1", 110.0)]), Some(98.0));
        assert_eq!(hottest([("nct6791 AUXTIN1", 110.0)]), None);
    }
}

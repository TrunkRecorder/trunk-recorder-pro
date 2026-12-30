//! `sudo trunk-pro update`, from end to end ([`crate::update::by_root`]): root's command and the recorders it has go over. Who runs
//! the tests is root to them, and the package's `install.sh` one that needs no root; all else is Linux's own, on a Mac too.

use super::*;

/// As the package's puts the program in place, in a folder of the test's.
const INSTALL: &str = "#!/bin/sh\nset -e\ncd \"$(dirname \"$0\")\"\ncp trunk-pro \"$PREFIX/bin/.new\"\nmv \"$PREFIX/bin/.new\" \"$PREFIX/bin/trunk-pro\"\necho \"$PREFIX\" > \"$PREFIX/installed\"\n";

/// Root's command: whether it worked, and what it said.
fn sudo(b: &Bench, more: &[&str]) -> (bool, String) {
    let mut c = b.command(&["update"]);
    let o = c.args(more).env("TRP_TEST_ROOT", "1").env("TRP_TEST_PLATFORM", "linux").output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

/// A recorder whose program is root's, answering.
fn started(b: &Bench) -> Running {
    let r = Running { child: Some(b.recorder(&[]).env("TRP_TEST_PLATFORM", "linux").spawn().unwrap()), over: Arc::default() };
    b.answers("1.0.0");
    r
}

/// And recording, by hand.
fn recording(b: &Bench) -> (Running, Page) {
    let r = started(b);
    let mut p = b.greeted("1.0.0").0;
    p.record();
    (r, p)
}

/// Another recorder, of a config of its own, run from `b`'s program.
fn beside(b: &Bench, name: &str) -> Bench {
    let two = Bench { dir: TestDir::new(&format!("update-e2e-{name}")), port: free_port(), program: b.program.clone(), starts: b.starts.clone(), door: b.door.clone(), releases: b.releases.clone(), restart: "inPlace", wait: b.wait };
    std::fs::create_dir_all(two.data()).unwrap();
    two.set_up();
    two
}

/// The recorder goes on recording on the new version, in the same process; the package's own `install.sh` put it in place, and
/// nothing is left of the update.
#[test]
fn root_updates_a_recorder_that_records() {
    let b = Bench::new("root");
    let (r, mut p) = recording(&b);
    let v2 = b.release("2.0.0", Made { install: INSTALL, ..Default::default() });
    let (ok, said) = sudo(&b, &[]);
    assert!(ok && said.contains("recorder is running 2.0.0."), "{said}\n{}", b.log());
    let mut stages = Vec::new();
    while let Some(m) = p.next() {
        stages.extend((m["type"] == "update").then(|| stage(&m).to_string()));
    }
    assert_eq!((stages.as_slice(), p.closed), (["trying", "stopping", "installing", "restarting"].map(String::from).as_slice(), Some(4005)));
    b.records("2.0.0");
    b.cleared();
    assert_eq!(b.starts(), [("1.0.0".to_string(), r.id()), ("2.0.0".to_string(), r.id())], "the same process");
    assert_eq!(b.installed(), v2);
    let prefix = b.program.parent().unwrap().parent().unwrap().canonicalize().unwrap();
    assert_eq!(std::fs::read_to_string(prefix.join("installed")).unwrap().trim(), prefix.to_str().unwrap());
    assert!(!b.door.exists());
    // One that was stopped stays so; and a package without an install.sh is only its program.
    p = b.greeted("2.0.0").0;
    p.send(json!({ "type": "stop" }));
    while p.wait("state")["phase"] != "idle" {}
    b.release("3.0.0", Made::default());
    let (ok, said) = sudo(&b, &[]);
    assert!(ok, "{said}");
    assert_eq!(phase(&b.greeted("3.0.0").1), "idle");
    b.cleared();
}

/// A new version that isn't well has root's command put the old one back, for the recorder to go on with; it says so, and why.
#[test]
fn root_goes_back() {
    std::thread::scope(|s| {
        for (fault, why) in [("fatal", "made to fail"), ("crash", "it stopped before it was ready"), ("keys", "it didn't record: ")] {
            s.spawn(move || {
                let mut b = Bench::new(&format!("root-{fault}"));
                b.wait = if fault == "keys" { 3 } else { 180 };
                let (r, _p) = recording(&b);
                let was = b.installed();
                b.release("2.0.0", Made { fault, install: INSTALL, ..Default::default() });
                let (ok, said) = sudo(&b, &[]);
                assert!(!ok && said.contains("recorder isn't well with 2.0.0: ") && said.contains(why) && said.contains("The version before it is back."), "{said}\n{}", b.log());
                b.is_back(&was, why);
                assert!(b.starts().iter().all(|(_, pid)| *pid == r.id()), "one process throughout: {:?}", b.starts());
            });
        }
    });
}

/// The new version answers before it's known to work: root's command says that a recorder runs it only once that one is well, so
/// one that goes back after that is never said to.
#[test]
fn root_waits_until_it_s_well() {
    let b = Bench::new("root-waits");
    let _r = Running { child: Some(b.recorder(&["--start"]).env("TRP_TEST_PLATFORM", "linux").env("TRP_TEST_SETTLED", "60000").spawn().unwrap()), over: Arc::default() };
    b.records("1.0.0");
    let was = b.installed();
    b.release("2.0.0", Made { fault: "fatal later", install: INSTALL, ..Default::default() });
    let (ok, said) = sudo(&b, &[]);
    assert!(!ok && !said.contains("is running 2.0.0") && said.contains("isn't well with 2.0.0: made to fail. The version before it is back."), "{said}{}", b.log());
    b.is_back(&was, "made to fail");
}

/// Several recorders run from the program: one that isn't well with the new version takes the other back with it.
#[test]
fn root_s_recorders_go_over_together() {
    let one = Bench::new("root-one");
    let two = beside(&one, "root-two");
    let (_r, _p) = recording(&one);
    let (_s, _q) = recording(&two);
    let was = one.installed();
    one.release("2.0.0", Made { fault: "fatal at root-two", install: INSTALL, ..Default::default() });
    let (ok, said) = sudo(&one, &[]);
    assert!(!ok && said.contains("root-two") && said.contains("isn't well with 2.0.0: made to fail"), "{said}");
    one.is_back(&was, "isn't well with 2.0.0: made to fail");
    two.is_back(&was, "made to fail");
    assert!(!one.log().contains("The version before it is back") && !one.log().contains(".. "), "{}", one.log());
    // One refuses it: neither stops.
    let starts = one.starts();
    let trial = format!(r#"case "$4" in *root-two*) echo '{{"version":"2.0.0","schema":{{"version":{SCHEMA_VERSION}}},"start":"it has no such radio"}}';; *) echo '{{"version":"2.0.0","schema":{{"version":{SCHEMA_VERSION}}}}}';; esac"#);
    one.release("2.0.0", Made { trial: &trial, install: INSTALL, ..Default::default() });
    let (ok, said) = sudo(&one, &[]);
    assert!(!ok && said.contains("root-two") && said.contains("wouldn't record with this config: it has no such radio. Nothing was changed."), "{said}");
    one.until("both say it failed", || [&one, &two].iter().all(|b| b.greeted("1.0.0").1.iter().any(|m| m["type"] == "update" && stage(m) == "failed")).then_some(()));
    for b in [&one, &two] {
        assert_eq!(phase(&b.greeted("1.0.0").1), "running");
        b.cleared();
    }
    // And both go over.
    one.release("2.0.0", Made { install: INSTALL, ..Default::default() });
    let (ok, said) = sudo(&one, &[]);
    assert!(ok && said.matches("is running 2.0.0.").count() == 2, "{said}");
    one.records("2.0.0");
    two.records("2.0.0");
    one.cleared();
    two.cleared();
    assert_eq!(one.starts().len(), starts.len() + 2);
}

/// What goes wrong before the program is replaced changes nothing, and the recorder goes on; what's to be known first is asked.
#[test]
fn root_changes_nothing_that_would_not_do() {
    let b = Bench::new("root-before");
    let (r, _p) = recording(&b);
    let was = b.installed();
    let fails = |more: &[&str], why: &str| {
        let (ok, said) = sudo(&b, more);
        assert!(!ok && said.contains(why), "{why}: {said}");
        b.until("it records", || (phase(&b.greeted("1.0.0").1) == "running").then_some(()));
        assert_eq!(b.installed(), was, "{why}");
        b.cleared();
    };
    let data = tar_gz(&[("trunk-pro", b.script("2.0.0", Made::default()).as_bytes())], None);
    b.releases.latest("2.0.0", data, &sha256_hex(b"another"));
    fails(&[], "doesn't match the release's SHA256SUMS");
    b.release("2.0.0", Made { first: "echo 'no such library' >&2; exit 127", ..Default::default() });
    fails(&[], "no such library");
    b.release("2.0.0", Made { trial: &findings(), ..Default::default() });
    fails(&[], "run it again with --yes");
    // (Stopped for it already.)
    b.release("2.0.0", Made { install: "echo 'no room' >&2; exit 1", ..Default::default() });
    fails(&[], "couldn't be put in place: its install.sh failed (exit status: 1): no room");
    b.release("2.0.0", Made { install: "printf '#!/bin/sh\\necho 1.9.9\\n' > \"$PREFIX/bin/trunk-pro.new\"; chmod 755 \"$PREFIX/bin/trunk-pro.new\"; mv \"$PREFIX/bin/trunk-pro.new\" \"$PREFIX/bin/trunk-pro\"", ..Default::default() });
    fails(&[], "didn't say it's 2.0.0");
    // Another's at it.
    let other = std::os::unix::net::UnixListener::bind(&b.door).unwrap();
    fails(&[], "Another update is under way");
    drop(other);
    b.release("2.0.0", Made { trial: &findings(), install: INSTALL, ..Default::default() });
    let (ok, said) = sudo(&b, &["--yes"]);
    assert!(ok && said.contains("The plugin Pager won't work with it."), "{said}");
    b.records("2.0.0");
    b.cleared();
    assert_eq!(b.starts(), [("1.0.0".to_string(), r.id()), ("2.0.0".to_string(), r.id())]);
}

/// With no recorder running it only installs, and makes nothing of a recorder's. One that doesn't know the call isn't touched.
#[test]
fn root_leaves_alone_who_does_not_know_the_call() {
    let b = Bench::new("root-old");
    let v2 = b.release("2.0.0", Made { install: INSTALL, ..Default::default() });
    let (ok, said) = sudo(&b, &[]);
    assert!(ok && said.contains("2.0.0 is installed. No recorder was running"), "{said}");
    assert_eq!(b.installed(), v2);
    b.cleared();
    assert!(!b.data().join("trunk-pro.sqlite").exists() && b.starts().is_empty());
    b.install(&b.script("1.0.0", Made::default()));
    let (r, _p) = recording(&b);
    let mut c = b.command(&["update"]);
    let o = c.env("TRP_TEST_ROOT", "1").env("TRP_TEST_PLATFORM", "linux").env("TRP_TEST_OLD", r.id().to_string()).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && said.contains(&format!("(process {}) goes on as it is", r.id())), "{said}");
    assert_eq!((phase(&b.greeted("1.0.0").1), b.installed()), ("running", v2));
    assert_eq!(b.starts(), [("1.0.0".to_string(), r.id())]);
}

/// Root's command is killed while recorders are stopped for it: each goes by what's there. Not replaced: it records on. Replaced:
/// it goes over, and is well by itself; or isn't, and runs the old version from where that's kept, as the rest is only root's to do.
#[test]
fn recorders_go_on_without_root_s_command() {
    std::thread::scope(|s| {
        for (name, install, fault) in [("died-before", "kill -9 $PPID; exit 1".to_string(), ""), ("died-after", format!("{INSTALL}kill -9 $PPID"), ""), ("died-and-bad", format!("{INSTALL}chmod 555 \"$PREFIX/bin\"\nkill -9 $PPID"), "fatal")] {
            s.spawn(move || {
                let b = Bench::new(&format!("root-{name}"));
                let (r, _p) = recording(&b);
                let was = b.installed();
                let v2 = b.release("2.0.0", Made { fault, install: &install, ..Default::default() });
                let (ok, said) = sudo(&b, &[]);
                assert!(!ok, "{said}");
                let note = || b.data().join("update.json").exists();
                match name {
                    "died-before" => {
                        b.until("it records", || (phase(&b.greeted("1.0.0").1) == "running" && !note()).then_some(()));
                        assert_eq!((b.installed(), b.starts().len()), (was, 1));
                    }
                    "died-after" => {
                        b.records("2.0.0");
                        b.until("it's well", || (!note()).then_some(()));
                        assert_eq!((b.installed(), b.left().len()), (v2, 1), "the old version is root's to remove");
                    }
                    // (Who may write anywhere puts it back itself: some CI is root.)
                    _ if unsafe { libc::geteuid() } == 0 => b.records("1.0.0"),
                    _ => {
                        b.until("1.0.0 is back", || (b.versions() == ["1.0.0", "2.0.0", "1.0.0"]).then_some(()));
                        b.records("1.0.0");
                        assert!(b.greeted("1.0.0").1.iter().any(|m| m["type"] == "update" && m["message"].as_str().unwrap().contains("so 1.0.0 is back: made to fail")));
                        assert_eq!((b.installed(), b.starts()[2].1), (v2, r.id()), "from where it's kept");
                        // The command that mends it is said, not that the folder be given away.
                        let log = b.log();
                        assert!(log.contains("1.0.0 isn't back in its place: the recorder can't write to") && log.contains("To put it back: sudo mv ") && !log.contains("chown"), "{log}");
                    }
                }
                std::fs::set_permissions(b.program.parent().unwrap(), std::fs::Permissions::from_mode(0o755)).unwrap();
            });
        }
    });
}

/// A recorder restarted while its new version was on trial (its service, by hand) is waited for, and is well.
#[test]
fn a_recorder_restarted_on_trial_is_waited_for() {
    let b = Bench::new("root-restarted");
    let (mut r, _p) = recording(&b);
    b.release("2.0.0", Made { install: INSTALL, ..Default::default() });
    std::thread::scope(|s| {
        let done = s.spawn(|| sudo(&b, &[]));
        b.until("2.0.0 is on trial", || Note::read(&b.data().join("update.json")).filter(|n| n.starts == 1));
        b.answers("2.0.0");
        r.signal(libc::SIGTERM);
        assert!(r.ends());
        let _r = Running { child: Some(b.recorder(&[]).env("TRP_TEST_PLATFORM", "linux").spawn().unwrap()), over: Arc::default() };
        let (ok, said) = done.join().unwrap();
        assert!(ok && said.contains("recorder is running 2.0.0."), "{said}");
        b.records("2.0.0");
        b.cleared();
    });
}

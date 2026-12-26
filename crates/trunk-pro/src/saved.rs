//! For the tests of what's kept in files between runs (`plugin-waiting.json`, `plugin-hold/`, …): a
//! file an earlier release wrote is read whole. serde passes over a key it doesn't know, so a field
//! moved or renamed is lost without a word: `failed`, once beside a waiting call's ticket and then in
//! it, had the files a failed upload should have kept deleted (#497). So each such type has a test
//! that reads what each release that changed it wrote, its every field set to other than its default,
//! with [`read_whole`]. The config's upgrades are `trunk_app::migrate`'s.

use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

/// `text`, as a release wrote it, read as a `T`: every value in it is there when it's written again,
/// where it was or where `moved` says (JSON pointers, from and to).
#[track_caller]
pub fn read_whole<T: DeserializeOwned + Serialize>(text: &str, moved: &[(&str, &str)]) -> T {
    let was: Value = serde_json::from_str(text).expect("the sample is JSON");
    let read: T = serde_json::from_str(text).unwrap_or_else(|e| panic!("it isn't read any more ({e}): {text}"));
    let now = serde_json::to_value(&read).expect("it's written again");
    let mut lost = Vec::new();
    compare(&was, &now, String::new(), &mut |at, v| {
        let to = moved.iter().find(|(from, _)| *from == at).map(|(_, to)| *to);
        if to.and_then(|to| now.pointer(to)) != Some(v) {
            lost.push(format!("{at}: {v}"));
        }
    });
    assert!(lost.is_empty(), "read, but these are lost: {}", lost.join(", "));
    read
}

/// Tell `lost` each value of `was` that isn't in `now`, and where it was.
fn compare(was: &Value, now: &Value, at: String, lost: &mut dyn FnMut(&str, &Value)) {
    match (was, now) {
        (Value::Object(w), Value::Object(n)) => w.iter().for_each(|(k, v)| compare(v, n.get(k).unwrap_or(&Value::Null), format!("{at}/{k}"), lost)),
        (Value::Array(w), Value::Array(n)) if w.len() == n.len() => w.iter().zip(n).enumerate().for_each(|(i, (w, n))| compare(w, n, format!("{at}/{i}"), lost)),
        _ if was == now => {}
        _ => lost(&at, was),
    }
}

#[derive(Debug, serde::Deserialize, Serialize)]
struct Two {
    a: u32,
    #[serde(default)]
    b: bool,
}

#[test]
fn what_is_read_and_kept_nowhere_is_found() {
    assert!(read_whole::<Two>(r#"{ "a": 1, "b": true }"#, &[]).b);
    read_whole::<Two>(r#"{ "a": 1, "b": true, "was": true }"#, &[("/was", "/b")]);
    let lost = std::panic::catch_unwind(|| read_whole::<Two>(r#"{ "a": 1, "failed": true }"#, &[])).unwrap_err();
    assert!(lost.downcast_ref::<String>().unwrap().contains("/failed: true"));
}

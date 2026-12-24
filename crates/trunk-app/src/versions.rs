//! Versions of what's installed (plugins, interfaces, the recorder itself): which of two is newer,
//! for the recorder and for Setup (over rules.rs).

/// Is version `a` newer than `b`? Semver: a prerelease is older than its release.
pub fn newer(a: &str, b: &str) -> bool {
    /// (major, minor, patch) and the prerelease.
    type Parsed<'a> = ((u64, u64, u64), Option<&'a str>);
    fn parse(v: &str) -> Option<Parsed<'_>> {
        let v = v.trim().trim_start_matches('v');
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (v.split('+').next()?, None),
        };
        let mut n = core.split('.').map(|x| x.parse::<u64>().ok());
        Some(((n.next()??, n.next()??, n.next()??), pre))
    }
    match (parse(a), parse(b)) {
        (Some((ca, pa)), Some((cb, pb))) => ca > cb || (ca == cb && pa.is_none() && pb.is_some()) || (ca == cb && matches!((pa, pb), (Some(x), Some(y)) if x > y)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.1.1", "0.1.0"));
        assert!(newer("1.0.0", "0.9.9"));
        assert!(newer("0.10.0", "0.9.0"));
        assert!(newer("1.0.0", "1.0.0-beta.1"));
        assert!(!newer("1.0.0-beta.1", "1.0.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.1"));
        assert!(!newer("junk", "0.1.0"));
    }
}

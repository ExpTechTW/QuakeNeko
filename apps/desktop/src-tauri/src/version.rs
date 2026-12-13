//! Human-readable version labels derived from stamped semver strings:
//!
//!   26.1.0         -> 26.1     (release)
//!   26.1.2         -> 26.1.2   (patch release)
//!   26.1.0-26w50a  -> 26w50a   (snapshot pre-release)

pub fn label(version: &str) -> String {
    let version = version.trim();
    let core = version.split('+').next().unwrap_or(version);
    let (core, pre) = match core.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (core, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    let numeric = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !numeric {
        return version.to_string();
    }
    match pre {
        Some(pre) if !pre.is_empty() => pre.to_string(),
        _ if parts[2] == "0" => format!("{}.{}", parts[0], parts[1]),
        _ => core.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::label;

    #[test]
    fn release_drops_zero_patch() {
        assert_eq!(label("26.1.0"), "26.1");
        assert_eq!(label("27.3.0"), "27.3");
    }

    #[test]
    fn patch_release_keeps_patch() {
        assert_eq!(label("26.1.2"), "26.1.2");
    }

    #[test]
    fn snapshot_shows_label_only() {
        assert_eq!(label("26.1.0-26w50a"), "26w50a");
        assert_eq!(label("27.1.0-27w01b"), "27w01b");
        assert_eq!(label("26.2.0-26w52aa+build.7"), "26w52aa");
    }

    #[test]
    fn unknown_strings_pass_through() {
        assert_eq!(label("26w50a"), "26w50a");
        assert_eq!(label("26.1"), "26.1");
        assert_eq!(label("dev"), "dev");
    }
}

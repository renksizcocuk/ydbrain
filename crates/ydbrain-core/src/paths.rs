//! Windows path rules of the vault format: what counts as absolute, how `resolve` and `join`
//! normalise, and the lower-case forward-slash form used to compare folders.

/// `path.win32.isAbsolute`: a rooted path (`\x`, `/x`) or a drive with a root (`C:\x`).
pub fn is_absolute(p: &str) -> bool {
    let bytes = p.as_bytes();
    match bytes {
        [b'\\' | b'/', ..] => true,
        [d, b':', b'\\' | b'/', ..] => d.is_ascii_alphabetic(),
        _ => false,
    }
}

/// Splits off a drive (`C:`) and normalises the rest: separators to `\`, `.` dropped, `..` applied.
fn normalise_rooted(p: &str) -> String {
    let unified = p.replace('/', "\\");
    let (drive, rest) = if unified.len() >= 2 && unified.as_bytes()[1] == b':' {
        unified.split_at(2)
    } else {
        ("", unified.as_str())
    };
    let mut parts: Vec<&str> = Vec::new();
    for segment in rest.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("{drive}\\{}", parts.join("\\"))
}

/// `path.win32.resolve` for one path: an absolute path is normalised; a relative one is resolved against the
/// current folder first.
pub fn resolve(p: &str) -> String {
    if is_absolute(p) {
        return normalise_rooted(p);
    }
    let base = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    normalise_rooted(&format!("{base}\\{p}"))
}

/// `path.win32.join(base, p)` followed by the normalisation `resolve` applies.
pub fn join(base: &str, p: &str) -> String {
    if base.is_empty() {
        p.to_string()
    } else {
        format!("{base}\\{p}")
    }
}

/// A folder in the form used to compare folders: resolved, forward slashes, lower case.
pub fn comparable(p: &str) -> String {
    resolve(p).replace('\\', "/").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_node_win32_rules() {
        assert!(
            is_absolute("C:\\x") && is_absolute("c:/x") && is_absolute("\\x") && is_absolute("/x")
        );
        assert!(!is_absolute("C:x") && !is_absolute("work\\x") && !is_absolute(""));
        assert_eq!(resolve("C:/Work/Music/./sub/.."), "C:\\Work\\Music");
        assert_eq!(resolve("C:\\Work\\"), "C:\\Work");
        assert_eq!(resolve("C:\\"), "C:\\");
        assert_eq!(comparable("C:\\Work\\Film"), "c:/work/film");
    }
}

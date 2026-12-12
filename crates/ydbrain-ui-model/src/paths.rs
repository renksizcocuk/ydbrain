//! Path helpers of the window (Windows paths from the engine, vault-relative paths with `/`).

/// The vault a path lies in: the longest vault folder that contains it (case-insensitive).
#[must_use]
pub fn vault_of<'v>(
    vaults: &'v [crate::types::Vault],
    abs: &str,
) -> Option<&'v crate::types::Vault> {
    let target = abs.replace('/', "\\").to_lowercase();
    vaults
        .iter()
        .filter(|v| {
            target.starts_with(&format!(
                "{}\\",
                v.path
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_lowercase()
            ))
        })
        .max_by_key(|v| v.path.len())
}

/// A path relative to a vault folder, with `/`.
#[must_use]
pub fn relative(vault: &str, abs: &str) -> String {
    let base = vault.replace('/', "\\");
    let base = base.trim_end_matches('\\');
    let abs = abs.replace('/', "\\");
    abs.get(base.len()..)
        .filter(|_| abs.to_lowercase().starts_with(&base.to_lowercase()))
        .map_or(abs.clone(), |rest| {
            rest.trim_start_matches('\\').replace('\\', "/")
        })
}

/// A vault-relative path joined onto its vault folder.
#[must_use]
pub fn join(vault: &str, rel: &str) -> String {
    format!(
        "{}\\{}",
        vault.trim_end_matches(['\\', '/']),
        rel.replace('/', "\\")
    )
}

/// The last part of a path without a `.md` ending.
#[must_use]
pub fn note_name(path: &str) -> String {
    let last = path.rsplit(['/', '\\']).next().unwrap_or(path);
    strip_md(last).to_string()
}

/// A name without a trailing `.md` (any case).
#[must_use]
pub fn strip_md(name: &str) -> &str {
    if name.len() >= 3
        && name.is_char_boundary(name.len() - 3)
        && name[name.len() - 3..].eq_ignore_ascii_case(".md")
    {
        &name[..name.len() - 3]
    } else {
        name
    }
}

/// The folder part of a vault-relative path (`.` at the top).
#[must_use]
pub fn parent(rel: &str) -> &str {
    rel.rsplit_once('/').map_or(".", |(d, _)| d)
}

/// A path with its first `from` prefix replaced by `to` (a renamed file or folder and everything below it).
#[must_use]
pub fn remap(path: &str, from: &str, to: &str) -> String {
    if path == from {
        return to.to_string();
    }
    match path.strip_prefix(from) {
        Some(rest) if rest.starts_with('\\') => format!("{to}{rest}"),
        _ => path.to_string(),
    }
}

/// The folder part of an absolute path.
#[must_use]
pub fn dirname(path: &str) -> &str {
    path.rsplit_once(['\\', '/']).map_or("", |(d, _)| d)
}

/// The last part of an absolute path.
#[must_use]
pub fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// A file or folder name with the characters Windows forbids replaced by `-`, trimmed.
#[must_use]
pub fn safe_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect();
    replaced.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Vault;

    #[test]
    fn splits_and_joins_paths() {
        let vaults = [
            Vault {
                path: "C:\\v\\A".into(),
                name: "A".into(),
            },
            Vault {
                path: "C:\\v\\AB".into(),
                name: "AB".into(),
            },
        ];
        assert_eq!(
            vault_of(&vaults, "c:\\V\\ab\\x.md").map(|v| v.name.as_str()),
            Some("AB")
        );
        assert_eq!(vault_of(&vaults, "C:\\v\\A"), None);
        assert_eq!(relative("C:\\v\\A", "C:\\v\\A\\Genel\\x.md"), "Genel/x.md");
        assert_eq!(join("C:\\v\\A", "Genel/x.md"), "C:\\v\\A\\Genel\\x.md");
        assert_eq!(note_name("C:\\v\\A\\Genel\\Not.MD"), "Not");
        assert_eq!(parent("Genel/x.md"), "Genel");
        assert_eq!(parent("x.md"), ".");
        assert_eq!(
            remap(r"C:\v\A\Genel\x.md", r"C:\v\A\Genel", r"C:\v\A\Arşiv"),
            r"C:\v\A\Arşiv\x.md"
        );
        assert_eq!(
            remap(r"C:\v\A\Genel2\x.md", r"C:\v\A\Genel", r"C:\v\B"),
            r"C:\v\A\Genel2\x.md"
        );
        assert_eq!(dirname(r"C:\v\A\x.md"), r"C:\v\A");
        assert_eq!(basename(r"C:\v\A\x.md"), "x.md");
        assert_eq!(safe_name(" a/b:c? "), "a-b-c-");
    }
}

//! The Windows shell features the programs use through PowerShell, which every supported Windows has: shortcuts in
//! the user's special folders (Desktop, Start menu) and plain message boxes. Nothing here needs administrator rights.

use std::path::Path;
use std::process::Command;

/// A special folder of the user, by its .NET name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    /// The desktop.
    Desktop,
    /// The Start menu's program list.
    StartMenu,
}

impl Folder {
    fn name(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::StartMenu => "Programs",
        }
    }
}

/// Characters that end a PowerShell single-quoted string: the apostrophe and the typographic single quotes.
const SINGLE_QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];

/// A PowerShell single-quoted string literal: every character that would end it is doubled.
#[must_use]
pub fn ps_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        out.push(c);
        if SINGLE_QUOTES.contains(&c) {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// The language of the Windows interface as a lower-case tag (`tr-tr`, `zh-cn`), or `None` when it cannot be read.
#[must_use]
pub fn ui_language() -> Option<String> {
    powershell("(Get-UICulture).Name")
        .ok()
        .map(|name| name.to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
}

/// Runs a PowerShell script; its standard output, or its error text.
fn powershell(script: &str) -> Result<String, String> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Puts a shortcut named `name` (without `.lnk`) in a special folder, pointing at `target` with its icon.
///
/// # Errors
/// The shell's message when the shortcut cannot be written.
pub fn create_shortcut(
    folder: Folder,
    name: &str,
    target: &Path,
    arguments: &str,
) -> Result<(), String> {
    let target_text = target.to_string_lossy();
    let work = target
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let script = format!(
        "$d=[Environment]::GetFolderPath({folder}); $s=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $d {link})); \
         $s.TargetPath={target}; $s.Arguments={args}; $s.WorkingDirectory={work}; $s.IconLocation={icon}; $s.Save()",
        folder = ps_quote(folder.name()),
        link = ps_quote(&format!("{name}.lnk")),
        target = ps_quote(&target_text),
        args = ps_quote(arguments),
        work = ps_quote(&work),
        icon = ps_quote(&format!("{target_text},0")),
    );
    powershell(&script).map(|_| ())
}

/// Whether a shortcut is in a special folder.
#[must_use]
pub fn shortcut_exists(folder: Folder, name: &str) -> bool {
    let script = format!(
        "Test-Path -LiteralPath (Join-Path ([Environment]::GetFolderPath({folder})) {link})",
        folder = ps_quote(folder.name()),
        link = ps_quote(&format!("{name}.lnk")),
    );
    powershell(&script).is_ok_and(|out| out.eq_ignore_ascii_case("true"))
}

/// The user's list of installed programs (Settings › Apps), which needs no administrator rights.
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall";

fn reg(args: &[&str]) -> Result<(), String> {
    let out = Command::new("reg")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Corrects the version Settings › Apps shows for the program listed under `entry` (after an older version was put
/// back).
///
/// # Errors
/// The registry tool's message when the value cannot be written.
pub fn set_app_version(entry: &str, version: &str) -> Result<(), String> {
    let key = format!(r"{UNINSTALL_KEY}\{entry}");
    reg(&[
        "add",
        &key,
        "/v",
        "DisplayVersion",
        "/t",
        "REG_SZ",
        "/d",
        version,
        "/f",
    ])
}

/// The answer a message box can give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Yes or OK.
    Yes,
    /// No, Cancel or closed.
    No,
}

/// Shows a message box; a question offers Yes and No.
#[must_use]
pub fn message(title: &str, text: &str, kind: MessageKind) -> Answer {
    let buttons = if kind == MessageKind::Question {
        "YesNo"
    } else {
        "OK"
    };
    let icon = match kind {
        MessageKind::Question => "Question",
        MessageKind::Info => "Information",
        MessageKind::Error => "Error",
    };
    let script = format!(
        "Add-Type -AssemblyName PresentationFramework; [System.Windows.MessageBox]::Show({text}, {title}, {buttons}, {icon})",
        text = ps_quote(text),
        title = ps_quote(title),
        buttons = ps_quote(buttons),
        icon = ps_quote(icon),
    );
    match powershell(&script).as_deref() {
        Ok("Yes" | "OK") => Answer::Yes,
        _ => Answer::No,
    }
}

/// What a message box says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    /// Asks Yes or No.
    Question,
    /// Tells something.
    Info,
    /// Reports a failure.
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_for_powershell() {
        assert_eq!(ps_quote("C:\\It's here"), "'C:\\It''s here'");
        // PowerShell also ends a single-quoted string at the typographic quotes: each is doubled too
        assert_eq!(
            ps_quote("C:\\Users\\O\u{2019}Brien;calc;\u{2018}"),
            "'C:\\Users\\O\u{2019}\u{2019}Brien;calc;\u{2018}\u{2018}'"
        );
    }
}

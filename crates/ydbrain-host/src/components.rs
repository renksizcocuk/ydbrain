//! Windows components the programs rely on: the Microsoft Visual C++ runtime and the Microsoft Edge WebView2 Runtime
//! the window needs. A component is checked first; only a missing one is downloaded from Microsoft, its signature
//! checked, and installed. Nothing is downloaded on a computer that has both.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::shell;

/// A component: how to tell it is there and how to install it.
#[derive(Debug)]
pub struct Component {
    /// Name shown to the user.
    pub name: &'static str,
    /// Microsoft's download address.
    url: &'static str,
    /// File name of the downloaded installer.
    file: &'static str,
    /// Arguments for a quiet install.
    args: &'static [&'static str],
    /// Exit codes that mean installed (or already newer, or installed but waiting for a restart).
    ok_codes: &'static [i32],
    /// Registry key and value that report the installed component, and the value that means absent.
    keys: &'static [&'static str],
    value: &'static str,
}

/// The Microsoft Visual C++ runtime (x64); its installer asks Windows for permission.
pub const VC_RUNTIME: Component = Component {
    name: "Microsoft Visual C++ Runtime",
    url: "https://aka.ms/vs/17/release/vc_redist.x64.exe",
    file: "vc_redist.x64.exe",
    args: &["/install", "/quiet", "/norestart"],
    ok_codes: &[0, 1638, 3010],
    keys: &[
        r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64",
        r"HKLM\SOFTWARE\WOW6432Node\Microsoft\VisualStudio\14.0\VC\Runtimes\x64",
    ],
    value: "Installed",
};

/// The Microsoft Edge WebView2 Runtime; without administrator rights it installs for the current user.
pub const WEBVIEW2: Component = Component {
    name: "Microsoft Edge WebView2 Runtime",
    url: "https://go.microsoft.com/fwlink/p/?LinkId=2124703",
    file: "MicrosoftEdgeWebview2Setup.exe",
    args: &["/silent", "/install"],
    ok_codes: &[0],
    keys: &[
        r"HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        r"HKLM\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        r"HKCU\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
    ],
    value: "pv",
};

/// Every component, in install order.
pub const ALL: [&Component; 2] = [&VC_RUNTIME, &WEBVIEW2];

/// Values a registry answer reports for an absent or removed component.
const ABSENT_VALUES: [&str; 2] = ["0x0", "0.0.0.0"];
/// The signer every downloaded installer must carry.
const SIGNER: &str = "O=Microsoft Corporation";
/// Windows' own download tool (Windows 10 and later).
const DOWNLOADER: &str = "curl.exe";

/// The value a `reg query ... /v <name>` answer reports, unless it means absent.
fn reported_value(answer: &str) -> Option<&str> {
    answer
        .lines()
        .find(|l| l.contains("REG_"))
        .and_then(|l| l.split_whitespace().last())
        .filter(|v| !v.is_empty() && !ABSENT_VALUES.contains(v))
}

impl Component {
    /// Whether the component is installed.
    #[must_use]
    pub fn installed(&self) -> bool {
        self.keys.iter().any(|key| {
            Command::new("reg")
                .args(["query", key, "/v", self.value])
                .output()
                .is_ok_and(|out| {
                    out.status.success()
                        && reported_value(&String::from_utf8_lossy(&out.stdout)).is_some()
                })
        })
    }

    /// Downloads the installer into `work`, checks that Microsoft signed it, runs it quietly and checks the
    /// component is there afterwards.
    ///
    /// # Errors
    /// The step that failed: download, signature, install or the final check.
    pub fn install(&self, work: &Path) -> Result<(), String> {
        std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
        let installer = work.join(self.file);
        let downloaded = Command::new(DOWNLOADER)
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--output",
            ])
            .arg(&installer)
            .arg(self.url)
            .status()
            .map_err(|e| format!("download: {e}"))?;
        if !downloaded.success() {
            return Err(format!("download: {downloaded}"));
        }
        signed_by_microsoft(&installer)?;
        let status = Command::new(&installer)
            .args(self.args)
            .status()
            .map_err(|e| format!("install: {e}"))?;
        let _ = std::fs::remove_file(&installer);
        if !status.code().is_some_and(|c| self.ok_codes.contains(&c)) {
            return Err(format!("install: {status}"));
        }
        if self.installed() {
            Ok(())
        } else {
            Err("install: not found afterwards".into())
        }
    }
}

/// The components this computer lacks.
#[must_use]
pub fn missing() -> Vec<&'static Component> {
    ALL.into_iter().filter(|c| !c.installed()).collect()
}

/// A folder for the downloaded installers, under the user's temporary folder.
#[must_use]
pub fn work_dir() -> PathBuf {
    std::env::temp_dir().join("YDBrain-components")
}

/// Refuses an installer that does not carry a valid Microsoft signature.
fn signed_by_microsoft(installer: &Path) -> Result<(), String> {
    let script = format!(
        "$s = Get-AuthenticodeSignature -LiteralPath {}; if ($s.Status -eq 'Valid' -and $s.SignerCertificate.Subject -like '*{SIGNER}*') {{ 'signed' }}",
        shell::ps_quote(&installer.to_string_lossy())
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map_err(|e| format!("signature: {e}"))?;
    if String::from_utf8_lossy(&out.stdout).trim() == "signed" {
        Ok(())
    } else {
        let _ = std::fs::remove_file(installer);
        Err("signature: not signed by Microsoft".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_installed_values_from_registry_answers() {
        let version =
            "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\X\r\n    pv    REG_SZ    158.0.4370.61\r\n";
        assert_eq!(reported_value(version), Some("158.0.4370.61"));
        assert_eq!(
            reported_value("    Installed    REG_DWORD    0x1"),
            Some("0x1")
        );
        assert_eq!(reported_value("    Installed    REG_DWORD    0x0"), None);
        assert_eq!(
            reported_value("    pv    REG_SZ    0.0.0.0"),
            None,
            "a removed runtime"
        );
        assert_eq!(reported_value("ERROR: not found"), None);
    }
}

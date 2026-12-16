use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProcessKind {
    AntigravityApp,
    AgyCli,
    T3Code,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveProcessInfo {
    pub pid: u32,
    pub kind: ProcessKind,
    pub name: String,
    pub rss_mb: u32,
    pub caller_label: Option<String>,
    pub is_headless: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AncestorProcess {
    pub executable_name: String,
}

fn strip_exe_suffix(name: &str) -> &str {
    name.strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name)
}

/// Privacy-safe classifier for `agy` CLI argv (never reads or retains prompt text after `-p`/`--print`).
pub fn is_headless_agy_arguments(args: &[String]) -> bool {
    if args.len() <= 1 {
        return false;
    }
    let mut idx = 1usize;
    while idx < args.len() {
        let arg = args[idx].as_str();
        if arg == "--" {
            break;
        }
        if matches!(arg, "-p" | "--print" | "--print-timeout" | "--prompt")
            || arg.starts_with("-p=")
            || arg.starts_with("--print=")
            || arg.starts_with("--print-timeout=")
            || arg.starts_with("--prompt=")
        {
            return true;
        }
        if idx == 1 && arg.eq_ignore_ascii_case("acp") {
            return true;
        }
        if matches!(
            arg,
            "--model"
                | "--gemini-dir"
                | "--gemini_dir"
                | "--app-data-dir"
                | "--app_data_dir"
                | "--cwd"
                | "--workspace"
                | "--resume"
                | "--settings"
                | "--log-file"
        ) {
            idx += 2;
            continue;
        }
        idx += 1;
    }
    false
}

/// Identifies a concise, human-friendly host/caller label from an ancestor process chain
/// (immediate parent first), skipping shells and generic system wrappers.
pub fn caller_label_from_ancestors(ancestors: &[AncestorProcess]) -> Option<String> {
    for anc in ancestors {
        let base = strip_exe_suffix(anc.executable_name.trim());
        let lower = base.to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        // Skip generic shells & OS wrappers
        if matches!(
            lower.as_str(),
            "cmd"
                | "conhost"
                | "powershell"
                | "pwsh"
                | "sh"
                | "bash"
                | "zsh"
                | "fish"
                | "explorer"
                | "svchost"
                | "services"
                | "wininit"
                | "runtimebroker"
                | "openconsole"
                | "node"
        ) {
            continue;
        }

        let mapped = match lower.as_str() {
            "windowsterminal" | "wt" => "Windows Terminal",
            "code" => "VS Code",
            "code - insiders" => "VS Code Insiders",
            "antigravity" => "Antigravity",
            "t3" | "t3code" | "t3 code" | "t3-code" => "T3 Code",
            "cursor" => "Cursor",
            "zed" => "Zed",
            "wezterm-gui" | "wezterm" => "WezTerm",
            "alacritty" => "Alacritty",
            "warp" => "Warp",
            "windsurf" => "Windsurf",
            "electron" => "Electron",
            _ => base,
        };
        return Some(mapped.chars().take(32).collect());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_headless_agy_and_windows_ancestors() {
        assert!(is_headless_agy_arguments(&[
            "agy.exe".into(),
            "acp".into(),
        ]));
        assert!(is_headless_agy_arguments(&[
            "agy.exe".into(),
            "--model".into(),
            "gemini-4-neon".into(),
            "-p".into(),
            "ignored".into(),
        ]));
        assert!(!is_headless_agy_arguments(&[
            "agy.exe".into(),
            "--settings".into(),
            "probe.json".into(),
        ]));

        let label = caller_label_from_ancestors(&[
            AncestorProcess {
                executable_name: "pwsh.exe".into(),
            },
            AncestorProcess {
                executable_name: "WindowsTerminal.exe".into(),
            },
        ]);
        assert_eq!(label.as_deref(), Some("Windows Terminal"));
    }
}

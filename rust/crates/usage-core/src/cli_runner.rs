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
                | "dash"
                | "nu"
                | "login"
                | "tmux"
                | "tmux: server"
                | "screen"
                | "launchd"
                | "systemd"
                | "init"
                | "explorer"
                | "svchost"
                | "services"
                | "wininit"
                | "runtimebroker"
                | "openconsole"
                | "node"
                | "env"
        ) {
            continue;
        }

        let mapped = match lower.as_str() {
            "windowsterminal" | "wt" => "Windows Terminal",
            "terminal" => "Terminal",
            "iterm2" | "iterm" => "iTerm2",
            "ghostty" => "Ghostty",
            "kitty" => "Kitty",
            "konsole" => "Konsole",
            "gnome-terminal-server" | "gnome-terminal" | "kgx" => "GNOME Terminal",
            "ptyxis" => "Ptyxis",
            "foot" => "Foot",
            "tilix" => "Tilix",
            "xfce4-terminal" => "XFCE Terminal",
            "code" | "code helper" | "code helper (plugin)" => "VS Code",
            "code - insiders" => "VS Code Insiders",
            "antigravity" => "Antigravity",
            "t3" | "t3code" | "t3 code" | "t3-code" => "T3 Code",
            "cursor" => "Cursor",
            "zed" | "zed-editor" => "Zed",
            "wezterm-gui" | "wezterm" => "WezTerm",
            "alacritty" => "Alacritty",
            "warp" | "stable" => "Warp",
            "windsurf" => "Windsurf",
            "electron" => "Electron",
            _ => base,
        };
        return Some(mapped.chars().take(32).collect());
    }
    None
}

/// Extracts a 36-char lowercase conversation UUID from an open file descriptor path
/// (`presence/<uuid>.lock`, `conversations/<uuid>.db`, `conversations/<uuid>.db-wal`,
/// or `conversations/<uuid>.db-shm`). Pure path inspection — never reads file contents.
pub fn extract_conversation_uuid_from_open_path(path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    let p = std::path::Path::new(path);
    let file_name = p.file_name()?.to_str()?;
    let parent_dir = p.parent()?.file_name()?.to_str()?.to_ascii_lowercase();

    let candidate = if parent_dir == "presence" {
        file_name.strip_suffix(".lock")?
    } else if parent_dir == "conversations" {
        file_name
            .strip_suffix(".db-wal")
            .or_else(|| file_name.strip_suffix(".db-shm"))
            .or_else(|| file_name.strip_suffix(".db"))?
    } else {
        return None;
    };

    let bytes = candidate.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return None;
            }
        } else if !b.is_ascii_hexdigit() {
            return None;
        }
    }
    Some(candidate.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_headless_agy_and_cross_platform_ancestors() {
        assert!(is_headless_agy_arguments(&[
            "agy.exe".into(),
            "acp".into(),
        ]));
        assert!(is_headless_agy_arguments(&[
            "agy".into(),
            "--model".into(),
            "gemini-4-neon".into(),
            "-p".into(),
            "ignored".into(),
        ]));
        assert!(!is_headless_agy_arguments(&[
            "agy".into(),
            "--settings".into(),
            "probe.json".into(),
        ]));

        let win_label = caller_label_from_ancestors(&[
            AncestorProcess {
                executable_name: "pwsh.exe".into(),
            },
            AncestorProcess {
                executable_name: "WindowsTerminal.exe".into(),
            },
        ]);
        assert_eq!(win_label.as_deref(), Some("Windows Terminal"));

        let mac_label = caller_label_from_ancestors(&[
            AncestorProcess {
                executable_name: "zsh".into(),
            },
            AncestorProcess {
                executable_name: "iTerm2".into(),
            },
        ]);
        assert_eq!(mac_label.as_deref(), Some("iTerm2"));

        let linux_label = caller_label_from_ancestors(&[
            AncestorProcess {
                executable_name: "bash".into(),
            },
            AncestorProcess {
                executable_name: "tmux".into(),
            },
            AncestorProcess {
                executable_name: "kitty".into(),
            },
        ]);
        assert_eq!(linux_label.as_deref(), Some("Kitty"));

        assert_eq!(
            extract_conversation_uuid_from_open_path(
                "/Users/me/.gemini/antigravity/presence/12345678-ABCD-1234-abcd-1234567890ab.lock"
            )
            .as_deref(),
            Some("12345678-abcd-1234-abcd-1234567890ab")
        );
        assert_eq!(
            extract_conversation_uuid_from_open_path(
                "/home/me/.gemini/antigravity/conversations/12345678-1234-1234-1234-1234567890ab.db-wal"
            )
            .as_deref(),
            Some("12345678-1234-1234-1234-1234567890ab")
        );
        assert_eq!(
            extract_conversation_uuid_from_open_path("/home/me/.gemini/antigravity/conversations/not-a-uuid.db"),
            None
        );
    }
}

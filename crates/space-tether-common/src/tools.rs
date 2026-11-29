//! Installation sources and desktop entries used by onboarding and the CLI.
use crate::{Settings, agents::executable};
use std::{env, path::PathBuf};

pub struct DesktopTool {
    pub name: &'static str,
    pub entry: &'static str,
    pub website: &'static str,
}
pub const DESKTOP: [DesktopTool; 3] = [
    DesktopTool {
        name: "LM Studio",
        entry: "lm-studio.desktop",
        website: "https://lmstudio.ai/download",
    },
    DesktopTool {
        name: "Claude",
        entry: "claude-desktop.desktop",
        website: "https://claude.ai/",
    },
    DesktopTool {
        name: "ChatGPT",
        entry: "chatgpt.desktop",
        website: "https://chatgpt.com/",
    },
];
pub const CLI_PACKAGES: [(&str, &str); 4] = [
    ("codex", "npm:@openai/codex"),
    ("claude", "npm:@anthropic-ai/claude-code"),
    ("gemini", "npm:@google/gemini-cli"),
    ("opencode", "npm:opencode-ai"),
];
impl DesktopTool {
    pub fn installed(&self, s: &Settings) -> bool {
        let user = s.data.parent().unwrap();
        let shared =
            env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let dirs = env::split_paths(&shared).chain([
            user.into(),
            user.join("flatpak/exports/share"),
            PathBuf::from("/var/lib/flatpak/exports/share"),
        ]);
        dirs.into_iter()
            .any(|p| p.join("applications").join(self.entry).is_file())
            || (self.name == "LM Studio" && executable("lms").is_some())
    }
}

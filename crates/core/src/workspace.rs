use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMeta {
    pub id: String,
    pub name: String,
    pub folder_name: String,
    #[serde(default)]
    pub description: String,
    pub created_at: DateTime<Utc>,
}

/// Converts a user-facing subject name (such as `毛概` or `分子生物学`) into a safe,
/// human-readable directory name on macOS, Linux, and Windows.
pub fn sanitize_folder_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    while out.contains("..") {
        out = out.replace("..", "_");
    }
    let trimmed = out.trim().trim_matches('.').trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "未命名学科".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

/// Picks a unique folder name inside `workspaces/` without overwriting an existing subject folder.
pub fn unique_folder_name(base_name: &str, existing: &HashSet<String>) -> String {
    let base = sanitize_folder_name(base_name);
    if !existing.contains(&base) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base} ({suffix})");
        if !existing.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

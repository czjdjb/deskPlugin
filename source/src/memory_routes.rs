//! Read the Skill names referenced by the local Codex memory index notes.
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const LABELS: [(&str, &str, &str, &str); 6] = [
    ("technical-explain", "技术详解", "详解", "Explain"),
    ("paper-explain", "论文讲解", "论文", "Paper"),
    ("technical-intro", "知识点介绍", "介绍", "Intro"),
    ("learning-summary", "学习摘要", "摘要", "Summary"),
    ("memory-skill-router", "记忆与 Skill 维护", "维护", "Router"),
    ("ordinary-answer", "普通回答", "普通", "Reply"),
];

#[derive(PartialEq, Eq)]
struct SkillRoute {
    id: String,
    name: Option<String>,
}

static ROUTES: Mutex<Option<Vec<SkillRoute>>> = Mutex::new(None);

fn codex_dir() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
}

fn skill_name(codex: &Path, id: &str) -> Option<String> {
    let path = codex.join("skills").join(id).join("agents").join("openai.yaml");
    let metadata = fs::read_to_string(path).ok()?;
    let value = metadata.lines().find_map(|line| {
        line.trim_start().strip_prefix("display_name:").map(str::trim)
    })?;
    let name = if value.starts_with('"') {
        serde_json::from_str::<String>(value).ok()?
    } else if value.starts_with('\'') {
        value.strip_prefix('\'')?.strip_suffix('\'')?.replace("''", "'")
    } else {
        value.to_owned()
    };
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return None;
    }
    Some(name.to_owned())
}

fn route_ids(note: &str) -> impl Iterator<Item = &str> {
    note.lines().flat_map(|line| {
        line.split('`')
            .skip(1)
            .step_by(2)
            .filter_map(|span| span.strip_prefix('$'))
            .filter(|id| {
                id.len() <= 64
                    && id.split('-').all(|part| {
                        !part.is_empty()
                            && part.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                    })
            })
    })
}

fn read_index(dir: &Path) -> io::Result<Vec<String>> {
    let mut ids = BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().ends_with("-index.md") || !entry.file_type()?.is_file() {
            continue;
        }
        let note = fs::read_to_string(entry.path())?;
        ids.extend(route_ids(&note).map(str::to_owned));
    }
    let mut ordered = Vec::with_capacity(ids.len());
    for (id, _, _, _) in LABELS {
        if ids.remove(id) {
            ordered.push(id.to_owned());
        }
    }
    ordered.extend(ids);
    Ok(ordered)
}

pub fn refresh() {
    let new_routes = codex_dir().and_then(|codex| {
        let notes = codex.join("memories_v2").join("extensions").join("ad_hoc").join("notes");
        let ids = read_index(&notes).ok()?;
        Some(ids.into_iter().map(|id| SkillRoute {
            name: skill_name(&codex, &id),
            id,
        }).collect::<Vec<_>>())
    });
    let mut routes = ROUTES.lock().unwrap_or_else(|error| error.into_inner());
    if *routes == new_routes {
        return;
    }
    match &new_routes {
        Some(items) => {
            let ids: Vec<_> = items.iter().map(|route| route.id.as_str()).collect();
            crate::diagnose::log(format!("memory skill routes refreshed: {}", ids.join(", ")));
        }
        None => crate::diagnose::log("memory skill routes unavailable"),
    }
    *routes = new_routes;
}

pub struct Display {
    pub first: String,
    pub second: String,
    pub tooltip: String,
}

fn route_tooltip(labels: &[&str], chinese: bool) -> String {
    let heading = if chinese { format!("记忆路由（{}项）", labels.len()) } else { format!("Memory routes ({})", labels.len()) };
    let rows: Vec<_> = labels.chunks(4).map(|row| row.join(" · ")).collect();
    format!("{heading}\n{}", rows.join("\n"))
}

pub fn display(chinese: bool) -> Display {
    let routes = ROUTES.lock().unwrap_or_else(|error| error.into_inner());
    let (status, tooltip) = match routes.as_ref() {
        None if chinese => ("暂不可用", "无法读取本机 Codex 的长期记忆路由索引。"),
        None => ("Unavailable", "Could not read the local Codex memory route index."),
        Some(ids) if ids.is_empty() && chinese => ("暂无索引", "长期记忆索引中还没有 Skill 路由。"),
        Some(ids) if ids.is_empty() => ("No routes", "No Skill routes were found in the local memory index."),
        Some(ids) => {
            let labels: Vec<_> = ids
                .iter()
                .map(|route| {
                    let name = route.name.as_deref();
                    match LABELS.iter().find(|(id, _, _, _)| *id == route.id.as_str()) {
                        Some((_, original, zh, en)) if name.is_none() || name == Some(*original) => {
                            if chinese { *zh } else { *en }
                        }
                        _ => name.unwrap_or(route.id.as_str()),
                    }
                })
                .collect();
            return Display {
                first: if chinese { format!("记忆路由 {}项", labels.len()) } else { format!("{} routes", labels.len()) },
                second: if chinese { "悬停看分类".into() } else { "Hover for list".into() },
                tooltip: route_tooltip(&labels, chinese),
            };
        }
    };
    Display {
        first: status.to_owned(),
        second: String::new(),
        tooltip: tooltip.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_tooltip_preserves_all_seven_routes() {
        let labels = ["详解", "论文", "介绍", "摘要", "维护", "普通", "代码"];
        let text = route_tooltip(&labels, true);
        assert_eq!(text.lines().count(), 3);
        for label in labels { assert!(text.contains(label)); }
    }

    #[test]
    fn reads_inline_skill_ids_and_deduplicates_without_counting_file_references() {
        let note = concat!(
            "指定论文 → `$paper-explain`。\n",
            "沿用 `$technical-explain` 和 `technical-explain/references/svg-rules.md`。\n",
            "后续仍使用 `$paper-explain`。忽略 `$NOT-A-SKILL`、`$bad--id` 和 $loose-text。",
        );
        let ids: BTreeSet<_> = route_ids(note).collect();
        assert_eq!(ids, BTreeSet::from(["paper-explain", "technical-explain"]));
    }
}

//! Expert profiles: a mode that carries a memory scope, skill tags, and knowledge
//! sources (`memory_projects`, `skill_tags`, `knowledge`, `freshness_hours` in
//! `[modes.<name>]`).
//!
//! The expert section is a short description of where the expert's knowledge
//! lives and how fresh it is. It does not prefetch memory or prescribe a
//! workflow: the model decides when to pull a memory packet or a skill. The only
//! work done up front is a cheap freshness check of each knowledge source, so a
//! stale code graph or an outdated notes folder is labelled as such instead of
//! being read as ground truth.

use crate::AgentModeConfig;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Default age (hours) after which a knowledge folder counts as stale.
pub const DEFAULT_FRESHNESS_HOURS: u64 = 168;
/// A graph written within this window after the last commit counts as current.
const GRAPH_COMMIT_SLACK: Duration = Duration::from_secs(60);

/// Freshness of one knowledge source, checked when the mode is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freshness {
    /// Updated `age_hours` ago, within the freshness window.
    Fresh { age_hours: u64 },
    /// Older than the window, or older than the repo's last commit (code graphs).
    Stale { reason: String },
    /// A source repository read directly (git repo without a code graph). Age is
    /// informational only: the repo is the ground truth, so it is never stale.
    Source { age_hours: u64 },
    /// Present but unusable (for example `graphify-out` without `graph.json`).
    Broken { reason: String },
    /// The path does not exist.
    Missing,
}

impl Freshness {
    fn label(&self) -> String {
        match self {
            Self::Fresh { age_hours } => format!("fresh (updated {})", fmt_age(*age_hours)),
            Self::Source { age_hours } => {
                format!(
                    "source repo, read directly (last git activity {})",
                    fmt_age(*age_hours)
                )
            }
            Self::Stale { reason } => format!("STALE: {reason}. Prefer the source files"),
            Self::Broken { reason } => format!("BROKEN: {reason}. Do not use it"),
            Self::Missing => "missing".to_string(),
        }
    }
}

fn fmt_age(hours: u64) -> String {
    if hours < 48 {
        format!("{hours}h ago")
    } else {
        format!("{}d ago", hours / 24)
    }
}

fn expand_home(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn hours_since(t: SystemTime, now: SystemTime) -> u64 {
    now.duration_since(t).unwrap_or_default().as_secs() / 3600
}

/// Newest modification time among the folder itself and its direct children.
/// Shallow on purpose: this runs at session start and must stay cheap.
fn newest_shallow(dir: &Path) -> Option<SystemTime> {
    let mut newest = mtime(dir)?;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Some(t) = entry.metadata().ok().and_then(|m| m.modified().ok())
                && t > newest
            {
                newest = t;
            }
        }
    }
    Some(newest)
}

/// `.git/logs/HEAD` changes on every commit, checkout, and pull, so its mtime is a
/// cheap proxy for "last time the code moved" without spawning git.
fn repo_last_move(repo: &Path) -> Option<SystemTime> {
    mtime(&repo.join(".git").join("logs").join("HEAD"))
}

/// Check one knowledge source. `graphify-out` folders (or a repo that contains one)
/// are compared with the repo's last commit; other folders and files by age.
pub fn check_knowledge(path: &Path, max_hours: u64, now: SystemTime) -> Freshness {
    let graph_dir = if path.file_name().is_some_and(|n| n == "graphify-out") {
        Some(path.to_path_buf())
    } else if path.join("graphify-out").is_dir() {
        Some(path.join("graphify-out"))
    } else {
        None
    };

    if let Some(graph_dir) = graph_dir {
        if !graph_dir.exists() {
            return Freshness::Missing;
        }
        let Some(graph_time) = mtime(&graph_dir.join("graph.json")) else {
            return Freshness::Broken {
                reason: "graphify-out has no graph.json".to_string(),
            };
        };
        let repo = graph_dir.parent().unwrap_or(Path::new("."));
        if let Some(moved) = repo_last_move(repo)
            && moved > graph_time + GRAPH_COMMIT_SLACK
        {
            return Freshness::Stale {
                reason: format!(
                    "code graph built {}, before the last commit",
                    fmt_age(hours_since(graph_time, now))
                ),
            };
        }
        let age = hours_since(graph_time, now);
        if age > max_hours {
            return Freshness::Stale {
                reason: format!("code graph built {}", fmt_age(age)),
            };
        }
        return Freshness::Fresh { age_hours: age };
    }

    if path.join(".git").exists() {
        let moved = repo_last_move(path).or_else(|| mtime(path));
        return match moved {
            Some(t) => Freshness::Source {
                age_hours: hours_since(t, now),
            },
            None => Freshness::Missing,
        };
    }

    let newest = if path.is_dir() {
        newest_shallow(path)
    } else {
        mtime(path)
    };
    match newest {
        None => Freshness::Missing,
        Some(t) => {
            let age = hours_since(t, now);
            if age > max_hours {
                Freshness::Stale {
                    reason: format!("last updated {}", fmt_age(age)),
                }
            } else {
                Freshness::Fresh { age_hours: age }
            }
        }
    }
}

fn clean(list: &[String]) -> Vec<&str> {
    list.iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect()
}

/// True when the mode carries any expert field.
pub fn is_expert(cfg: &AgentModeConfig) -> bool {
    !clean(&cfg.memory_projects).is_empty()
        || !clean(&cfg.skill_tags).is_empty()
        || !clean(&cfg.knowledge).is_empty()
        || !clean(&cfg.done_when).is_empty()
        || cfg
            .evidence
            .as_deref()
            .is_some_and(|e| !e.trim().is_empty())
}

/// The task contract: the evidence a finished task must rest on and the
/// conditions that must hold before it is reported done. Goal drift between
/// sessions showed up as a clear goal with no stated evidence (a validation
/// case filed as a reproduction, a revision called finished before its reruns
/// existed), so the contract names the evidence and asks for each condition
/// to be reported against what was actually checked.
fn contract_section(cfg: &AgentModeConfig) -> Option<String> {
    let evidence = cfg
        .evidence
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty());
    let done_when = clean(&cfg.done_when);
    if evidence.is_none() && done_when.is_empty() {
        return None;
    }
    let mut out = String::from("\n## Task contract\n");
    if let Some(evidence) = evidence {
        out.push_str(&format!(
            "\nRequired evidence: {evidence}. If the work cannot produce this kind of \
             evidence (for example the original runs or observations are missing), say so \
             and record the task as not assessed. Never relabel it as a weaker kind of \
             evidence to call it done.\n"
        ));
    }
    if !done_when.is_empty() {
        out.push_str("\nDone when all of these hold:\n");
        for item in &done_when {
            out.push_str(&format!("- {item}\n"));
        }
    }
    out.push_str(
        "\nBefore reporting DONE, list every condition as met or not met, with the file, \
         run, or command that shows it, and state the evidence type you have. If any \
         condition is not met, report PARTIAL, not DONE.\n",
    );
    Some(out)
}

/// Build the expert section, or `None` when the mode is not an expert profile.
pub fn expert_scope_section(cfg: &AgentModeConfig) -> Option<String> {
    expert_scope_section_at(cfg, SystemTime::now())
}

/// Same as [`expert_scope_section`] with an explicit clock (for tests).
pub fn expert_scope_section_at(cfg: &AgentModeConfig, now: SystemTime) -> Option<String> {
    if !is_expert(cfg) {
        return None;
    }
    let projects = clean(&cfg.memory_projects);
    let tags = clean(&cfg.skill_tags);
    let knowledge = clean(&cfg.knowledge);
    let max_hours = cfg.freshness_hours.unwrap_or(DEFAULT_FRESHNESS_HOURS);

    let mut out = String::from("# Expert scope\n");
    if let Some(desc) = cfg
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("\nYou are the expert for: {desc}.\n"));
    }
    if !projects.is_empty() {
        out.push_str(&format!(
            "\nProject memory: {}. Pull it with the memory tools (for example \
             a `memory_packet` tool, then `memory_recall` for specifics) when past \
             results, decisions, or people matter. Memory from other projects is allowed \
             when the task crosses into them.\n",
            projects.join(", ")
        ));
    }
    if !tags.is_empty() {
        out.push_str(&format!(
            "\nSkills to search first: {}. Load a skill only when the task needs it.\n",
            tags.join(", ")
        ));
    }
    if !knowledge.is_empty() {
        out.push_str("\nKnowledge sources (checked when this mode started):\n");
        for raw in knowledge {
            let status = check_knowledge(&expand_home(raw), max_hours, now);
            out.push_str(&format!("- {raw}: {}\n", status.label()));
        }
    }
    if let Some(contract) = contract_section(cfg) {
        out.push_str(&contract);
    }
    out.push_str(
        "\nMemory and notes are dated evidence, not ground truth. When they disagree with \
         the files, data, or results archive, the files win: say so, and propose a memory \
         correction at the end of the task.",
    );
    Some(out)
}

/// The expert's home folder: `home` from the profile, or
/// `<jcode_dir>/experts/<mode>`. `None` when the mode is not an expert profile.
pub fn expert_home(mode_name: &str, cfg: &AgentModeConfig, jcode_dir: &Path) -> Option<PathBuf> {
    if let Some(home) = cfg.home.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        return Some(expand_home(home));
    }
    if !is_expert(cfg) {
        return None;
    }
    let name: String = mode_name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if name.is_empty() {
        return None;
    }
    Some(jcode_dir.join("experts").join(name))
}

/// Create the home layout (`notes/`, `scratch/`, a README) if it is missing.
/// Never overwrites anything already there.
pub fn ensure_expert_home(home: &Path, mode_name: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(home.join("notes"))?;
    std::fs::create_dir_all(home.join("scratch"))?;
    let readme = home.join("README.md");
    if !readme.exists() {
        std::fs::write(
            &readme,
            format!(
                "# Expert home: {mode_name}\n\n\
                 - notes/: findings, decisions and plans this expert keeps between sessions.\n\
                 - scratch/: temporary files; safe to clear.\n\n\
                 jcode files this expert's memory under this folder, whichever folder a \
                 session starts in. The folder a session starts in is only the work target.\n"
            ),
        )?;
    }
    Ok(())
}

/// Prompt paragraph that tells the agent where its home is.
pub fn home_section(home: &Path) -> String {
    format!(
        "## Your home\n\nYour home folder is {home}. Keep your notes (notes/), plans and \
         scratch files (scratch/) there, wherever this session was started. Do not leave \
         notes, plans or scratch files in the folder you were started in: that folder is the \
         work target, and you change it only as the task requires.",
        home = home.display()
    )
}

/// Memory root for a working folder: the home of the expert that owns it.
///
/// A folder belongs to an expert when it is inside the expert's home or inside
/// one of its knowledge sources; the longest (most specific) match wins. This
/// lets every session started anywhere inside an expert's repositories share
/// one memory instead of one memory file per start folder.
pub fn expert_memory_root(
    dir: &Path,
    modes: &std::collections::BTreeMap<String, AgentModeConfig>,
    jcode_dir: &Path,
) -> Option<PathBuf> {
    let mut best: Option<(usize, PathBuf)> = None;
    for (name, cfg) in modes {
        let Some(home) = expert_home(name, cfg, jcode_dir) else {
            continue;
        };
        let mut roots = vec![home.clone()];
        roots.extend(clean(&cfg.knowledge).into_iter().map(expand_home));
        for root in roots {
            let root = root.components().collect::<PathBuf>();
            if root.as_os_str().is_empty() || root == Path::new("/") {
                continue;
            }
            if dir.starts_with(&root) {
                let depth = root.components().count();
                if best.as_ref().is_none_or(|(d, _)| depth > *d) {
                    best = Some((depth, home.clone()));
                }
            }
        }
    }
    best.map(|(_, home)| home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmpdir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jcode-experts-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn expert(knowledge: Vec<String>) -> AgentModeConfig {
        AgentModeConfig {
            description: Some("Coastal sediment modelling".into()),
            memory_projects: vec!["coast-model".into(), " tides ".into(), "".into()],
            skill_tags: vec!["delft3d".into()],
            knowledge,
            ..Default::default()
        }
    }

    #[test]
    fn plain_mode_has_no_expert_section() {
        let cfg = AgentModeConfig {
            system_prompt_append: Some("Domain rules".into()),
            ..Default::default()
        };
        assert!(expert_scope_section(&cfg).is_none());
        assert_eq!(
            cfg.effective_system_prompt_append().as_deref(),
            Some("Domain rules")
        );
    }

    #[test]
    fn expert_section_lists_scope_and_is_appended_after_mode_text() {
        let mut cfg = expert(vec![]);
        cfg.system_prompt_append = Some("Domain rules".into());
        let text = cfg.effective_system_prompt_append().unwrap();
        assert!(text.starts_with("Domain rules\n\n# Expert scope"));
        assert!(text.contains("Project memory: coast-model, tides."));
        assert!(text.contains("Skills to search first: delft3d."));
        assert!(text.contains("the files win"));
    }

    #[test]
    fn graph_without_graph_json_is_broken() {
        let repo = tmpdir("broken");
        fs::create_dir_all(repo.join("graphify-out")).unwrap();
        fs::write(repo.join("graphify-out/GRAPH_REPORT.md"), "old").unwrap();
        let status = check_knowledge(&repo, 24, SystemTime::now());
        assert!(matches!(status, Freshness::Broken { .. }), "{status:?}");
        fs::remove_dir_all(repo).ok();
    }

    #[test]
    fn graph_older_than_last_commit_is_stale_and_newer_is_fresh() {
        let repo = tmpdir("graph");
        fs::create_dir_all(repo.join("graphify-out")).unwrap();
        fs::create_dir_all(repo.join(".git/logs")).unwrap();
        fs::write(repo.join("graphify-out/graph.json"), "{}").unwrap();
        let graph_time = mtime(&repo.join("graphify-out/graph.json")).unwrap();

        // Graph written after the last commit: fresh.
        fs::write(repo.join(".git/logs/HEAD"), "c1").unwrap();
        let commit = fs::File::options()
            .write(true)
            .open(repo.join(".git/logs/HEAD"))
            .unwrap();
        commit
            .set_modified(graph_time - Duration::from_secs(3600))
            .unwrap();
        let fresh = check_knowledge(&repo.join("graphify-out"), 24, SystemTime::now());
        assert!(matches!(fresh, Freshness::Fresh { .. }), "{fresh:?}");

        // A commit lands after the graph: stale.
        commit
            .set_modified(graph_time + Duration::from_secs(3600))
            .unwrap();
        let stale = check_knowledge(&repo, 24, SystemTime::now());
        assert!(matches!(stale, Freshness::Stale { .. }), "{stale:?}");
        fs::remove_dir_all(repo).ok();
    }

    #[test]
    fn notes_folder_goes_stale_by_age() {
        let dir = tmpdir("notes");
        fs::write(dir.join("results.md"), "r").unwrap();
        let now = SystemTime::now();
        assert!(matches!(
            check_knowledge(&dir, 168, now),
            Freshness::Fresh { .. }
        ));
        let later = now + Duration::from_secs(200 * 3600);
        assert!(matches!(
            check_knowledge(&dir, 168, later),
            Freshness::Stale { .. }
        ));
        assert_eq!(
            check_knowledge(&dir.join("nope"), 168, now),
            Freshness::Missing
        );
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn plain_git_repo_is_source_never_stale() {
        let repo = tmpdir("source");
        fs::create_dir_all(repo.join(".git/logs")).unwrap();
        fs::write(repo.join(".git/logs/HEAD"), "c1").unwrap();
        let later = SystemTime::now() + Duration::from_secs(1000 * 3600);
        let status = check_knowledge(&repo, 24, later);
        assert!(matches!(status, Freshness::Source { .. }), "{status:?}");
        fs::remove_dir_all(repo).ok();
    }

    #[test]
    fn knowledge_lines_carry_status_labels() {
        let dir = tmpdir("labels");
        let cfg = expert(vec![
            dir.display().to_string(),
            dir.join("missing").display().to_string(),
        ]);
        let text = expert_scope_section(&cfg).unwrap();
        assert!(text.contains(": fresh (updated 0h ago)"), "{text}");
        assert!(text.contains("missing: missing"), "{text}");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn expert_home_defaults_under_jcode_dir_and_honours_override() {
        let jd = Path::new("/j");
        assert_eq!(
            expert_home("wwb", &expert(vec![]), jd),
            Some(PathBuf::from("/j/experts/wwb"))
        );
        assert_eq!(expert_home("coding", &AgentModeConfig::default(), jd), None);
        let custom = AgentModeConfig {
            home: Some("/data/agents/tides".into()),
            ..Default::default()
        };
        assert_eq!(
            expert_home("tides", &custom, jd),
            Some(PathBuf::from("/data/agents/tides"))
        );
        assert_eq!(
            expert_home("a b/c", &expert(vec![]), jd),
            Some(PathBuf::from("/j/experts/a-b-c"))
        );
    }

    #[test]
    fn memory_root_follows_the_most_specific_expert() {
        let jd = Path::new("/j");
        let mut modes = std::collections::BTreeMap::new();
        modes.insert("lab".to_string(), expert(vec!["/w/lab".into()]));
        modes.insert("book".to_string(), expert(vec!["/w/lab/book".into()]));
        modes.insert("plain".to_string(), AgentModeConfig::default());
        let root = |d: &str| expert_memory_root(Path::new(d), &modes, jd);
        assert_eq!(root("/w/lab/src"), Some(PathBuf::from("/j/experts/lab")));
        assert_eq!(
            root("/w/lab/book/ch1"),
            Some(PathBuf::from("/j/experts/book"))
        );
        assert_eq!(
            root("/j/experts/lab/notes"),
            Some(PathBuf::from("/j/experts/lab"))
        );
        assert_eq!(root("/w/other"), None);
        assert_eq!(
            root("/w/labx"),
            None,
            "path prefix must match whole components"
        );
    }

    #[test]
    fn ensure_home_creates_layout_and_keeps_existing_readme() {
        let dir = tmpdir("home");
        let home = dir.join("experts/lab");
        ensure_expert_home(&home, "lab").unwrap();
        assert!(home.join("notes").is_dir() && home.join("scratch").is_dir());
        fs::write(home.join("README.md"), "mine").unwrap();
        ensure_expert_home(&home, "lab").unwrap();
        assert_eq!(fs::read_to_string(home.join("README.md")).unwrap(), "mine");
        assert!(home_section(&home).contains("Your home folder is"));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn contract_names_evidence_and_done_conditions() {
        let cfg: AgentModeConfig = serde_json::from_value(serde_json::json!({
            "evidence": "validation",
            "done_when": ["model compared with observed depths", " ", "tools/ci.py passes"]
        }))
        .unwrap();
        assert!(is_expert(&cfg), "a contract alone makes an expert profile");
        let text = expert_scope_section(&cfg).unwrap();
        assert!(text.contains("## Task contract"), "{text}");
        assert!(text.contains("Required evidence: validation."), "{text}");
        assert!(
            text.contains("- model compared with observed depths\n"),
            "{text}"
        );
        assert!(text.contains("- tools/ci.py passes\n"), "{text}");
        assert!(
            !text.contains("- \n"),
            "blank conditions are dropped: {text}"
        );
        assert!(text.contains("report PARTIAL, not DONE"), "{text}");
    }

    #[test]
    fn profile_without_contract_has_no_contract_section() {
        let text = expert_scope_section(&expert(vec![])).unwrap();
        assert!(!text.contains("Task contract"), "{text}");
    }

    #[test]
    fn contract_fields_merge_overlay_first() {
        let base = AgentModeConfig {
            evidence: Some("verification".into()),
            done_when: vec!["tests pass".into()],
            ..Default::default()
        };
        let overlay = AgentModeConfig {
            evidence: Some("validation".into()),
            ..Default::default()
        };
        let merged = base.merged_with(&overlay);
        assert_eq!(merged.evidence.as_deref(), Some("validation"));
        assert_eq!(merged.done_when, vec!["tests pass".to_string()]);
    }

    #[test]
    fn expert_fields_deserialize_and_merge() {
        let cfg: AgentModeConfig = serde_json::from_value(serde_json::json!({
            "memory_projects": ["model-distill"],
            "knowledge": ["~/Projects/model-distill"],
            "freshness_hours": 48
        }))
        .unwrap();
        assert!(is_expert(&cfg));
        let base = expert(vec!["~/a".into()]);
        let merged = base.merged_with(&cfg);
        assert_eq!(merged.memory_projects, vec!["model-distill".to_string()]);
        assert_eq!(merged.skill_tags, vec!["delft3d".to_string()]);
        assert_eq!(merged.freshness_hours, Some(48));
    }
}

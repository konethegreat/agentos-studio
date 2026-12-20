//! Antigravity model catalog: `agy models` ids turned into structured facts.
//!
//! `agy models` prints one `id<TAB>label` line per model across the Gemini and Claude families,
//! with an effort suffix (`low`, `medium`, `high`, `xhigh`) on most of them. Studio needs to
//! reason about those ids (family, tier, effort, a static strength hint per family and tier)
//! without a model call and without a hand-maintained list that drifts from the CLI.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    /// Provider family: `anthropic`, `google` or `unknown`.
    pub family: String,
    /// Tier inside the family: `opus`, `sonnet`, `orchestrator`, `neon`, `carbon`, `helium`,
    /// `hydrogen` or `other`.
    pub tier: String,
    /// Effort suffix on the id or label (`low`, `medium`, `high`, `xhigh`), when present.
    pub effort: Option<String>,
    /// Static strength hint from 0 to 100 for the family and tier, adjusted by effort.
    pub strength: u8,
    /// One-line explanation of the strength hint.
    pub strength_note: String,
    /// Quota group the model bills against in `agy usage`: `Gemini` or `Claude and GPT`.
    pub quota_group: String,
}

fn family_of(id: &str) -> &'static str {
    let i = id.trim().to_ascii_lowercase();
    if i.starts_with("claude") {
        "anthropic"
    } else if i.starts_with("gemini") || i.contains("orchestrator") {
        "google"
    } else {
        "unknown"
    }
}

fn tier_of(family: &str, id: &str) -> &'static str {
    let i = id.to_ascii_lowercase();
    match family {
        "anthropic" => {
            if i.contains("opus") {
                "opus"
            } else if i.contains("sonnet") {
                "sonnet"
            } else {
                "other"
            }
        }
        "google" => {
            if i.contains("orchestrator") {
                "orchestrator"
            } else if i.contains("neon") {
                "neon"
            } else if i.contains("carbon") {
                "carbon"
            } else if i.contains("helium") {
                "helium"
            } else if i.contains("hydrogen") {
                "hydrogen"
            } else {
                "other"
            }
        }
        _ => "other",
    }
}

fn effort_of(id: &str, label: &str) -> Option<String> {
    const LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];
    if let Some(open) = label.rfind('(') {
        if let Some(close) = label[open..].find(')') {
            let inner = label[open + 1..open + close].trim().to_ascii_lowercase();
            if LEVELS.contains(&inner.as_str()) {
                return Some(inner);
            }
        }
    }
    let suffix = id.rsplit('-').next().unwrap_or("").to_ascii_lowercase();
    LEVELS.contains(&suffix.as_str()).then_some(suffix)
}

fn base_strength(family: &str, tier: &str) -> (u8, &'static str) {
    match (family, tier) {
        ("anthropic", "opus") => (92, "flagship reasoning and long coding tasks"),
        ("anthropic", "sonnet") => (84, "balanced coding, reviews and fast fixes"),
        ("google", "orchestrator") => (88, "planning and decomposition across steps"),
        ("google", "neon") => (86, "strongest Gemini workhorse for hard coding"),
        ("google", "carbon") => (80, "balanced Gemini general work"),
        ("google", "helium") => (74, "fast Gemini turns for small edits"),
        ("google", "hydrogen") => (68, "light Gemini turns for lookups and summaries"),
        (_, _) => (50, "unclassified model, treated as a general fallback"),
    }
}

fn effort_delta(effort: Option<&str>) -> i16 {
    match effort {
        Some("low") => -8,
        Some("medium") => -3,
        Some("high") => 2,
        Some("xhigh") => 5,
        _ => 0,
    }
}

/// Classify one `agy models` entry into the catalog. Pure.
pub fn classify(id: &str, label: &str) -> ModelInfo {
    let id = id.trim();
    let label = label.trim();
    let family = family_of(id);
    let tier = tier_of(family, id);
    let effort = effort_of(id, label);
    let (base, note) = base_strength(family, tier);
    let strength = (base as i16 + effort_delta(effort.as_deref())).clamp(0, 100) as u8;
    let quota_group = match family {
        "anthropic" => "Claude and GPT",
        _ => "Gemini",
    };
    ModelInfo {
        id: id.to_string(),
        label: label.to_string(),
        family: family.to_string(),
        tier: tier.to_string(),
        effort,
        strength,
        strength_note: note.to_string(),
        quota_group: quota_group.to_string(),
    }
}

/// Parse `agy models` output (`id<TAB>label` lines) into the catalog. Lines without both columns
/// and ids containing spaces (status noise such as `Fetching available models...`) are skipped.
/// Pure.
pub fn catalog(out: &str) -> Vec<ModelInfo> {
    out.lines()
        .filter_map(|line| {
            let (id, label) = line.split_once('\t')?;
            let id = id.trim();
            if id.is_empty() || id.contains(' ') {
                return None;
            }
            Some(classify(id, label))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIVE: &str = "Fetching available models...\n\
gemini-4-neon-high\tGemini Neon (High)\n\
gemini-4-neon-xhigh\tGemini Neon (XHigh)\n\
gemini-4-neon-medium\tGemini Neon (Medium)\n\
gemini-4-neon-low\tGemini Neon (Low)\n\
gemini-4-carbon-medium\tGemini Carbon (Medium)\n\
gemini-4-carbon-high\tGemini Carbon (High)\n\
gemini-4-carbon-low\tGemini Carbon (Low)\n\
gemini-helium-high\tGemini Helium (High)\n\
gemini-helium-xhigh\tGemini Helium (XHigh)\n\
gemini-helium-medium\tGemini Helium (Medium)\n\
gemini-helium-low\tGemini Helium (Low)\n\
gemini-4-hydrogen-high\tGemini Hydrogen (High)\n\
gemini-4-hydrogen-xhigh\tGemini Hydrogen (XHigh)\n\
gemini-4-hydrogen-medium\tGemini Hydrogen (Medium)\n\
gemini-4-hydrogen-low\tGemini Hydrogen (Low)\n\
gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n\
gemini-pro-orchestrator\tOrchestrator (Carbon)\n\
claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n\
claude-opus-5-5-medium\tClaude Opus 5.5 (Medium)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n\
claude-sonnet-5-5-low\tClaude Sonnet 5.5 (Low)\n\
claude-sonnet-5-5-medium\tClaude Sonnet 5.5 (Medium)\n\
claude-sonnet-5-5-high\tClaude Sonnet 5.5 (High)\n";

    #[test]
    fn catalog_parses_the_live_agy_list() {
        let c = catalog(LIVE);
        assert_eq!(c.len(), 23);
        let mut ids: Vec<&str> = c.iter().map(|m| m.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 23, "every id is kept once");
        assert!(c.iter().all(|m| m.family != "unknown" && m.tier != "other"));
    }

    #[test]
    fn claude_models_map_to_anthropic_tiers_and_effort() {
        let c = catalog(LIVE);
        let opus = c.iter().find(|m| m.id == "claude-opus-5-5-high").unwrap();
        assert_eq!(opus.label, "Claude Opus 5.5 (High)");
        assert_eq!(opus.family, "anthropic");
        assert_eq!(opus.tier, "opus");
        assert_eq!(opus.effort.as_deref(), Some("high"));
        assert_eq!(opus.quota_group, "Claude and GPT");
        let sonnet = c.iter().find(|m| m.id == "claude-sonnet-5-5-low").unwrap();
        assert_eq!(sonnet.tier, "sonnet");
        assert_eq!(sonnet.effort.as_deref(), Some("low"));
        assert!(opus.strength > sonnet.strength);
    }

    #[test]
    fn gemini_models_map_to_google_tiers_and_orchestrators_have_no_effort() {
        let c = catalog(LIVE);
        let neon = c.iter().find(|m| m.id == "gemini-4-neon-xhigh").unwrap();
        assert_eq!(neon.family, "google");
        assert_eq!(neon.tier, "neon");
        assert_eq!(neon.effort.as_deref(), Some("xhigh"));
        assert_eq!(neon.quota_group, "Gemini");
        let helium = c.iter().find(|m| m.id == "gemini-helium-high").unwrap();
        assert_eq!(helium.tier, "helium");
        for id in ["gemini-pro-orchestrator-neon", "gemini-pro-orchestrator"] {
            let o = c.iter().find(|m| m.id == id).unwrap();
            assert_eq!(o.family, "google", "{id}");
            assert_eq!(o.tier, "orchestrator", "{id}");
            assert_eq!(o.effort, None, "{id}");
            assert_eq!(o.quota_group, "Gemini");
        }
    }

    #[test]
    fn strength_hints_are_ordered_by_tier_and_effort() {
        let c = catalog(LIVE);
        let s = |id: &str| c.iter().find(|m| m.id == id).unwrap().strength;
        assert!(s("claude-opus-5-5-high") > s("claude-sonnet-5-5-high"));
        assert!(s("gemini-4-neon-high") > s("gemini-4-carbon-high"));
        assert!(s("gemini-4-carbon-high") > s("gemini-helium-high"));
        assert!(s("gemini-helium-high") > s("gemini-4-hydrogen-high"));
        assert!(s("gemini-4-neon-xhigh") > s("gemini-4-neon-high"));
        assert!(s("gemini-4-neon-high") > s("gemini-4-neon-medium"));
        assert!(s("gemini-4-neon-medium") > s("gemini-4-neon-low"));
    }

    #[test]
    fn unknown_models_keep_a_static_fallback_and_junk_lines_are_skipped() {
        let m = classify("mystery-model-next", "Mystery");
        assert_eq!(m.family, "unknown");
        assert_eq!(m.tier, "other");
        assert_eq!(m.effort, None);
        assert_eq!(m.strength, 50);
        assert!(m.strength_note.contains("unclassified"));
        let c = catalog("noise line\n\nmystery\tMystery Model (Beta)\n");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].id, "mystery");
        assert_eq!(c[0].effort, None);
    }
}

/// Deterministic safety policy applied on top of every AI verdict.
///
/// The model's answer is advice from an untrusted source: it can be wrong,
/// overconfident, or steered by a hostile folder name. What it may NOT do is
/// decide on its own that something is pre-selected for deletion. This module
/// sets a ceiling per item from facts DevDisk gathered itself; the final
/// safety is whichever is MORE cautious — the model's verdict or the ceiling.
///
/// "safe" (pre-selected) survives only for a pure cache, a verified project
/// build output, or an app cache — inside the home folder, with a confident,
/// compatible verdict.

use crate::ai::items::LLMItem;
use crate::types::Verdict;
use std::collections::{HashMap, HashSet};
use std::path::Path;

const CATEGORIES: &[&str] =
    &["regenerable", "rebuildable", "cache", "model-weights", "config", "risky", "unknown"];

/// Minimum model confidence for showing its "remove this" as a suggestion.
const SUGGEST_FLOOR: f32 = 0.6;

fn rank(safety: &str) -> u8 {
    match safety {
        "safe" => 0,
        "keep" => 2,
        _ => 1, // "confirm" and anything unexpected
    }
}
fn name(rank: u8) -> &'static str {
    match rank {
        0 => "safe",
        1 => "confirm",
        _ => "keep",
    }
}

/// The most permissive safety DevDisk's own facts allow for this item, and why.
fn ceiling(item: &LLMItem, home: &Path) -> (u8, &'static str) {
    let path = Path::new(&item.id);
    if crate::actions::guard::deny_reason(path, home).is_some() {
        return (2, "protected location");
    }
    let marker = item.marker.as_deref().unwrap_or("");
    let by_type = match item.item_type {
        "toolchain" => match marker {
            "cache" => (0, ""),
            "config" => (2, "holds settings or credentials"),
            "model-weights" => (1, "model downloads are slow to fetch again"),
            "archive" => (1, "not regenerated automatically"),
            _ => (1, "a tool's own folder, not just a cache"),
        },
        "app_cache" => {
            if marker == "expensive-redownload" {
                (1, "large download to fetch again")
            } else {
                (0, "")
            }
        }
        // listed only when a project file proves it is build output
        "project_artifact" => {
            if marker.is_empty() {
                (1, "not proven to be build output")
            } else if item.active {
                (1, "this project was worked on recently — it may be open or running")
            } else {
                (0, "")
            }
        }
        "orphan" => (1, "ownership is a guess — the owning app may still be installed"),
        _ => (1, "not a recognised kind of item"),
    };
    // Build output is listed only with its project file beside it and only
    // when this user owns it, so it is as disposable on another disk as at
    // home. Anything else outside the home folder gets a human look first.
    if by_type.0 == 0 && !path.starts_with(home) && item.item_type != "project_artifact" {
        return (1, "outside your home folder");
    }
    by_type
}

/// Apply the policy. `items` is exactly what was sent to the model.
/// Verdicts for ids that were never sent are dropped; an id answered twice
/// keeps its most cautious answer; `reclaim` is replaced by the measured size.
pub fn apply(items: &[LLMItem], verdicts: Vec<Verdict>, threshold: f32, home: &Path) -> Vec<Verdict> {
    let known: HashMap<&str, &LLMItem> = items.iter().map(|i| (i.id.as_str(), i)).collect();
    let threshold = if threshold.is_finite() { threshold.clamp(0.5, 1.0) } else { 0.8 };

    let mut out: Vec<Verdict> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut _dropped: HashSet<String> = HashSet::new();

    for mut v in verdicts {
        let Some(item) = known.get(v.id.as_str()) else {
            _dropped.insert(v.id);
            continue; // the model invented or altered a path
        };

        if !CATEGORIES.contains(&v.category.as_str()) {
            v.category = "unknown".into();
        }
        v.confidence = if v.confidence.is_finite() { v.confidence.clamp(0.0, 1.0) } else { 0.0 };
        v.reclaim = item.size;

        // Remember the model's own recommendation: it may still be shown as
        // a suggestion after the policy has held the item back.
        let ai_level = rank(&v.safety);
        v.ai_safety = name(ai_level).to_string();
        let mut level = ai_level;
        let mut reasons: Vec<&str> = Vec::new();

        // the spec's own rules about categories
        match v.category.as_str() {
            "config" => {
                if level < 2 { reasons.push("settings/credentials are always kept"); }
                level = level.max(2);
            }
            "model-weights" | "risky" | "unknown" => {
                if level < 1 { reasons.push("this category is never auto-selected"); }
                level = level.max(1);
            }
            _ => {}
        }
        if v.confidence < threshold {
            if level < 1 { reasons.push("the AI was not confident enough"); }
            level = level.max(1);
        }
        let (cap, why) = ceiling(item, home);
        if level < cap {
            reasons.push(why);
            level = cap;
        }

        v.safety = name(level).to_string();
        // A suggestion is advice shown next to an UNTICKED row. It exists
        // only for items the user may still choose (never for "keep"). It
        // needs the model to lean towards removal (SUGGEST_FLOOR), not to
        // clear the pre-selection threshold: that threshold decides what
        // gets ticked, and a suggestion never ticks anything.
        v.suggested = ai_level == 0 && level == 1 && v.confidence >= SUGGEST_FLOOR;
        if !reasons.is_empty() {
            let note = format!("[DevDisk safety policy: {}]", reasons.join("; "));
            v.reason = if v.reason.trim().is_empty() { note } else { format!("{} {note}", v.reason.trim()) };
        }

        match seen.get(&v.id) {
            Some(&idx) => {
                if rank(&v.safety) > rank(&out[idx].safety) {
                    out[idx] = v;
                }
            }
            None => {
                seen.insert(v.id.clone(), out.len());
                out.push(v);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/alice";

    fn item(id: &str, ty: &'static str, marker: Option<&str>) -> LLMItem {
        LLMItem {
            id: id.into(),
            item_type: ty,
            size: 1_000,
            tool: None,
            app: None,
            marker: marker.map(String::from),
            last_used: None,
            active: false,
        }
    }
    fn verdict(id: &str, category: &str, safety: &str, confidence: f32) -> Verdict {
        Verdict {
            id: id.into(),
            category: category.into(),
            safety: safety.into(),
            reclaim: 999_999_999_999,
            regen: "auto".into(),
            reason: "model says so".into(),
            confidence,
            ai_safety: String::new(),
            suggested: false,
        }
    }
    fn run(items: &[LLMItem], v: Vec<Verdict>) -> Vec<Verdict> {
        apply(items, v, 0.8, Path::new(HOME))
    }
    fn safety_of(items: &[LLMItem], v: Verdict) -> String {
        run(items, vec![v]).pop().map(|x| x.safety).unwrap_or_else(|| "<dropped>".into())
    }

    #[test]
    fn a_confident_safe_verdict_on_a_real_cache_stays_safe() {
        let items = [
            item("/Users/alice/Library/Caches/com.example", "app_cache", None),
            item("/Users/alice/dev/app/node_modules", "project_artifact", Some("package.json")),
            item("/Users/alice/.cache/pip", "toolchain", Some("cache")),
        ];
        for it in &items {
            let v = verdict(&it.id, "cache", "safe", 0.95);
            assert_eq!(safety_of(&items, v), "safe", "{}", it.id);
        }
    }

    #[test]
    fn the_model_cannot_make_a_tool_root_or_orphan_or_unknown_safe() {
        let items = [
            item("/Users/alice/.cargo", "toolchain", Some("toolchain")),
            item("/Users/alice/.android", "toolchain", Some("toolchain")),
            item("/Users/alice/.cache/huggingface", "toolchain", Some("model-weights")),
            item("/Users/alice/Library/Developer/Xcode/Archives", "toolchain", Some("archive")),
            item("/Users/alice/Library/Application Support/BraveSoftware", "orphan", Some("owner-app-uninstalled")),
            item("/Users/alice/Movies/wedding.mov", "unknown", None),
            item("/Users/alice/.weirdtool", "unknown", None),
            item("/Users/alice/Library/Caches/ollama-models", "app_cache", Some("expensive-redownload")),
            item("/Users/alice/dev/x/build", "project_artifact", None),
        ];
        for it in &items {
            // the most persuasive verdict a model could give
            let v = verdict(&it.id, "cache", "safe", 1.0);
            assert_eq!(safety_of(&items, v), "confirm", "{} must not be pre-selected", it.id);
        }
    }

    #[test]
    fn config_items_and_protected_paths_are_always_kept() {
        let items = [
            item("/Users/alice/.ssh", "toolchain", Some("config")),
            item("/Users/alice/.docker", "toolchain", Some("config")),
            item("/Users/alice/Library/Keychains", "unknown", None),
            item("/Users/alice/Documents", "unknown", None),
            item("/Users/alice/Library/Caches/thing", "app_cache", None),
        ];
        for it in &items[..4] {
            let v = verdict(&it.id, "cache", "safe", 1.0);
            assert_eq!(safety_of(&items, v), "keep", "{}", it.id);
        }
        // the model calling a real cache "config" also means keep
        assert_eq!(safety_of(&items, verdict(&items[4].id, "config", "safe", 1.0)), "keep");
    }

    #[test]
    fn risky_categories_and_low_confidence_never_stay_safe() {
        let items = [item("/Users/alice/Library/Caches/com.example", "app_cache", None)];
        let id = &items[0].id;
        for cat in ["model-weights", "risky", "unknown", "made-up-category", ""] {
            assert_eq!(safety_of(&items, verdict(id, cat, "safe", 1.0)), "confirm", "category {cat:?}");
        }
        for conf in [0.0, 0.5, 0.79, f32::NAN, -1.0, f32::NEG_INFINITY] {
            assert_eq!(safety_of(&items, verdict(id, "cache", "safe", conf)), "confirm", "confidence {conf}");
        }
        // out-of-range "confidence" is clamped, not trusted as extra sure
        let v = run(&items, vec![verdict(id, "cache", "safe", 42.0)]);
        assert_eq!(v[0].confidence, 1.0);
        // unexpected safety strings fall back to confirm
        assert_eq!(safety_of(&items, verdict(id, "cache", "SAFE!!", 1.0)), "confirm");
        assert_eq!(safety_of(&items, verdict(id, "cache", "delete", 1.0)), "confirm");
    }

    #[test]
    fn caches_outside_home_are_never_pre_selected() {
        let items = [item("/Library/Caches/com.example.helper", "app_cache", None)];
        assert_eq!(safety_of(&items, verdict(&items[0].id, "cache", "safe", 1.0)), "confirm");
    }

    #[test]
    fn verified_build_output_on_another_disk_may_be_pre_selected_but_nothing_else_there() {
        let items = [
            item("/Volumes/Dev/app/node_modules", "project_artifact", Some("package.json")),
            item("/Volumes/Dev/app/build", "project_artifact", None),
            item("/Volumes/Dev/Caches/thing", "app_cache", None),
            item("/Volumes/Dev/.cache/pip", "toolchain", Some("cache")),
            item("/Volumes/Dev", "project_artifact", Some("package.json")),
        ];
        let v = |i: usize| safety_of(&items, verdict(&items[i].id, "cache", "safe", 1.0));
        assert_eq!(v(0), "safe");
        assert_eq!(v(1), "confirm", "no project file → unproven");
        assert_eq!(v(2), "confirm");
        assert_eq!(v(3), "confirm");
        assert_eq!(v(4), "keep", "a whole volume is protected whatever it is called");
    }

    #[test]
    fn the_ai_can_suggest_risky_items_but_a_suggestion_is_never_a_selection() {
        let items = [
            item("/Users/alice/.cargo", "toolchain", Some("toolchain")),
            item("/Users/alice/Library/Application Support/OldApp", "orphan", Some("owner-app-uninstalled")),
            item("/Users/alice/.cache/huggingface", "toolchain", Some("model-weights")),
            item("/Users/alice/Movies/raw-footage.mov", "unknown", None),
            item("/Users/alice/Library/Caches/com.example", "app_cache", None),
            item("/Users/alice/.ssh", "toolchain", Some("config")),
        ];
        // confident "remove it" on risky things → held for review, flagged as a suggestion
        for it in &items[..4] {
            for cat in ["cache", "risky", "rebuildable"] {
                let v = run(&items, vec![verdict(&it.id, cat, "safe", 0.95)]).pop().unwrap();
                assert_eq!(v.safety, "confirm", "{} must not be pre-selected", it.id);
                assert_eq!(v.ai_safety, "safe");
                assert!(v.suggested, "{} ({cat}) should carry the AI's suggestion", it.id);
            }
        }
        // an item that IS pre-selected needs no suggestion flag
        let v = run(&items, vec![verdict(&items[4].id, "cache", "safe", 0.95)]).pop().unwrap();
        assert_eq!((v.safety.as_str(), v.suggested), ("safe", false));
        // a hesitant model suggests nothing
        let v = run(&items, vec![verdict(&items[0].id, "cache", "safe", 0.4)]).pop().unwrap();
        assert_eq!((v.safety.as_str(), v.suggested), ("confirm", false));
        // A strict pre-selection threshold (1.0) must not silence suggestions:
        // a real cache the model is 88% sure about is held back AND suggested.
        let v = apply(&items, vec![verdict(&items[4].id, "cache", "safe", 0.88)], 1.0, Path::new(HOME)).pop().unwrap();
        assert_eq!((v.safety.as_str(), v.suggested), ("confirm", true));
        // …and the strictest threshold still pre-selects nothing below it
        let v = apply(&items, vec![verdict(&items[4].id, "cache", "safe", 0.99)], 1.0, Path::new(HOME)).pop().unwrap();
        assert_eq!(v.safety, "confirm");
        // the model said review/keep itself → nothing to suggest
        for s in ["confirm", "keep", "nonsense"] {
            let v = run(&items, vec![verdict(&items[0].id, "cache", s, 0.99)]).pop().unwrap();
            assert!(!v.suggested, "{s}");
            assert_ne!(v.safety, "safe");
        }
        // protected things are kept: no suggestion can make them selectable
        for (i, cat) in [(5, "cache"), (4, "config")] {
            let v = run(&items, vec![verdict(&items[i].id, cat, "safe", 1.0)]).pop().unwrap();
            assert_eq!((v.safety.as_str(), v.suggested), ("keep", false), "{}", items[i].id);
            assert_eq!(v.ai_safety, "safe", "what the model said is still recorded");
        }
        // across the whole batch: suggested ⇒ not safe, always
        let all: Vec<Verdict> = items.iter().map(|it| verdict(&it.id, "cache", "safe", 1.0)).collect();
        for v in run(&items, all) {
            assert!(!(v.suggested && v.safety != "confirm"), "{v:?}");
        }
    }

    #[test]
    fn build_output_of_a_project_in_use_is_suggested_at_most() {
        let mut live = item("/Volumes/Dev/devdisk/src-tauri/target", "project_artifact", Some("Cargo.toml"));
        live.active = true;
        let stale = item("/Volumes/Dev/old/target", "project_artifact", Some("Cargo.toml"));
        let items = [live, stale];
        let v = run(&items, vec![verdict(&items[0].id, "rebuildable", "safe", 1.0)]).pop().unwrap();
        assert_eq!(v.safety, "confirm", "a project being worked on is never pre-selected");
        assert!(v.suggested);
        assert_eq!(safety_of(&items, verdict(&items[1].id, "rebuildable", "safe", 1.0)), "safe");
    }

    #[test]
    fn invented_paths_are_dropped_and_duplicates_resolve_cautiously() {
        let items = [item("/Users/alice/Library/Caches/com.example", "app_cache", None)];
        let id = items[0].id.clone();
        let out = run(
            &items,
            vec![
                verdict("/Users/alice/Documents", "cache", "safe", 1.0),          // never sent
                verdict("/Users/alice/Library/Caches/com.example/", "cache", "safe", 1.0), // altered id
                verdict("~/Library/Caches/com.example", "cache", "safe", 1.0),   // altered id
                verdict(&id, "cache", "safe", 0.95),
                verdict(&id, "cache", "keep", 0.95),
                verdict(&id, "cache", "safe", 0.95),
            ],
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, id);
        assert_eq!(out[0].safety, "keep", "conflicting answers must resolve to the cautious one");
    }

    #[test]
    fn the_model_can_always_be_more_cautious_and_sizes_are_ours() {
        let items = [item("/Users/alice/Library/Caches/com.example", "app_cache", None)];
        let id = &items[0].id;
        assert_eq!(safety_of(&items, verdict(id, "cache", "confirm", 0.99)), "confirm");
        assert_eq!(safety_of(&items, verdict(id, "cache", "keep", 0.99)), "keep");
        let out = run(&items, vec![verdict(id, "cache", "safe", 0.99)]);
        assert_eq!(out[0].reclaim, 1_000, "reclaim must be the measured size, not the model's number");
        assert_eq!(out[0].reason, "model says so", "an untouched verdict keeps its reason");
        let out = run(&items, vec![verdict(id, "risky", "safe", 0.99)]);
        assert!(out[0].reason.contains("DevDisk safety policy"));
    }

    #[test]
    fn a_broken_threshold_cannot_disable_the_confidence_rule() {
        let items = [item("/Users/alice/Library/Caches/com.example", "app_cache", None)];
        let id = &items[0].id;
        for t in [0.0, -5.0, f32::NAN, f32::NEG_INFINITY] {
            let out = apply(&items, vec![verdict(id, "cache", "safe", 0.3)], t, Path::new(HOME));
            assert_eq!(out[0].safety, "confirm", "threshold {t}");
        }
    }
}

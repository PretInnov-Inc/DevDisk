/// Shared AI plumbing: flattens the §3.4 inventory into compact, token-efficient
/// items for the LLM, and leniently parses verdict JSON from any provider.

use crate::types::{Inventory, Verdict};
use serde::Serialize;

// ── Compact inventory representation for LLM (token-efficient) ───────────────

/// Flat item sent to the LLM — only the fields it actually needs.
#[derive(Serialize, Clone)]
pub struct LLMItem {
    pub id: String,
    #[serde(rename = "type")]
    pub item_type: &'static str,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
    /// The owning project was worked on recently (project artifacts only).
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub active: bool,
}

// ── Lenient verdict extraction ────────────────────────────────────────────────

/// Extract verdicts from whatever JSON shape the model produced:
///   - bare array:                    [ {...}, {...} ]
///   - wrapped:                       { "verdicts": [...] }
///   - any object with an array prop: { "items": [...] }
///   - single verdict object:         { "id": ..., "safety": ... }
/// Individual items are parsed field-by-field with safe defaults, so one
/// malformed item (float reclaim, missing regen, …) never discards the batch.
pub fn lenient_verdicts(v: &serde_json::Value) -> Vec<Verdict> {
    // An array qualifies only if its elements look like verdicts (have "id") —
    // models often emit sibling arrays of prose notes that must be ignored.
    let is_verdict_arr =
        |a: &Vec<serde_json::Value>| a.iter().any(|e| e.get("id").is_some());

    let arr: Vec<serde_json::Value> = if let Some(a) = v.as_array() {
        a.clone()
    } else if let Some(a) = v.get("verdicts").and_then(|x| x.as_array()) {
        a.clone()
    } else if let Some(obj) = v.as_object() {
        // Known wrapper keys first, then any array whose items carry an "id".
        ["items", "results", "data"]
            .iter()
            .find_map(|k| obj.get(*k).and_then(|x| x.as_array()).filter(|a| is_verdict_arr(a)).cloned())
            .or_else(|| obj.values().find_map(|x| x.as_array().filter(|a| is_verdict_arr(a)).cloned()))
            // single verdict object emitted without an array wrapper
            .unwrap_or_else(|| if v.get("id").is_some() { vec![v.clone()] } else { vec![] })
    } else {
        vec![]
    };

    arr.iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(|x| x.as_str())?.to_string();
            let s = |key: &str, default: &str| {
                item.get(key).and_then(|x| x.as_str()).unwrap_or(default).to_string()
            };
            let safety = match s("safety", "confirm").as_str() {
                "safe" => "safe", "keep" => "keep", _ => "confirm",
            }.to_string();
            Some(Verdict {
                id,
                category: s("category", "unknown"),
                safety,
                reclaim: item.get("reclaim").and_then(|x| x.as_f64()).unwrap_or(0.0).max(0.0) as u64,
                regen: s("regen", "n/a"),
                reason: s("reason", ""),
                confidence: item.get("confidence").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                // filled in by ai::policy
                ai_safety: String::new(),
                suggested: false,
            })
        })
        .collect()
}

// ── Inventory flattening ──────────────────────────────────────────────────────

pub fn flatten_inventory(inventory: &Inventory) -> Vec<LLMItem> {
    let mut items: Vec<LLMItem> = Vec::new();

    for t in &inventory.toolchains {
        items.push(LLMItem {
            id: t.root.clone(),
            item_type: "toolchain",
            size: t.size,
            tool: Some(t.tool.clone()),
            app: None,
            marker: t.marker.clone(),
            last_used: t.last_used.clone(),
            active: false,
        });
    }

    for c in &inventory.app_caches {
        items.push(LLMItem {
            id: c.root.clone(),
            item_type: "app_cache",
            size: c.size,
            tool: None,
            app: Some(c.name.clone()),
            // Flag expensive redownloads so the LLM doesn't treat them as free-to-delete
            marker: c.redownload_cost.as_ref().map(|_| "expensive-redownload".to_string()),
            last_used: c.last_used.clone(),
            active: false,
        });
    }

    for o in &inventory.orphans {
        items.push(LLMItem {
            id: o.path.clone(),
            item_type: "orphan",
            size: o.size,
            tool: None,
            app: None,
            marker: Some(if o.owner_app_present { "owner-app-installed" } else { "owner-app-uninstalled" }.to_string()),
            last_used: o.last_modified.clone(),
            active: false,
        });
    }

    for p in &inventory.project_artifacts {
        items.push(LLMItem {
            id: p.path.clone(),
            item_type: "project_artifact",
            size: p.size,
            tool: None,
            app: None,
            marker: p.marker.clone(),
            last_used: p.last_modified.clone(),
            active: p.active,
        });
    }

    // Only unknown items > 50 MB — skip tiny unknowns to save tokens
    for u in &inventory.unknown {
        if u.size >= 50_000_000 {
            items.push(LLMItem {
                id: u.path.clone(),
                item_type: "unknown",
                size: u.size,
                tool: None,
                app: None,
                marker: None,
                last_used: u.last_modified.clone(),
                active: false,
            });
        }
    }

    items
}

#[cfg(test)]
mod tests {
    use super::lenient_verdicts;

    #[test]
    fn parses_bare_array() {
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"id":"/a","category":"cache","safety":"safe","reclaim":100,"regen":"auto","reason":"r","confidence":0.9}]"#,
        ).unwrap();
        assert_eq!(lenient_verdicts(&v).len(), 1);
    }

    #[test]
    fn parses_wrapped_object_with_float_reclaim_and_missing_fields() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"verdicts":[{"id":"/a","safety":"safe","reclaim":1.9e9},{"id":"/b"}]}"#,
        ).unwrap();
        let out = lenient_verdicts(&v);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].reclaim, 1_900_000_000);
        assert_eq!(out[1].safety, "confirm");
        assert_eq!(out[1].category, "unknown");
    }

    /// Regression: real small-model output — verdicts under "items" with sibling
    /// prose arrays/objects, boolean "regen", alphabetical key ordering.
    #[test]
    fn parses_real_qwen_response_shape() {
        let v: serde_json::Value = serde_json::from_str(r#"{
            "version": "0.1",
            "classification_rationale_notes": ["prose 1", "prose 2"],
            "items": [
                {"id":"~/Library/Application Support/EaseUS","category":"config","safety":"confirm",
                 "reclaim":1870000000,"regen":true,"reason":"r","confidence":0.92},
                {"id":"~/.npm","category":"cache","safety":"safe","reclaim":5e8,"regen":true,"confidence":0.89}
            ],
            "metadata": {"total_items": 2}
        }"#).unwrap();
        let out = lenient_verdicts(&v);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].safety, "confirm");
        assert_eq!(out[0].regen, "n/a"); // boolean regen → safe default
        assert_eq!(out[1].reclaim, 500_000_000);
    }

    #[test]
    fn parses_single_object_and_alien_wrapper() {
        let single: serde_json::Value =
            serde_json::from_str(r#"{"id":"/a","safety":"keep"}"#).unwrap();
        assert_eq!(lenient_verdicts(&single).len(), 1);
        let alien: serde_json::Value =
            serde_json::from_str(r#"{"results":[{"id":"/a"}]}"#).unwrap();
        assert_eq!(lenient_verdicts(&alien).len(), 1);
    }
}

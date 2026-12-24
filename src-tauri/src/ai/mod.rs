/// Optional AI advice, always through LiteLLM (see `litellm`). The model
/// advises; `policy` decides what may be pre-selected, and nothing here can
/// remove anything.

pub mod assistant;
pub mod items;
pub mod litellm;
pub mod policy;
pub mod prompts;

use crate::types::{Inventory, Verdict};
use anyhow::Result;

pub async fn categorize(inventory: &Inventory) -> Result<Vec<Verdict>> {
    let cfg = crate::settings::load();

    let flat = items::flatten_inventory(inventory);
    if flat.is_empty() {
        return Ok(vec![]);
    }

    let payload = serde_json::to_string(&flat)?;
    let threshold = cfg.confidence_threshold;
    let raw = tokio::task::spawn_blocking(move || litellm::classify(&cfg, &payload))
        .await
        .map_err(|e| anyhow::anyhow!("AI task join error: {e}"))??;

    // The model advises; DevDisk's own policy decides what may be pre-selected.
    let home = crate::actions::guard::canonical_home()
        .ok_or_else(|| anyhow::anyhow!("cannot determine the home folder"))?;
    Ok(policy::apply(&flat, raw, threshold, &home))
}

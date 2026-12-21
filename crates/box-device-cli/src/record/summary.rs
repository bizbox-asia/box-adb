//! Replay summary counters and formatting.

use serde_json::{Value, json};

use crate::record::active::round2;

#[derive(Debug, Default)]
pub struct ReplaySummary {
    pub total: usize,
    pub executed: usize,
    pub ok: usize,
    pub failed: usize,
    pub skipped: usize,
    pub semantic_hits: usize,
    pub semantic_fallbacks: usize,
    pub elapsed_ms: f64,
}

impl ReplaySummary {
    pub fn human(&self) -> String {
        format!(
            "replay: {}/{} ok, {} failed, {} skipped, {} semantic hit(s), {} coordinate fallback(s), {:.0} ms",
            self.ok,
            self.executed,
            self.failed,
            self.skipped,
            self.semantic_hits,
            self.semantic_fallbacks,
            self.elapsed_ms
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "total": self.total,
            "executed": self.executed,
            "ok": self.ok,
            "failed": self.failed,
            "skipped": self.skipped,
            "semantic_hits": self.semantic_hits,
            "semantic_fallbacks": self.semantic_fallbacks,
            "elapsed_ms": round2(self.elapsed_ms),
        })
    }
}

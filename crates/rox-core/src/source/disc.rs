//! A scanned disc as input to classification.

use crate::classify::TitleFacts;
use crate::makemkv::DiscScan;

/// The facts classification needs, for every title with a known length.
pub fn title_facts(scan: &DiscScan) -> Vec<TitleFacts> {
    scan.titles
        .iter()
        .filter_map(|title| {
            Some(TitleFacts {
                id: title.id,
                duration_secs: title.duration_secs?,
                size_bytes: title.size_bytes,
                segments_map: title.segments_map.clone(),
                order: title.original_title_id.unwrap_or(title.id),
            })
        })
        .collect()
}

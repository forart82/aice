use std::collections::BTreeMap;

use crate::error_log::TelemetryErrorEvent;
use crate::error_norm::{compare_semver, parse_semver};
use crate::patterns::RawProblemEvent;
use crate::problems_types::SessionAnomaly;
use crate::record::TelemetryEvent;
use crate::routing::RoutingEvent;

#[derive(Debug, Clone, Default)]
pub(crate) struct VersionTimeline {
    rollouts: Vec<(u64, String)>,
    first_seen_by_ver: BTreeMap<String, u64>,
}

fn clean_semver_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if parse_semver(trimmed).is_some() {
        Some(trimmed.to_string())
    } else {
        None
    }
}

impl VersionTimeline {
    pub(crate) fn build(gains: &[TelemetryEvent], errors: &[TelemetryErrorEvent]) -> Self {
        let mut first_seen: BTreeMap<String, u64> = BTreeMap::new();
        for ev in gains {
            if ev.timestamp_ms == 0 {
                continue;
            }
            if let Some(v) = ev.aice_version.as_deref().and_then(clean_semver_str) {
                first_seen
                    .entry(v)
                    .and_modify(|ts| *ts = (*ts).min(ev.timestamp_ms))
                    .or_insert(ev.timestamp_ms);
            }
        }
        // Supplement with errors.jsonl versions only when absent from gains.jsonl.
        let mut err_seen: BTreeMap<String, u64> = BTreeMap::new();
        for err in errors {
            if err.timestamp_ms == 0 {
                continue;
            }
            if let Some(v) = err.aice_version.as_deref().and_then(clean_semver_str) {
                err_seen
                    .entry(v)
                    .and_modify(|ts| *ts = (*ts).min(err.timestamp_ms))
                    .or_insert(err.timestamp_ms);
            }
        }
        for (v, ts) in err_seen {
            first_seen.entry(v).or_insert(ts);
        }

        let mut pairs: Vec<(u64, String)> = first_seen
            .iter()
            .map(|(v, ts)| (*ts, v.clone()))
            .collect();
        pairs.sort_by(|a, b| {
            a.0.cmp(&b.0).then_with(|| {
                compare_semver(&a.1, &b.1)
                    .unwrap_or_else(|| a.1.cmp(&b.1))
            })
        });

        // Deduplicate identical start timestamps keeping the highest semver at that timestamp.
        let mut rollouts: Vec<(u64, String)> = Vec::with_capacity(pairs.len());
        for (ts, ver) in pairs {
            if let Some(last) = rollouts.last_mut()
                && last.0 == ts
            {
                last.1 = ver;
                continue;
            }
            rollouts.push((ts, ver));
        }

        Self {
            rollouts,
            first_seen_by_ver: first_seen,
        }
    }

    pub(crate) fn infer_version(&self, ts_ms: u64) -> Option<String> {
        if ts_ms == 0 || self.rollouts.is_empty() {
            return None;
        }
        let idx = self.rollouts.partition_point(|(t, _)| *t <= ts_ms);
        if idx == 0 {
            None
        } else {
            Some(self.rollouts[idx - 1].1.clone())
        }
    }

    pub(crate) fn first_seen_at_or_above(&self, target_ver: &str) -> Option<u64> {
        let target = target_ver.trim().trim_start_matches(['v', 'V']);
        let mut min_ts: Option<u64> = None;
        for (ver, &ts) in &self.first_seen_by_ver {
            if matches!(
                compare_semver(ver, target),
                Some(std::cmp::Ordering::Equal | std::cmp::Ordering::Greater)
            ) {
                min_ts = Some(min_ts.map_or(ts, |m| m.min(ts)));
            }
        }
        min_ts
    }

    pub(crate) fn apply_to_problem_events(&self, events: &mut [RawProblemEvent]) {
        if self.rollouts.is_empty() {
            return;
        }
        for ev in events {
            if ev.occurrence.aice_version.is_none() && ev.occurrence.timestamp_ms > 0 {
                ev.occurrence.aice_version = self.infer_version(ev.occurrence.timestamp_ms);
            }
        }
    }

    pub(crate) fn apply_to_routing_versions(
        &self,
        routing: &[RoutingEvent],
        versions: &[Option<String>],
    ) -> Vec<Option<String>> {
        routing
            .iter()
            .enumerate()
            .map(|(idx, r)| {
                versions
                    .get(idx)
                    .and_then(|v| v.clone())
                    .or_else(|| self.infer_version(r.timestamp_ms))
            })
            .collect()
    }

    pub(crate) fn apply_to_anomalies(&self, anomalies: &mut [SessionAnomaly]) {
        if self.rollouts.is_empty() {
            return;
        }
        for a in anomalies {
            if a.aice_version.is_none() && a.timestamp_ms > 0 {
                a.aice_version = self.infer_version(a.timestamp_ms);
            }
        }
    }
}

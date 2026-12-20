use std::collections::BTreeMap;
use std::path::PathBuf;

use aice_governance::escape_json_str;
use aice_telemetry::{
    GainQuery, build_gain_report, classify_friction_cause, is_benign_non_error_message,
    load_routing_events, load_telemetry_errors, load_telemetry_events,
};

pub use crate::backend_store::{ProblemRecord, ProblemStateEntry, now_epoch_ms};
use crate::backend_store::{DirSignature, fnv1a_hex, load_state_file, write_state_file};

#[derive(Debug, Clone)]
pub struct ProblemFilter {
    pub project: Option<String>,
    pub status: Option<String>,
    pub kind: Option<String>,
    pub regressed: Option<bool>,
    pub repeating: Option<bool>,
    pub surface: Option<String>,
    pub operation: Option<String>,
    pub agent: Option<String>,
    pub window: Option<String>,
    pub q: Option<String>,
    pub hide_ephemeral: bool,
    pub sort: String,
}

#[derive(Debug, Clone)]
pub struct PatchInput {
    pub status: String,
    pub resolution_note: Option<String>,
    pub fixed_in_version: Option<String>,
    pub fixed_commit: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ManualInput {
    pub title: String,
    pub project_root: String,
    pub category: String,
    pub description: String,
    pub file_path: String,
    pub operation: String,
    pub surface: String,
}

#[derive(Debug, Clone, Default)]
pub struct CacheSnapshot {
    pub sig: DirSignature,
    pub problems: Vec<ProblemRecord>,
    pub state_entries: BTreeMap<String, ProblemStateEntry>,
    pub manual_entries: Vec<ProblemRecord>,
    pub total_errors: usize,
    pub total_gains: usize,
    pub total_routing: usize,
}

pub struct MonitorCache {
    pub telemetry_dir: PathBuf,
    pub transcripts_dir: Option<PathBuf>,
    pub snapshot: CacheSnapshot,
    pub loaded: bool,
}

impl MonitorCache {
    pub fn new(telemetry_dir: PathBuf, transcripts_dir: Option<PathBuf>) -> Self {
        Self {
            telemetry_dir,
            transcripts_dir,
            snapshot: CacheSnapshot::default(),
            loaded: false,
        }
    }

    pub fn refresh_if_stale(&mut self) {
        let sig = DirSignature::sample(&self.telemetry_dir);
        if self.loaded && sig == self.snapshot.sig {
            return;
        }
        let (state_entries, manual_entries) =
            load_state_file(&self.telemetry_dir.join("problems_state.json"));
        let gains_path = self.telemetry_dir.join("gains.jsonl");
        let errors = load_telemetry_errors(None, Some(&gains_path));
        let gains = load_telemetry_events(&gains_path, false);
        let routing = load_routing_events(&self.telemetry_dir.join("routing.jsonl"), false);

        let mut grouped: BTreeMap<String, ProblemRecord> = BTreeMap::new();
        for ev in &errors {
            if is_benign_non_error_message(&ev.error_message) {
                continue;
            }
            let cause = classify_friction_cause(&ev.error_message);
            let id = format!("err-{}", fnv1a_hex(&format!("{cause}:{}", ev.operation)));
            let entry = grouped.entry(id.clone()).or_insert_with(|| ProblemRecord {
                id,
                kind: "error".to_string(),
                status: "open".to_string(),
                regressed: false,
                regression_count: 0,
                title: format!("{cause} ({})", ev.operation),
                category: cause.to_string(),
                description: ev.error_message.chars().take(240).collect(),
                occurrences: 0,
                wasted_tokens: 0,
                first_seen_ms: ev.timestamp_ms,
                last_seen_ms: ev.timestamp_ms,
                projects: Vec::new(),
                files: Vec::new(),
                surfaces: Vec::new(),
                operations: Vec::new(),
                agents: Vec::new(),
                sample_message: ev.error_message.chars().take(500).collect(),
                resolution_note: String::new(),
                fixed_in_version: String::new(),
                fixed_commit: String::new(),
            });
            entry.occurrences += 1;
            entry.wasted_tokens += ev.wasted_input_tokens.unwrap_or(0) as u64;
            if ev.timestamp_ms > 0
                && (entry.first_seen_ms == 0 || ev.timestamp_ms < entry.first_seen_ms)
            {
                entry.first_seen_ms = ev.timestamp_ms;
            }
            if ev.timestamp_ms > entry.last_seen_ms {
                entry.last_seen_ms = ev.timestamp_ms;
            }
            push_unique(&mut entry.projects, &ev.project_root);
            push_unique(&mut entry.files, &ev.file_path);
            push_unique(&mut entry.surfaces, &ev.surface);
            push_unique(&mut entry.operations, &ev.operation);
            push_unique(&mut entry.agents, &ev.agent);
        }

        let mut problems: Vec<ProblemRecord> = grouped.into_values().collect();
        problems.extend(manual_entries.iter().cloned());
        for p in &mut problems {
            if let Some(st) = state_entries.get(&p.id) {
                p.resolution_note = st.resolution_note.clone();
                p.fixed_in_version = st.fixed_in_version.clone();
                p.fixed_commit = st.fixed_commit.clone();
                if st.status == "solved"
                    && p.last_seen_ms > st.solved_at_ms
                    && st.solved_at_ms > 0
                    && p.kind != "manual"
                {
                    p.status = "open".to_string();
                    p.regressed = true;
                    p.regression_count = 1;
                } else {
                    p.status = st.status.clone();
                }
            }
        }

        self.snapshot = CacheSnapshot {
            sig,
            problems,
            state_entries,
            manual_entries,
            total_errors: errors.len(),
            total_gains: gains.len(),
            total_routing: routing.len(),
        };
        self.loaded = true;
    }

    pub fn patch_state(
        &mut self,
        id: &str,
        patch: PatchInput,
    ) -> Result<Option<ProblemRecord>, String> {
        self.refresh_if_stale();
        if !self.snapshot.problems.iter().any(|p| p.id == id) {
            return Ok(None);
        }
        let now_ms = now_epoch_ms();
        let entry = self
            .snapshot
            .state_entries
            .entry(id.to_string())
            .or_insert_with(|| ProblemStateEntry {
                status: "open".to_string(),
                solved_at_ms: 0,
                resolution_note: String::new(),
                fixed_in_version: String::new(),
                fixed_commit: String::new(),
            });
        entry.status = patch.status.clone();
        entry.solved_at_ms = if patch.status == "solved" { now_ms } else { 0 };
        if let Some(note) = patch.resolution_note {
            entry.resolution_note = note;
        }
        if let Some(ver) = patch.fixed_in_version {
            entry.fixed_in_version = ver;
        }
        if let Some(commit) = patch.fixed_commit {
            entry.fixed_commit = commit;
        }
        write_state_file(
            &self.telemetry_dir.join("problems_state.json"),
            &self.snapshot.state_entries,
            &self.snapshot.manual_entries,
        )?;
        self.loaded = false;
        self.refresh_if_stale();
        Ok(self.snapshot.problems.iter().find(|p| p.id == id).cloned())
    }

    pub fn create_manual(&mut self, input: ManualInput) -> Result<ProblemRecord, String> {
        self.refresh_if_stale();
        let now_ms = now_epoch_ms();
        let id = format!("manual-{now_ms}-{}", fnv1a_hex(&input.title));
        let rec = ProblemRecord {
            id: id.clone(),
            kind: "manual".to_string(),
            status: "open".to_string(),
            regressed: false,
            regression_count: 0,
            title: input.title,
            category: input.category,
            description: input.description,
            occurrences: 1,
            wasted_tokens: 0,
            first_seen_ms: now_ms,
            last_seen_ms: now_ms,
            projects: non_empty_vec(input.project_root),
            files: non_empty_vec(input.file_path),
            surfaces: non_empty_vec(input.surface),
            operations: non_empty_vec(input.operation),
            agents: vec!["user".to_string()],
            sample_message: String::new(),
            resolution_note: String::new(),
            fixed_in_version: String::new(),
            fixed_commit: String::new(),
        };
        self.snapshot.manual_entries.push(rec.clone());
        write_state_file(
            &self.telemetry_dir.join("problems_state.json"),
            &self.snapshot.state_entries,
            &self.snapshot.manual_entries,
        )?;
        self.loaded = false;
        self.refresh_if_stale();
        Ok(self
            .snapshot
            .problems
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .unwrap_or(rec))
    }

    pub fn projects_summary_json(&self) -> String {
        let report = build_gain_report(&GainQuery {
            telemetry_path: Some(self.telemetry_dir.join("gains.jsonl")),
            ..GainQuery::default()
        });
        let mut out = String::from("{\"ok\":true,\"projects\":[");
        for (i, proj) in report.projects.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let open_cnt = self
                .snapshot
                .problems
                .iter()
                .filter(|p| {
                    p.status == "open" && p.projects.iter().any(|r| r == &proj.project_root)
                })
                .count();
            out.push_str("{\"projectRoot\":");
            escape_json_str(&proj.project_root, &mut out);
            out.push_str(",\"projectName\":");
            escape_json_str(&proj.project_name, &mut out);
            out.push_str(&format!(
                ",\"operations\":{},\"savedTokens\":{},\"openProblems\":{}}}",
                proj.calls, proj.saved_cl100k, open_cnt
            ));
        }
        out.push_str("]}");
        out
    }
}

fn push_unique(vec: &mut Vec<String>, val: &str) {
    if !val.is_empty() && !vec.iter().any(|x| x == val) {
        vec.push(val.to_string());
    }
}

fn non_empty_vec(val: String) -> Vec<String> {
    if val.is_empty() { vec![] } else { vec![val] }
}

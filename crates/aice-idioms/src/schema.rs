use std::collections::BTreeMap;
use std::path::Path;

use crate::fnv1a64;
use crate::schema_parse::{
    parse_idioms_json_detailed, parse_idioms_json_impl, parse_legacy_config_idioms_detailed,
    parse_legacy_config_idioms_impl,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IdiomTier {
    Pinned,
    #[default]
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdiomKind {
    Block,
    Stmt,
    Expr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdiomParam {
    pub name: String,
    pub ty: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectIdiomDefinition {
    pub name: String,
    pub kind: IdiomKind,
    pub params: Vec<IdiomParam>,
    pub template: String,
    pub native_template: String,
    pub tier: IdiomTier,
    pub languages: Vec<String>,
    pub description: Option<String>,
    pub occurrences: usize,
    pub tokens_per_occurrence_saved: usize,
    pub net_token_savings: isize,
    pub content_hash: u64,
}

impl ProjectIdiomDefinition {
    pub fn compute_hash(name: &str, params: &[IdiomParam], template: &str, native_template: &str) -> u64 {
        let mut buf = String::with_capacity(name.len() + template.len() + native_template.len() + 32);
        buf.push_str(name);
        buf.push('\0');
        for p in params {
            buf.push_str(&p.name);
            buf.push(',');
        }
        buf.push('\0');
        buf.push_str(template);
        buf.push('\0');
        buf.push_str(native_template);
        fnv1a64(buf.as_bytes())
    }

    pub fn matches_lang(&self, lang: Option<&str>) -> bool {
        if self.languages.is_empty() {
            return true;
        }
        let Some(l) = lang else { return true };
        let low = l.to_ascii_lowercase();
        self.languages.iter().any(|x| x == &low)
    }

    pub fn signature(&self) -> String {
        let ps: Vec<&str> = self.params.iter().map(|p| p.name.as_str()).collect();
        format!("{}({})", self.name, ps.join(", "))
    }

    pub fn compact_legend_entry(&self) -> String {
        let compact_body = self
            .template
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        format!("{} = {}", self.signature(), compact_body)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdiomSet {
    pub enabled: bool,
    pub idioms: Vec<ProjectIdiomDefinition>,
}

impl IdiomSet {
    pub fn pinned(&self) -> Vec<&ProjectIdiomDefinition> {
        self.idioms.iter().filter(|d| d.tier == IdiomTier::Pinned).collect()
    }

    pub fn get(&self, name: &str) -> Option<&ProjectIdiomDefinition> {
        let norm = normalize_idiom_name(name);
        self.idioms.iter().find(|d| d.name == norm)
    }
}

pub fn normalize_idiom_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let head = trimmed.split('(').next().unwrap_or(trimmed).trim();
    if head.starts_with('$') { head.to_string() } else { format!("${head}") }
}

pub fn infer_params_from_template(template: &str) -> Vec<IdiomParam> {
    let bytes = template.as_bytes();
    let mut max_idx: Option<usize> = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() { j += 1; }
            if !bytes.get(j).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                && let Ok(n) = template[i + 1..j].parse::<usize>()
            {
                max_idx = Some(max_idx.map_or(n, |m| m.max(n)));
            }
            i = j;
            continue;
        }
        i += 1;
    }
    if let Some(m) = max_idx {
        return (0..=m).map(|idx| IdiomParam { name: format!("${idx}"), ty: None }).collect();
    }
    let mut named: Vec<String> = Vec::new();
    let mut k = 0;
    while k < bytes.len() {
        if bytes[k] == b'{' && bytes.get(k + 1) != Some(&b'{')
            && let Some(rel_end) = template[k + 1..].find('}')
        {
            let cand = &template[k + 1..k + 1 + rel_end];
            if !cand.is_empty()
                && cand.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && cand.as_bytes()[0].is_ascii_alphabetic()
                && !named.iter().any(|x| x == cand)
            {
                named.push(cand.to_string());
            }
            k += rel_end + 2;
            continue;
        }
        k += 1;
    }
    named.into_iter().map(|name| IdiomParam { name, ty: None }).collect()
}

pub fn parse_idioms_json(raw: &str) -> Result<IdiomSet, String> {
    parse_idioms_json_impl(raw)
}

pub fn parse_legacy_config_idioms(raw: &str) -> Result<IdiomSet, String> {
    parse_legacy_config_idioms_impl(raw)
}

pub fn merge_idiom_sets(base: IdiomSet, overlay: IdiomSet) -> IdiomSet {
    let mut by_name: BTreeMap<String, ProjectIdiomDefinition> = BTreeMap::new();
    for d in base.idioms { by_name.insert(d.name.clone(), d); }
    for d in overlay.idioms { by_name.insert(d.name.clone(), d); }
    let idioms: Vec<_> = by_name.into_values().collect();
    let enabled = overlay.enabled || (base.enabled && !idioms.is_empty());
    IdiomSet { enabled, idioms }
}

pub fn load_project_idioms(project_root: &Path) -> Result<IdiomSet, String> {
    let cfg_path = project_root.join("aice.config.json");
    let (base, base_explicit) = if cfg_path.is_file() {
        let raw = std::fs::read_to_string(&cfg_path).map_err(|e| format!("read {}: {e}", cfg_path.display()))?;
        parse_legacy_config_idioms_detailed(&raw)?
    } else {
        (IdiomSet::default(), None)
    };
    let idioms_path = project_root.join(".aice-idioms.json");
    if idioms_path.is_file() {
        let raw = std::fs::read_to_string(&idioms_path).map_err(|e| format!("read {}: {e}", idioms_path.display()))?;
        let (overlay, overlay_explicit) = parse_idioms_json_detailed(&raw)?;
        let mut merged = merge_idiom_sets(base, overlay);
        merged.enabled = match (overlay_explicit, base_explicit) {
            (Some(b), _) => b,
            (None, Some(b)) => b,
            (None, None) => !merged.idioms.is_empty(),
        };
        Ok(merged)
    } else {
        Ok(base)
    }
}

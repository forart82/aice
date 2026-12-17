use std::collections::BTreeMap;

use crate::json_mini::{JsonVal, parse_jsonc};
use crate::schema::{
    IdiomKind, IdiomParam, IdiomSet, IdiomTier, ProjectIdiomDefinition, infer_params_from_template,
    normalize_idiom_name,
};

fn parse_sig_key(key: &str) -> (String, Option<Vec<IdiomParam>>) {
    let trimmed = key.trim();
    if let Some((head, rest)) = trimmed.split_once('(')
        && let Some(inner) = rest.trim_end().strip_suffix(')')
    {
        let params: Vec<IdiomParam> = inner
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| IdiomParam { name: s.to_string(), ty: None })
            .collect();
        return (normalize_idiom_name(head), Some(params));
    }
    (normalize_idiom_name(trimmed), None)
}

fn parse_entry(key: &str, val: &JsonVal) -> Option<ProjectIdiomDefinition> {
    let (key_name, sig_params) = parse_sig_key(key);
    match val {
        JsonVal::Str(tpl) => {
            if tpl.trim().is_empty() { return None; }
            let params = sig_params.unwrap_or_else(|| infer_params_from_template(tpl));
            let kind = if tpl.contains('\n') { IdiomKind::Block } else { IdiomKind::Stmt };
            let content_hash = ProjectIdiomDefinition::compute_hash(&key_name, &params, tpl, tpl);
            Some(ProjectIdiomDefinition {
                name: key_name,
                kind,
                params,
                template: tpl.clone(),
                native_template: tpl.clone(),
                tier: IdiomTier::Local,
                languages: Vec::new(),
                description: None,
                occurrences: 0,
                tokens_per_occurrence_saved: 0,
                net_token_savings: 0,
                content_hash,
            })
        }
        JsonVal::Obj(map) => parse_object_entry(&key_name, sig_params, map),
        _ => None,
    }
}

fn parse_object_entry(
    key_name: &str,
    sig_params: Option<Vec<IdiomParam>>,
    map: &BTreeMap<String, JsonVal>,
) -> Option<ProjectIdiomDefinition> {
    let name = map
        .get("name")
        .and_then(JsonVal::as_str)
        .map(normalize_idiom_name)
        .unwrap_or_else(|| key_name.to_string());
    let template = map
        .get("templateAice")
        .or_else(|| map.get("template"))
        .or_else(|| map.get("body"))
        .and_then(JsonVal::as_str)?
        .to_string();
    if template.trim().is_empty() { return None; }
    let native_template = map
        .get("nativeTemplate")
        .or_else(|| map.get("templateNative"))
        .and_then(JsonVal::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| template.clone());
    let params = parse_params_field(map.get("params"))
        .or(sig_params)
        .unwrap_or_else(|| infer_params_from_template(&template));
    let kind = match map.get("kind").and_then(JsonVal::as_str) {
        Some("block") => IdiomKind::Block,
        Some("expr") => IdiomKind::Expr,
        Some("stmt") => IdiomKind::Stmt,
        _ if template.contains('\n') => IdiomKind::Block,
        _ => IdiomKind::Stmt,
    };
    let tier = match map.get("tier").and_then(JsonVal::as_str) {
        Some("pinned" | "A" | "tierA" | "tier-a") => IdiomTier::Pinned,
        _ => IdiomTier::Local,
    };
    let languages = parse_languages(map);
    let description = map
        .get("description")
        .or_else(|| map.get("summary"))
        .and_then(JsonVal::as_str)
        .map(ToString::to_string);
    let occurrences = map.get("occurrences").and_then(JsonVal::as_usize).unwrap_or(0);
    let tokens_per_occurrence_saved = map.get("tokensPerOccurrenceSaved").and_then(JsonVal::as_usize).unwrap_or(0);
    let net_token_savings = map.get("netTokenSavings").and_then(JsonVal::as_isize).unwrap_or(0);
    let content_hash = ProjectIdiomDefinition::compute_hash(&name, &params, &template, &native_template);
    Some(ProjectIdiomDefinition {
        name, kind, params, template, native_template, tier, languages,
        description, occurrences, tokens_per_occurrence_saved, net_token_savings, content_hash,
    })
}

fn parse_params_field(v: Option<&JsonVal>) -> Option<Vec<IdiomParam>> {
    let arr = v?.as_arr()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(s) = item.as_str() {
            out.push(IdiomParam { name: s.trim().to_string(), ty: None });
        } else if let Some(obj) = item.as_obj()
            && let Some(nm) = obj.get("name").and_then(JsonVal::as_str)
        {
            let ty = obj.get("type").and_then(JsonVal::as_str).map(ToString::to_string);
            out.push(IdiomParam { name: nm.trim().to_string(), ty });
        }
    }
    Some(out)
}

fn parse_languages(map: &BTreeMap<String, JsonVal>) -> Vec<String> {
    if let Some(s) = map.get("lang").or_else(|| map.get("language")).and_then(JsonVal::as_str) {
        return vec![s.trim().to_ascii_lowercase()];
    }
    map.get("languages")
        .and_then(JsonVal::as_arr)
        .map(|arr| arr.iter().filter_map(JsonVal::as_str).map(|s| s.trim().to_ascii_lowercase()).collect())
        .unwrap_or_default()
}

fn collect_idiom_collection(val: &JsonVal, out: &mut Vec<ProjectIdiomDefinition>) {
    if let Some(map) = val.as_obj() {
        for (k, v) in map {
            if let Some(def) = parse_entry(k, v) { out.push(def); }
        }
    } else if let Some(arr) = val.as_arr() {
        for item in arr {
            if let Some(def) = parse_entry("", item) { out.push(def); }
        }
    }
}

pub(crate) fn parse_idioms_json_detailed(raw: &str) -> Result<(IdiomSet, Option<bool>), String> {
    let val = parse_jsonc(raw)?;
    let Some(root) = val.as_obj() else {
        if let Some(arr) = val.as_arr() {
            let idioms: Vec<_> = arr.iter().filter_map(|e| parse_entry("", e)).collect();
            return Ok((IdiomSet { enabled: !idioms.is_empty(), idioms }, None));
        }
        return Err("idioms JSON root must be an object or array".into());
    };
    let explicit_enabled = root.get("idiomsEnabled").or_else(|| root.get("enabled")).and_then(JsonVal::as_bool);
    let mut idioms = Vec::new();
    if let Some(sub) = root.get("idioms") {
        collect_idiom_collection(sub, &mut idioms);
    } else {
        for (k, v) in root {
            if matches!(k.as_str(), "enabled" | "idiomsEnabled" | "version" | "$schema") { continue; }
            if let Some(def) = parse_entry(k, v) { idioms.push(def); }
        }
    }
    let enabled = explicit_enabled.unwrap_or(!idioms.is_empty());
    Ok((IdiomSet { enabled, idioms }, explicit_enabled))
}

pub(crate) fn parse_idioms_json_impl(raw: &str) -> Result<IdiomSet, String> {
    Ok(parse_idioms_json_detailed(raw)?.0)
}

pub(crate) fn parse_legacy_config_idioms_detailed(raw: &str) -> Result<(IdiomSet, Option<bool>), String> {
    let val = parse_jsonc(raw)?;
    let Some(root) = val.as_obj() else { return Ok((IdiomSet::default(), None)); };
    let explicit_enabled = root.get("idiomsEnabled").and_then(JsonVal::as_bool);
    let mut idioms = Vec::new();
    if let Some(sub) = root.get("idioms") {
        collect_idiom_collection(sub, &mut idioms);
    }
    let enabled = explicit_enabled.unwrap_or(!idioms.is_empty());
    Ok((IdiomSet { enabled, idioms }, explicit_enabled))
}

pub(crate) fn parse_legacy_config_idioms_impl(raw: &str) -> Result<IdiomSet, String> {
    Ok(parse_legacy_config_idioms_detailed(raw)?.0)
}

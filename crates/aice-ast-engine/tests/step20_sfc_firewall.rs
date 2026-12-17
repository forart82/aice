use std::path::Path;

use aice_ast_engine::DefaultSyntaxFirewall;
use aice_lang_registry::{FirewallVerdict, LanguageId, SyntaxFirewall};

#[test]
fn sfc_accepts_valid_real_world_vue_svelte_and_astro_components() {
    let fw = DefaultSyntaxFirewall;

    let valid_vue = r#"<template>
  <section class="card" :class="{ active: isActive }">
    <template #header>
      <MyHeader :title="title" @refresh="onRefresh" />
    </template>
    <p v-if="count < max && count > 0">Count: {{ count < 10 ? '0' + count : count }}</p>
    <input v-model="query" placeholder="Search" />
    <button @click.prevent="increment">+1</button>
  </section>
</template>

<script lang="ts">
export interface CardProps {
  title: string;
  max: number;
}
</script>

<script setup lang="ts" generic="T extends Record<string, number>">
const count = 1;
const isActive: boolean = count > 0;
function increment(step: number = 1): number {
  return count + step;
}
</script>

<style scoped>
.card {
  display: grid;
  gap: 8px;
}
.card :deep(.child) {
  color: v-bind(accentColor);
  background: v-bind('theme.bg');
}
</style>

<style lang="scss">
$accent: #09f;
.card {
  &:hover {
    color: darken($accent, 10%);
  }
}
</style>
"#;
    assert_eq!(
        fw.verify(valid_vue, Path::new("src/Card.vue"), LanguageId::PlainText),
        FirewallVerdict::Valid,
        "valid Vue 3 SFC must pass with 0 false positives"
    );

    let valid_svelte = r#"<script context="module" lang="ts">
export const preload = true;
</script>

<script lang="ts">
export let items: string[] = [];
let filter = '';
$: filtered = items.filter((item) => item.includes(filter));
$: {
  if (filtered.length > 0) {
    console.log(filtered.length);
  }
}
</script>

<!-- <script>broken commented out script {{{</script> -->
{#if filtered.length > 0}
  <ul>
    {#each filtered as item (item)}
      <li on:click={() => (filter = item)}>{item}</li>
    {/each}
  </ul>
{:else}
  <p>Empty</p>
{/if}

<style>
ul {
  list-style: none;
  padding: 0;
}
:global(body) {
  margin: 0;
}
</style>

<style lang="scss">
$pad: 12px;
ul { li { padding: $pad; } }
</style>
"#;
    assert_eq!(
        fw.verify(valid_svelte, Path::new("src/List.svelte"), LanguageId::PlainText),
        FirewallVerdict::Valid,
        "valid Svelte SFC must pass with 0 false positives"
    );

    let valid_astro = r#"---
import Layout from '../layouts/Layout.astro';

export interface Props {
  title: string;
}

const { title } = Astro.props as Props;
const divider = "---";
const items: string[] = ['alpha', 'beta'];
---
<Layout title={title}>
  <main>
    <h1>{title}</h1>
    {items.map((item) => <span class="tag">{item}</span>)}
  </main>
</Layout>

<script>
const btn = document.querySelector<HTMLButtonElement>('button');
btn?.addEventListener('click', () => {
  console.log('clicked');
});
</script>

<style>
main {
  max-width: 720px;
  margin: 0 auto;
}
:global(.tag) {
  font-weight: 600;
}
</style>

<style lang="less">
@primary: #1a73e8;
main { h1 { color: @primary; } }
</style>
"#;
    assert_eq!(
        fw.verify(valid_astro, Path::new("src/Page.astro"), LanguageId::PlainText),
        FirewallVerdict::Valid,
        "valid Astro SFC must pass with 0 false positives"
    );
}

#[test]
fn sfc_rejects_broken_vue_script_style_template_with_exact_remapped_coords() {
    let fw = DefaultSyntaxFirewall;

    // Line 18 inside <script lang="ts"> has a syntax error
    let mut lines: Vec<String> = vec![
        "<template>".into(),
        "  <div>ok</div>".into(),
        "</template>".into(),
        "".into(),
        "<script lang=\"ts\">".into(),
    ];
    for i in 6..=17 {
        lines.push(format!("const v{i}: number = {i};"));
    }
    lines.push("const broken: number = (1 + ;".into()); // line 18!
    lines.push("const after: number = 19;".into());
    lines.push("</script>".into());
    let broken_vue_script = lines.join("\n") + "\n";

    match fw.verify(&broken_vue_script, Path::new("src/App.vue"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| d.line == 18),
                "expected exact remapped line 18, got: {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("broken Vue <script lang=\"ts\"> on line 18 must fail"),
    }

    // Inline single-line <script lang="ts"> must remap BOTH line and column (> 18)
    let inline_vue = "<script lang=\"ts\">const x = ;</script>\n";
    match fw.verify(inline_vue, Path::new("src/Inline.vue"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| d.line == 1 && d.column > 18),
                "expected remapped column > 18 on line 1, got: {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("broken inline Vue script must fail"),
    }

    // Broken Vue <template> HTML mismatch on line 4
    let broken_vue_tpl = "<template>\n  <div>\n    <span>ok\n  </div>\n</template>\n";
    match fw.verify(broken_vue_tpl, Path::new("src/BadTpl.vue"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| d.line == 3 || d.line == 4),
                "expected remapped HTML error at L3-L4, got: {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("broken Vue <template> must fail"),
    }

    // Broken Vue <style> CSS on line 7
    let broken_vue_css = "<template>\n  <div />\n</template>\n<style>\n.card {\n  color: red\n  display: block;\n}\n</style>\n";
    match fw.verify(broken_vue_css, Path::new("src/BadCss.vue"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| d.line == 6 || d.line == 7),
                "expected remapped CSS error at L6-L7, got: {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("broken Vue <style> CSS must fail"),
    }
}

#[test]
fn sfc_rejects_broken_svelte_and_astro_with_exact_remapped_coords() {
    let fw = DefaultSyntaxFirewall;

    // Broken Svelte <style> CSS on line 9
    let broken_svelte_css = concat!(
        "<script lang=\"ts\">\n",     // 1
        "export let name = 'a';\n",     // 2
        "</script>\n",                  // 3
        "\n",                           // 4
        "<h1>{name}</h1>\n",            // 5
        "\n",                           // 6
        "<style>\n",                    // 7
        "h1 {\n",                       // 8
        "  color: ;\n",                 // 9 - broken or missing decl
        "  font-size: 16px\n",          // 10 - missing semicolon before next decl
        "  margin: 0;\n",               // 11
        "}\n",                          // 12
        "</style>\n",                   // 13
    );
    match fw.verify(broken_svelte_css, Path::new("src/Widget.svelte"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| (9..=11).contains(&d.line)),
                "expected remapped Svelte CSS error at L9-L11, got: {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("broken Svelte <style> must fail"),
    }

    // Broken Svelte <script lang="ts"> on line 4
    let broken_svelte_ts = "<script lang=\"ts\">\nconst a = 1;\nfunction f( {\n  return a;\n}\n</script>\n<p>{a}</p>\n";
    match fw.verify(broken_svelte_ts, Path::new("src/Broken.svelte"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| d.line == 3 || d.line == 4),
                "expected remapped Svelte script error at L3-L4, got: {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("broken Svelte <script> must fail"),
    }

    // Broken Astro frontmatter on line 5
    let broken_astro_fm = concat!(
        "---\n",                        // 1
        "const a = 1;\n",               // 2
        "const b = 2;\n",               // 3
        "const c = 3;\n",               // 4
        "const bad: number = (a + ;\n", // 5
        "---\n",                        // 6
        "<div>{a}</div>\n",             // 7
    );
    match fw.verify(broken_astro_fm, Path::new("src/Page.astro"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| d.line == 5),
                "expected remapped Astro frontmatter error on line 5, got: {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("broken Astro frontmatter on line 5 must fail"),
    }
}

#[test]
fn sfc_hostile_unclosed_blocks_and_binary_nul_fail_closed() {
    let fw = DefaultSyntaxFirewall;

    let cases: &[(&str, &str, &str, usize)] = &[
        (
            "unclosed vue script",
            "src/A.vue",
            "<template><div /></template>\n<script lang=\"ts\">\nconst x = 1;\n",
            2,
        ),
        (
            "unclosed svelte style",
            "src/B.svelte",
            "<p>hi</p>\n\n<style>\np { color: red; }\n",
            3,
        ),
        (
            "unclosed vue outer template with nested slot template",
            "src/C.vue",
            "<template>\n  <template #slot><span>x</span></template>\n  <div>ok</div>\n",
            1,
        ),
        (
            "unterminated astro frontmatter",
            "src/D.astro",
            "---\nconst x = 1;\n<div>{x}</div>\n",
            1,
        ),
        (
            "stray closing script tag",
            "src/E.vue",
            "<template><div /></template>\n</script>\n",
            2,
        ),
        (
            "binary NUL byte inside vue SFC",
            "src/F.vue",
            "<template><div>ok\0</div></template>\n",
            1,
        ),
    ];

    for (label, path, src, expect_line) in cases {
        match fw.verify(src, Path::new(path), LanguageId::PlainText) {
            FirewallVerdict::Invalid { diagnostics } => {
                assert!(
                    diagnostics.iter().any(|d| d.line == *expect_line),
                    "case '{label}': expected line {expect_line}, got {diagnostics:?}"
                );
            }
            FirewallVerdict::Valid => panic!("hostile SFC case '{label}' MUST be rejected"),
        }
    }

    // Incremental verify on SFC: valid baseline -> broken candidate catches exact line
    let base = "<template>\n  <div />\n</template>\n<script lang=\"ts\">\nconst ok = 1;\n</script>\n";
    let cand = "<template>\n  <div />\n</template>\n<script lang=\"ts\">\nconst ok = (\n</script>\n";
    match fw.verify_incremental(Some(base), cand, Path::new("src/Inc.vue"), LanguageId::PlainText) {
        FirewallVerdict::Invalid { diagnostics } => {
            assert!(
                diagnostics.iter().any(|d| d.line == 5 || d.line == 6),
                "incremental SFC verify expected L5-L6, got {diagnostics:?}"
            );
        }
        FirewallVerdict::Valid => panic!("incremental SFC edit introducing broken TS must fail"),
    }

    // Non-SFC PlainText remains passthrough (while still blocking NUL bytes)
    assert_eq!(
        fw.verify("arbitrary {{{ unclosed\n", Path::new("notes.txt"), LanguageId::PlainText),
        FirewallVerdict::Valid
    );
    assert!(matches!(
        fw.verify("bad\0nul\n", Path::new("notes.txt"), LanguageId::PlainText),
        FirewallVerdict::Invalid { .. }
    ));
}

#[test]
fn blocker3_valid_sfc_attrs_and_svelte_comparisons_have_zero_false_positives() {
    let fw = DefaultSyntaxFirewall;

    // All 4 exact auditor repros + spaced comparison variant MUST pass with zero false positives
    let valid_cases: &[(&str, &str, &str)] = &[
        (
            "vue quoted </template> in attribute",
            "src/Attr.vue",
            "<template>\n  <div title=\"</template>\">hi</div>\n</template>\n<script lang=\"ts\">const a = 1;</script>\n",
        ),
        (
            "svelte quoted <script> in attribute",
            "src/Attr.svelte",
            "<script lang=\"ts\">let a = 1;</script>\n<div title=\"<script>const broken = ;</script>\">hi</div>\n",
        ),
        (
            "astro quoted <style> in component prop",
            "src/Attr.astro",
            "---\nconst x = 1;\n---\n<MyComp prop=\"<style>broken {</style>\" />\n",
        ),
        (
            "svelte {#if a<script && a>0} comparison without spaces",
            "src/Cmp.svelte",
            "<script>let a = 1; let script = 2;</script>\n{#if a<script && a>0}\n  <p>ok</p>\n{/if}\n",
        ),
        (
            "svelte {#if a < script && a > 0} comparison with spaces",
            "src/CmpSpaced.svelte",
            "<script>let a = 1; let script = 2;</script>\n{#if a < script && a > 0}\n  <p>ok</p>\n{/if}\n",
        ),
    ];
    for (label, path, src) in valid_cases {
        assert_eq!(
            fw.verify(src, Path::new(path), LanguageId::PlainText),
            FirewallVerdict::Valid,
            "Blocker #3 false positive on valid SFC `{label}`"
        );
    }

    // Negative gates: genuine broken <script>/<style> AFTER quoted attrs or Svelte {#if} MUST still be blocked!
    let broken_after_attr = "<div title=\"<script>ok</script>\">hi</div>\n<script lang=\"ts\">\nconst bad = (;\n</script>\n";
    assert!(
        matches!(fw.verify(broken_after_attr, Path::new("src/AfterAttr.svelte"), LanguageId::PlainText), FirewallVerdict::Invalid { .. }),
        "broken <script> after quoted attribute MUST still fail"
    );
    let broken_after_if = "{#if a<script && a>0}\n  <p>ok</p>\n{/if}\n<style>\np { color: red\n  margin: 0; }\n</style>\n";
    assert!(
        matches!(fw.verify(broken_after_if, Path::new("src/AfterIf.svelte"), LanguageId::PlainText), FirewallVerdict::Invalid { .. }),
        "broken <style> after Svelte comparison MUST still fail"
    );
}

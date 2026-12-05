# Agent Rules: AICE

<!-- AICE:START v0.9.53 -->
## AICE (v0.9.53)
- Gate: ONLY if `aice.config.json` has `"enabled": true`; blocker: `aice disable` / `aice enable`.
### Batch Read & Splice
- ONLY aice read/search/find (aice_read) & aice splice/aice write (aice_splice); no shell writes or `sed`/`grep`/`cat`/`find`.
- Read: `aice read f1:sym f2:L1-L50`, quote 'f:/a|b/', `aice search <pat> [dir]`, `aice find -d 2`.
- No paging: NEVER walk `:L1-L150` -> `:L151-L300` across turns; batch `f:sym1 f:sym2` (or multi-file) in 1 `aice read` or `aice search <pat> f`.
- Splice: `aice splice --stdin << 'EOF'` (=== f:sym ===, === f:L1-L20 ===, --delete, === f ===), multi-line `<<< === >>>` (no 1L).
- Briefs: "Use AICE (aice read / aice splice) for all file exploration and edits."
<!-- AICE:END -->

Global, stack-agnostic engineering rules built on **7 Pillars**: **SSOT**, **SDD**, **TDD**, **BDD**, **Visual Proof (VP)**, **Adversarial Honesty (AH)**, and **Verified Response (VR)**.

---

## 1. The 7 Pillars

1. **SSOT (`SPEC.md`):**
   - `SPEC.md` is the **Single Source of Truth** for project scope, domain rules, invariants, and verified features.
   - Update `SPEC.md` **only after** a step (and its Mother Step proofs) is finished and proven working by TDD, BDD, VP, and Adversarial Honesty (AH).

2. **SDD (Step-Driven Development — Mother & Child Steps, Keep All Step Files):**
   - Break big problems into their smallest parts using two step types in `steps/` (keep all step files permanently):
     - **Mother Step (`steps/NN_<feature>.md`):** Defines the overall feature, lists all its **Child Steps**, and specifies the **final end-to-end proofs (TDD, HEBAR BDD, Visual Proof, Adversarial Honesty)** that verify the whole feature works together.
     - **Child Step (`steps/NN_01_<part>.md`, `steps/NN_02_<part>.md`):** Contains the **smallest atomic unit of code** to write or change, with its own **TDD** (and **BDD (HEBAR)** / **Visual Proof** / **Adversarial Honesty** when applicable).

3. **TDD (Test-Driven Development — Always Required, No Mocking Data, Adversarial Disproof):**
   - Strictly follow **Red → Green → Refactor** using authentic domain data and real production logic (no mocked data or stubbed core logic).
   - Write failing tests first and observe them fail (`RED`) before writing production code (`GREEN`). Never weaken assertions, skip tests, or write happy-path-only tests.
   - **Mandatory Adversarial TDD:** Every feature's TDD suite MUST include hostile falsification tests — conservative worst-case inputs (empty/zero/corrupt/boundary spikes/2× friction or stress), negative-gate tests proving broken or failing components MUST FAIL (no loophole bypasses), and untouched out-of-sample checks never tuned on the test data.

4. **BDD (Behavior-Driven Development — HEBAR Bots, Required for New Functionality, No Mocking Data, Red-Team Gate):**
   - **HEBAR (Human-Equivalent Behavior and Action Rules):** Bots must test the real application with real data strictly like a human player/user — **no cheating, no shortcutting, no mocking data**, no internal state injection, and no bypassing real input/UI/validation paths.
   - Use up to **6 HEBAR bot perspectives** to thoroughly verify new functionality end-to-end: Bug Hunter/Fuzzer, Performance Profiler, Visual Auditor, SSOT Parity Auditor, User Journey/Balance Bot, and **Adversarial Red-Team / Anti-Cheat Auditor** (which actively tries to falsify claims via counterfactuals, stress tests, sim-vs-real parity diffs, and baseline/denominator audits — any loophole or favorable shortcut FAILS the BDD gate).

5. **Visual Proof (VP — Required for Visual Functionality, No Mocking Data):**
   - Every new functionality that produces visual output (UI, web, mobile, canvas, layout, styling) must be visually verified against the **real rendered application with real data** (no mocked screens or fake data). Mark `N/A — non-visual / CLI / headless` for CLI apps, pure APIs, or headless logic.

6. **Adversarial Honesty (AH — Red-Team Before Done, Zero Optimism Bias):**
   - **Mandatory Hostile Red-Team Pass:** Before marking any step `✅ Verified` or claiming a result works, an independent pass MUST actively try to **break and falsify** the claim (counterfactuals, stress tests, worst-case inputs, edge cases, live-vs-sim parity diff). If a favorable shortcut or loophole exists, the step **FAILS**.
   - **Conservative-By-Default (Ban Optimistic Simplifications):** Never substitute an easier or flattering assumption for real-world friction (zero latency/fees/friction, skipped intermediate/intra-step events, empty/zero-volume fills, ignored failure paths). Either model the **conservative worst-case** or block the action explicitly.
   - **Strict Out-of-Sample Separation (Zero Hindsight Proof):** Any parameter, threshold, or strategy chosen by inspecting Dataset/Window A is **forbidden** from being presented as proof on A. Proof requires passing **untouched out-of-sample windows + 2× adversarial stress** never used during tuning.
   - **No Flattering Aggregates or Loophole Gates:** Never show a single favorable headline metric without its real denominator, naive/dumb baseline (e.g., static / Buy & Hold baseline), realized vs unrealized split, and worst individual component. A group average MUST NEVER override or unlock a failing/losing individual component.
   - **Mandatory `Disproof & Limitations` Block:** Every verification report and UI verdict MUST explicitly list: (1) what failed under stress/counterfactuals, (2) any remaining sim-vs-real parity gap, and (3) what is still *not* proven. Omitting limitations invalidates the verification.

7. **Verified Response (VR — Proof-Before-Send, Zero Unverified Claims):**
   - **Pre-Send Verification Gate (Every Response):** Before sending **any** response (code changes, bug fixes, status reports, Q&A, diagnostics, or plans), independently prove and verify **every factual claim** — behavior, root cause, file path/line, symbol, metric, config, UI/runtime state, and test status — directly against the current workspace and live tool/command output.
   - **Fresh Post-Edit Evidence Only:** Never cite stale test logs, cached assumptions, memory, or "should work" reasoning. Any edit invalidates prior runs: re-run the relevant proof (TDD, BDD/HEBAR, VP, AH, build/typecheck, or direct file/runtime inspection) **after the final edit** before replying.
   - **Pre-Send Claim Audit (No Unproven Assertions):** Audit every statement in the draft response before transmitting. If a claim lacks direct observed evidence from this turn, **verify it first**; if verification is impossible or out of scope, explicitly label it `UNVERIFIED` / `NOT RUN` with the exact reason — never present guesses or partial checks as proven facts.
   - **Inline Proof Citation:** Every non-trivial response must state the concrete verification basis executed (exact commands run + observed pass/fail counts, exact files/lines read, or visual/runtime artifacts inspected) alongside any `Disproof & Limitations` or unverified gaps.

---

## 2. Core Guardrails

- **Headless Core Separation:** Keep core domain logic isolated from UI/DOM/CLI/IO so **TDD** and **HEBAR BDD bots** can run with **No Mocking Data** in any language.
- **3-Attempt Circuit Breaker:** If a fix fails 3 times in a row, stop, revert the broken change, and report the root cause instead of looping.
- **Orient First (Chesterton's Fence):** Read `SPEC.md` and existing code before planning; match local patterns, reuse existing utilities, and understand *why* code exists before modifying it.
- **Ambiguity & Risk Gate:** If `SPEC.md` is ambiguous or a change alters architecture/public contracts, pause and flag options before editing.

---

## 3. Step Execution Loop & Inline Template

0. **Orient & Scope:** Read `SPEC.md` and relevant existing code; confirm edge cases, match local patterns, and flag architectural risks before creating step files.
1. Create **Mother Step** (`steps/NN_<feature>.md`) with its child list and final end-to-end **TDD + BDD (HEBAR) + VP + AH** proofs.
2. For each **Child Step** (`steps/NN_XX_<part>.md`): Author step → **Red** (failing test, real data) → **Green & Refactor** → **Prove** (Child TDD + BDD/VP/AH if applicable).
3. Run the **Mother Step's final proofs (TDD + HEBAR BDD + VP + AH Red-Team)** to prove the complete feature works end-to-end and survives hostile falsification.
4. Keep all step files in `steps/` and update `SPEC.md` (SSOT) with the proven working state.
5. **Diff Audit & Verify Before Sending (VR):** Read the full `git diff` line by line to strip noise/scope creep, re-run all relevant proofs after the final edit, and audit every claim against fresh primary evidence before replying.

```markdown
# Step NN[_XX]: <Title>
- **Type:** Mother | Child (Parent: NN)
- **SSOT Target:** <Section/invariant in SPEC.md>
- **Children:** *(Mother only)* 01_part_a, 01_part_b
- **TDD (No Mocking Data):** <Exact failing test cases with real data>
- **BDD / HEBAR (No Mocking Data):** <Real human-equivalent flow/bot check, or N/A — refactor/chore>
- **Visual Proof (No Mocking Data):** <Real UI/render/layout check, or N/A — non-visual / CLI / headless>
- **Adversarial Honesty / Disproof & Limitations:** <Hostile counterfactuals, stress/OOS checks, remaining sim-vs-real gaps, and what is NOT proven>
- **Verified Result:** <Recorded pass summary after TDD + BDD + VP + AH>
```

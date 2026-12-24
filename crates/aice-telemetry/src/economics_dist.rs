use std::fmt::Write as _;

use crate::economics_reconcile::calc_pct;
use crate::record::TelemetryEvent;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HonestDistributionStats {
    pub total_calls: usize,
    pub median_delta_cl100k: isize,
    pub p75_delta_cl100k: isize,
    pub losing_calls_count: usize,
    pub losing_calls_pct: f64,
    pub neutral_calls_count: usize,
    pub sliced_read_calls: usize,
    pub sliced_read_win_pct: f64,
    pub sliced_read_losing_calls: usize,
    pub sliced_read_median_overhead_cl100k: usize,
    pub write_calls: usize,
    pub write_win_pct: f64,
    pub mcp_calls: usize,
    pub cli_calls: usize,
    pub top50_outlier_share_pct: f64,
}

pub(crate) fn is_ranged_sliced_read(ev: &TelemetryEvent) -> bool {
    if ev.is_cli_error()
        || ev.is_write
        || ev.is_search_mode
        || ev.language == "Verify"
        || !matches!(ev.operation.as_str(), "read" | "context")
        || matches!(ev.file_path.as_str(), "<workspace-files>" | "<cli-error>" | "<stdin>")
    {
        return false;
    }
    let rn = ev.realistic_native();
    if rn == 0 || rn >= ev.native_cl100k {
        return false;
    }
    if !ev.read_flags.is_empty() {
        let has_slice_sel = ev
            .read_flags
            .iter()
            .any(|f| matches!(f.as_str(), "sel:lines" | "sel:symbol" | "sel:regex" | "sel:intra"));
        let non_slice_mode = ev.read_flags.iter().any(|f| {
            matches!(
                f.as_str(),
                "truncated" | "compacted" | "sel:outline" | "sel:full" | "sel:search"
            )
        });
        return has_slice_sel && !non_slice_mode;
    }
    true
}

pub fn compute_honest_distribution(events: &[TelemetryEvent]) -> HonestDistributionStats {
    let refs: Vec<&TelemetryEvent> = events.iter().collect();
    compute_honest_distribution_refs(&refs)
}

pub(crate) fn compute_honest_distribution_refs(events: &[&TelemetryEvent]) -> HonestDistributionStats {
    let total_calls = events.len();
    if total_calls == 0 {
        return HonestDistributionStats::default();
    }
    let mut deltas: Vec<isize> = Vec::with_capacity(total_calls);
    let mut sliced_overheads: Vec<usize> = Vec::new();
    let (mut losing_calls_count, mut neutral_calls_count, mut sliced_read_calls, mut sliced_wins) =
        (0usize, 0usize, 0usize, 0usize);
    let (mut write_calls, mut write_wins, mut mcp_calls, mut cli_calls) = (0usize, 0usize, 0usize, 0usize);
    let mut gross_pos_savings: u128 = 0;

    for &ev in events {
        if ev.surface == "mcp" {
            mcp_calls += 1;
        } else if ev.surface == "cli" {
            cli_calls += 1;
        }
        let rs = ev.realistic_saved();
        deltas.push(rs);
        // Consistent tri-state: rs < 0 losing, rs == 0 neutral/break-even, rs > 0 winning.
        if rs < 0 {
            losing_calls_count += 1;
        } else if rs == 0 {
            neutral_calls_count += 1;
        } else {
            gross_pos_savings = gross_pos_savings.saturating_add(rs as u128);
        }
        if ev.is_write {
            write_calls += 1;
            if !ev.is_cli_error() && rs > 0 {
                write_wins += 1;
            }
        } else if is_ranged_sliced_read(ev) {
            sliced_read_calls += 1;
            let rn = ev.realistic_native();
            if ev.aice_cl100k < rn {
                sliced_wins += 1;
            } else if ev.aice_cl100k > rn {
                sliced_overheads.push(ev.aice_cl100k - rn);
            }
        }
    }

    deltas.sort_unstable();
    let median_delta_cl100k = if total_calls % 2 == 1 {
        deltas[total_calls / 2]
    } else {
        (deltas[total_calls / 2 - 1] + deltas[total_calls / 2]) / 2
    };
    let p75_idx = ((total_calls - 1) * 3) / 4;
    let p75_delta_cl100k = deltas[p75_idx];

    let top50_pos: u128 = deltas
        .iter()
        .rev()
        .take(50)
        .filter(|&&d| d > 0)
        .map(|&d| d as u128)
        .sum();
    let top50_outlier_share_pct = if gross_pos_savings == 0 {
        0.0
    } else {
        (((top50_pos as f64 / gross_pos_savings as f64) * 1000.0).round() / 10.0).min(100.0)
    };

    let sliced_read_losing_calls = sliced_overheads.len();
    let sliced_read_median_overhead_cl100k = if sliced_overheads.is_empty() {
        0
    } else {
        sliced_overheads.sort_unstable();
        sliced_overheads[sliced_overheads.len() / 2]
    };

    HonestDistributionStats {
        total_calls,
        median_delta_cl100k,
        p75_delta_cl100k,
        losing_calls_count,
        losing_calls_pct: calc_pct(losing_calls_count as isize, total_calls),
        neutral_calls_count,
        sliced_read_calls,
        sliced_read_win_pct: calc_pct(sliced_wins as isize, sliced_read_calls),
        sliced_read_losing_calls,
        sliced_read_median_overhead_cl100k,
        write_calls,
        write_win_pct: calc_pct(write_wins as isize, write_calls),
        mcp_calls,
        cli_calls,
        top50_outlier_share_pct,
    }
}

fn fmt_pct(v: f64) -> String {
    if !v.is_finite() {
        "0".into()
    } else if v.fract() == 0.0 && v.abs() <= (i64::MAX as f64) {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

pub(crate) fn write_honest_distribution(d: &HonestDistributionStats, indent: &str, out: &mut String) {
    let sub = format!("{indent}  ");
    let _ = write!(
        out,
        "{{\n{sub}\"totalCalls\": {},\n{sub}\"medianDeltaCl100k\": {},\n{sub}\"p75DeltaCl100k\": {},\n{sub}\"losingCallsCount\": {},\n{sub}\"losingCallsPct\": {},\n{sub}\"neutralCallsCount\": {},\n{sub}\"slicedReadCalls\": {},\n{sub}\"slicedReadWinPct\": {},\n{sub}\"slicedReadLosingCalls\": {},\n{sub}\"slicedReadMedianOverheadCl100k\": {},\n{sub}\"writeCalls\": {},\n{sub}\"writeWinPct\": {},\n{sub}\"mcpCalls\": {},\n{sub}\"cliCalls\": {},\n{sub}\"top50OutlierSharePct\": {}\n{indent}}}",
        d.total_calls,
        d.median_delta_cl100k,
        d.p75_delta_cl100k,
        d.losing_calls_count,
        fmt_pct(d.losing_calls_pct),
        d.neutral_calls_count,
        d.sliced_read_calls,
        fmt_pct(d.sliced_read_win_pct),
        d.sliced_read_losing_calls,
        d.sliced_read_median_overhead_cl100k,
        d.write_calls,
        fmt_pct(d.write_win_pct),
        d.mcp_calls,
        d.cli_calls,
        fmt_pct(d.top50_outlier_share_pct),
    );
}

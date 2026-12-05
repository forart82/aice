#!/usr/bin/env python3
"""Materializes a realistic 2-crate Rust billing workspace (>140L modules, 3 real bugs)."""
from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def _w(root: Path, rel: str, txt: str) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(txt, encoding="utf-8")


def setup(ws: Path) -> None:
    ws.mkdir(parents=True, exist_ok=True)

    _w(ws, ".gitignore", "/target/\nCargo.lock\n")
    _w(ws, "Cargo.toml", """[workspace]
members = ["crates/billing-core", "crates/billing-cli"]
resolver = "2"
""")
    _w(ws, "crates/billing-core/Cargo.toml", """[package]
name = "billing-core"
version = "0.1.0"
edition = "2021"
""")
    _w(ws, "crates/billing-cli/Cargo.toml", """[package]
name = "billing-cli"
version = "0.1.0"
edition = "2021"

[dependencies]
billing-core = { path = "../billing-core" }
""")

    # Realistic 145-line proration module with helper catalog + real bug in prorate_cents
    extra_tiers = "\n".join(
        f"pub fn tier_{i}_monthly_cents() -> i64 {{ {1000 * i} }}\n"
        f"pub fn tier_{i}_seat_cap() -> usize {{ {5 * i} }}\n"
        for i in range(1, 26)
    )
    _w(ws, "crates/billing-core/src/proration.rs", f"""//! Subscription proration and plan tier helpers.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BillingPeriod {{
    pub total_days: u32,
    pub active_days: u32,
}}

impl BillingPeriod {{
    pub fn new(total_days: u32, active_days: u32) -> Self {{
        Self {{ total_days, active_days }}
    }}

    pub fn is_full(&self) -> bool {{
        self.total_days > 0 && self.active_days >= self.total_days
    }}
}}

{extra_tiers}

/// Computes prorated amount in integer cents.
/// Expected contract:
/// - If `period.total_days == 0` or `period.active_days == 0` or `monthly_cents <= 0`, return `0`.
/// - Cap `active_days` at `total_days`.
/// - Round half-up: `(monthly_cents * active + total / 2) / total`.
pub fn prorate_cents(monthly_cents: i64, period: BillingPeriod) -> i64 {{
    if monthly_cents <= 0 || period.active_days == 0 {{
        return 0;
    }}
    let active = i64::from(period.active_days.min(period.total_days));
    let total = i64::from(period.total_days);
    // BUG 1: divides by 0 when total_days == 0, and truncates instead of rounding half-up
    (monthly_cents * active) / total
}}
""")

    # Realistic 150-line invoice module with real bug in calculate_invoice_total
    extra_tax = "\n".join(
        f"pub fn region_code_{i}() -> &'static str {{ \"R{i:02}\" }}\n"
        f"pub fn region_default_bps_{i}() -> i64 {{ {400 + i * 25} }}\n"
        for i in range(1, 26)
    )
    _w(ws, "crates/billing-core/src/invoice.rs", f"""//! Invoice line items, discount stacking, and tax calculations.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineItem {{
    pub sku: String,
    pub unit_cents: i64,
    pub quantity: i64,
}}

impl LineItem {{
    pub fn subtotal_cents(&self) -> i64 {{
        self.unit_cents.saturating_mul(self.quantity.max(0))
    }}
}}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceRequest {{
    pub items: Vec<LineItem>,
    pub percent_discount: i64,
    pub coupon_cents: i64,
    pub tax_bps: i64,
}}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvoiceSummary {{
    pub gross_cents: i64,
    pub discounted_subtotal_cents: i64,
    pub tax_cents: i64,
    pub total_cents: i64,
}}

{extra_tax}

/// Calculates invoice totals:
/// 1. `gross = sum(item.subtotal_cents())`
/// 2. Apply percentage discount (`0..=100`) first, then subtract fixed `coupon_cents`.
/// 3. Clamp `discounted_subtotal` to `>= 0`.
/// 4. Compute tax `(discounted_subtotal * tax_bps) / 10_000`.
pub fn calculate_invoice_total(req: &InvoiceRequest) -> InvoiceSummary {{
    let gross: i64 = req.items.iter().map(LineItem::subtotal_cents).sum();
    let pct = req.percent_discount.clamp(0, 100);
    // BUG 2: subtracts coupon BEFORE percent discount, does not clamp >= 0, and taxes gross!
    let after_coupon = gross - req.coupon_cents.max(0);
    let discounted = after_coupon - (after_coupon * pct) / 100;
    let tax = (gross * req.tax_bps.max(0)) / 10_000;
    InvoiceSummary {{
        gross_cents: gross,
        discounted_subtotal_cents: discounted,
        tax_cents: tax,
        total_cents: discounted + tax,
    }}
}}
""")

    # Realistic 140-line ledger module with real refund sign bug
    extra_accounts = "\n".join(
        f"pub fn account_bucket_{i}() -> &'static str {{ \"acct_{i:03}\" }}\n"
        for i in range(1, 35)
    )
    _w(ws, "crates/billing-core/src/ledger.rs", f"""//! Settlement ledger tracking charges, refunds, and credit memos.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerKind {{
    Charge,
    Refund,
    CreditMemo,
}}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {{
    pub reference: String,
    pub amount_cents: i64,
    pub kind: LedgerKind,
}}

{extra_accounts}

#[derive(Debug, Default)]
pub struct SettlementLedger {{
    entries: Vec<LedgerEntry>,
}}

impl SettlementLedger {{
    pub fn new() -> Self {{
        Self {{ entries: Vec::new() }}
    }}

    pub fn record(&mut self, entry: LedgerEntry) {{
        self.entries.push(entry);
    }}

    pub fn entry_count(&self) -> usize {{
        self.entries.len()
    }}

    /// Returns net settled balance: Charges add; Refunds and CreditMemos subtract.
    pub fn net_settled_cents(&self) -> i64 {{
        let mut net = 0i64;
        for entry in &self.entries {{
            let amt = entry.amount_cents.abs();
            match entry.kind {{
                LedgerKind::Charge => net += amt,
                // BUG 3: Refund adds instead of subtracting!
                LedgerKind::Refund => net += amt,
                LedgerKind::CreditMemo => net -= amt,
            }}
        }}
        net
    }}
}}
""")

    _w(ws, "crates/billing-core/src/lib.rs", """pub mod invoice;
pub mod ledger;
pub mod proration;

#[cfg(test)]
mod tests {
    use crate::invoice::{InvoiceRequest, LineItem, calculate_invoice_total};
    use crate::ledger::{LedgerEntry, LedgerKind, SettlementLedger};
    use crate::proration::{BillingPeriod, prorate_cents};

    #[test]
    fn prorates_full_period_exactly() {
        assert_eq!(prorate_cents(3000, BillingPeriod::new(30, 30)), 3000);
    }

    #[test]
    fn prorates_with_half_up_rounding() {
        // 1000 * 1 / 3 = 333.33 -> 333; 1000 * 2 / 3 = 666.67 -> 667
        assert_eq!(prorate_cents(1000, BillingPeriod::new(3, 1)), 333);
        assert_eq!(prorate_cents(1000, BillingPeriod::new(3, 2)), 667);
    }

    #[test]
    fn invoice_applies_percent_before_coupon_and_taxes_discounted() {
        let req = InvoiceRequest {
            items: vec![LineItem { sku: "PRO".into(), unit_cents: 10_000, quantity: 1 }],
            percent_discount: 20, // 10_000 -> 8_000
            coupon_cents: 1_000,  // 8_000 -> 7_000
            tax_bps: 1_000,       // 10% of 7_000 -> 700
        };
        let sum = calculate_invoice_total(&req);
        assert_eq!(sum.gross_cents, 10_000);
        assert_eq!(sum.discounted_subtotal_cents, 7_000);
        assert_eq!(sum.tax_cents, 700);
        assert_eq!(sum.total_cents, 7_700);
    }

    #[test]
    fn ledger_subtracts_refunds_and_credits() {
        let mut ledger = SettlementLedger::new();
        ledger.record(LedgerEntry { reference: "chg-1".into(), amount_cents: 10_000, kind: LedgerKind::Charge });
        ledger.record(LedgerEntry { reference: "ref-1".into(), amount_cents: 2_500, kind: LedgerKind::Refund });
        ledger.record(LedgerEntry { reference: "crd-1".into(), amount_cents: 500, kind: LedgerKind::CreditMemo });
        assert_eq!(ledger.net_settled_cents(), 7_000);
    }
}
""")

    _w(ws, "crates/billing-cli/src/main.rs", """use billing_core::invoice::{InvoiceRequest, LineItem, calculate_invoice_total};
use billing_core::ledger::{LedgerEntry, LedgerKind, SettlementLedger};
use billing_core::proration::{BillingPeriod, prorate_cents};

fn main() {
    let p = prorate_cents(1000, BillingPeriod::new(3, 2));
    let inv = calculate_invoice_total(&InvoiceRequest {
        items: vec![LineItem { sku: "PLAN".into(), unit_cents: p, quantity: 1 }],
        percent_discount: 10,
        coupon_cents: 50,
        tax_bps: 500,
    });
    let mut ledger = SettlementLedger::new();
    ledger.record(LedgerEntry { reference: "c1".into(), amount_cents: inv.total_cents, kind: LedgerKind::Charge });
    println!("settled={}", ledger.net_settled_cents());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_to_end_cli_pipeline() {
        let prorated = prorate_cents(10_000, BillingPeriod::new(3, 2));
        assert_eq!(prorated, 6_667);
        let inv = calculate_invoice_total(&InvoiceRequest {
            items: vec![LineItem { sku: "ENT".into(), unit_cents: prorated, quantity: 1 }],
            percent_discount: 10,
            coupon_cents: 1000,
            tax_bps: 1000,
        });
        assert_eq!(inv.discounted_subtotal_cents, 5_001);
        assert_eq!(inv.tax_cents, 500);
        let mut l = SettlementLedger::new();
        l.record(LedgerEntry { reference: "c1".into(), amount_cents: inv.total_cents, kind: LedgerKind::Charge });
        l.record(LedgerEntry { reference: "r1".into(), amount_cents: 501, kind: LedgerKind::Refund });
        assert_eq!(l.net_settled_cents(), 5_000);
    }
}
""")

    subprocess.run(["git", "init", "-q"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.email", "bench@aice.local"], cwd=ws, check=True)
    subprocess.run(["git", "config", "user.name", "AICE Bench"], cwd=ws, check=True)
    subprocess.run(["git", "add", "."], cwd=ws, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "initial billing workspace"], cwd=ws, check=True)


if __name__ == "__main__":
    setup(Path(sys.argv[1]).resolve())

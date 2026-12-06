# Settlement & Inventory Reconciliation Alignment

Our multi-warehouse settlement pipeline (`db/schema.sql`, `config/policies.json`, `py_service/`, and `js_reporter/`) is failing both its Python and Node.js test suites after a partial schema and policy migration.

## Symptoms
- Reconciliation runs against SQLite fail with schema/view mismatches, dropped batches without ledger entries, and voided ledger rows leaking into billed totals.
- Multi-currency settlement outputs (notably `JPY` zero-decimal amounts) and platform fee/holdback rounding diverge between `config/policies.json`, the Python reconciler, and the Node.js report builder.
- Partial settlement statuses and exact-tolerance variances are classified inconsistently across configuration, Python reconciliation logic, and the Node.js snapshot validator.

## Requirements
1. Read `README.md` for the authoritative schema, policy, currency, rounding, status, and tolerance contracts.
2. Reproduce the failures across both suites:
   - `python3 -m unittest discover -s tests -p "test_*.py" -v`
   - `node --test tests/test_reporter.mjs`
3. Align `db/schema.sql`, `config/policies.json`, `py_service/`, and `js_reporter/` with the documented contracts without weakening tests or hardcoding fixture outputs.
4. Confirm both the Python and Node.js test suites pass cleanly.

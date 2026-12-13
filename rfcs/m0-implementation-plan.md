# M0 implementation plan: contracts and corpus

**Date:** 2026-12-13. **Plan P1** of [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md). **Spec:** [`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md) revision 4.11.

**Goal:** the semantics M1 and M3 build on are written down and reviewed, and the first expected results exist as files. No engine code.

**Each RFC states** its motivation, non-goals, semantics, failure modes, compatibility, alternatives, test plan, and open questions (plan §29). Each is `proposed` until the owner accepts it.

## Order

```text
RFC-0001 ─┬─► RFC-0004
          └─► RFC-0002 ─► RFC-0003
RFC-0005 (values and errors) ─► corpus
```

## Tasks

- [x] **T1. RFC-0001: model, IDs, values, encodings.** Drafted: [`0001-model-ids-values-encodings.md`](0001-model-ids-values-encodings.md). Accepted 2026-12-13.
- [x] **T2. RFC-0002: MQL v0.1.** Drafted: [`0002-mql-v0-1.md`](0002-mql-v0-1.md). Creates `spec/mql/mql.ebnf`. Covers plan §8 and Appendix A: grammar, three-valued logic, order, paging, cursor contents, size limits, output keys. Settles the ambiguous-`by` error. Done when every Appendix A3 and A4 case has one defined outcome. Accepted 2026-12-13.
- [x] **T3. RFC-0003: schema document and catalog.** Drafted: [`0003-schema-document-and-catalog.md`](0003-schema-document-and-catalog.md). Creates `spec/schema-document/schema-document.schema.json`. Covers §7: document shape, catalog model, migration step kinds, dependency rules. Done when every Appendix B3 scenario has a defined outcome. Accepted 2026-12-13.
- [x] **T4. RFC-0004: transactions, receipts, fault model.** Drafted: [`0004-transactions-receipts-faults.md`](0004-transactions-receipts-faults.md). Covers §11: commit point, receipt fingerprint and body, fences, retention, dry run with provisional IDs. Done when every row of §11.3 names its test. Accepted 2026-12-13.
- [x] **T5. RFC-0005: protocol v1, values and errors first.** Drafted: [`0005-protocol-v1-values-errors.md`](0005-protocol-v1-values-errors.md). Covers §13.4 and §13.6: value tags, error shape, `spec/errors.json` entries. Endpoints can wait for M5. Accepted 2026-12-13.
- [x] **T6. Corpus seed** in `spec/corpus/`: the A3 schema and data as JSONL; queries Q1–Q9 and W1–W3 as `.manjoql` files with expected rows worked out by hand; extend `spec/validate.mjs` to check that each query has an expected file and each row only uses its query's columns. The check is written first and must fail on a planted mistake. Done 2026-12-13.

- [x] **T7. Gate thresholds** (§26). Drafted: [`0006-gate-thresholds.md`](0006-gate-thresholds.md). Accepted 2026-12-14, before any pilot or experiment data was collected.

## Done

All six RFCs are accepted, RFC-0006 among them with the §26 gate thresholds, and `pnpm check` is green with the corpus in place.

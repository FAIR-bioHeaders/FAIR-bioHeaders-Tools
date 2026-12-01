# Data model: W1

## Rust API (slice A)

```rust
pub struct ParentInput<'a> { pub label: &'a str, pub container: Container, pub bytes: &'a [u8] }
pub struct ParentLinkOptions { pub require_all: bool, pub target_container: Container }   // Default: false, Auto

pub enum NotCheckedReason {
    NoSuppliedParentOfType { header_type: String },
    NoReadableParentOfType { header_type: String, unreadable: Vec<usize> },
    IncompleteClaim,
}
pub enum ClaimVerdict {
    CheckedPass { parents: Vec<usize> },
    CheckedFail { compared: Vec<usize> },
    NotChecked { reason: NotCheckedReason },
}
pub enum ParentDisposition {
    RecordedMatch, NotRecorded, Unchecked { code: String, message: String }, ComparedNoMatch,
}
pub struct ParentRow { pub label: String, pub disposition: ParentDisposition, pub report: Report }
pub struct ParentLinkReport {
    status, require_all, claims: Vec<Claim>, parents: Vec<ParentRow>,
    target: Outcome, target_report: Report, diagnostics: Vec<Diagnostic>, notices: Vec<&'static str>,
}
```

Each parent-scoped diagnostic records its parent index. There is no new field on `Diagnostic`: the C projection derives `FH_DIAG_PARENT_INDEX` from a parallel `Vec<Option<usize>>` (`ParentLinkReport::diagnostic_parents`).

Precedence for a parent with a digest: `RecordedMatch` (any claim matched it), then `ComparedNoMatch` (in some `CheckedFail.compared`), then `NotRecorded`.

## Strip result (slice B)

`status ∈ {stripped, rejected}`; `payload` (in-memory variant only); `header_lines`, `header_bytes`, `payload_bytes` (stripped only); `written_bytes` (always; for the in-memory variant it equals `payload_bytes` on success and is 0 on rejection, because nothing is returned); `diagnostic` (rejected only).

## Python projections

- `Engine.strip(source, *, container="auto", output=None) -> StripResult(status, payload, header_lines, header_bytes, payload_bytes, written_bytes, diagnostic)`
- `Engine.verify_parent_links(target, parents, *, require_all=False, target_container="auto") -> ParentLinkReport(status, require_all, claims, parents, target, diagnostics, notices)`, where `claims[i].parents` is `tuple[int, ...]` and `parents[j]` is `ParentRow(label, disposition, code, message, report)`.

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Narrow JSON-LD context guard (dependency adoption only, Tools#210/#214).
//!
//! This module does NOT implement the JSON-LD binding (canonical/general/export
//! forms, reverse mapping, value checks). It adds one compatibility guard that
//! preserves the Python reference's rejection behaviour while the engine adopts
//! the released `json-ld` 0.21.4 crate.
//!
//! IMPORTANT: `check_context` is an unwired helper. No reader, CLI, C API or
//! Python path calls it yet, so this PR makes no user-visible behaviour change.
//! It will be connected by the later JSON-LD binding implementation. Wiring it
//! into an input path would be binding work and is deliberately out of scope.
//!
//! Background: the accepted Python reference (`bioheaders/jsonld.py`,
//! `test_malformed_context_reports_a_clean_error` in Tools-Python
//! `tests/jsonld_test.py`) rejects a context that sets `@language`: PyLD raises
//! `invalid JSON-LD:` and the reader reports rule J3 before expansion. The JSON-LD
//! contract (`docs/JSONLD.md` J3 permits only the bundled FHR context; J5 forbids
//! language-tagged values) requires rejection. A focused probe found that
//! `json-ld` 0.21.4 expansion accepts an embedded context with `@language: null`.
//! This guard therefore refuses such a context explicitly; it does not strip or
//! normalise the input. Full context validation remains part of the later binding.

use serde_json::Value;

/// A rejected context, with the applicable contract rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextDiagnostic {
    pub rule: &'static str,
    pub message: &'static str,
}

/// Reject a top-level `@context` that sets `@language` (top-level context only).
///
/// Rules J3/J5: a document read by expansion may use only the bundled FHR
/// context, which never sets `@language`; a language-tagged value is invalid.
/// This checks the top-level context object and its array members; it does not
/// inspect `@language` inside term definitions or nested `@context` in nodes.
/// Returns `Ok(())` for string context URLs (validated later by the binding),
/// embedded contexts without `@language`, and documents without a context.
/// Unwired helper: see the module documentation; no input path calls this yet.
pub fn check_context(document: &Value) -> Result<(), ContextDiagnostic> {
    let tops: Vec<&Value> = match document {
        Value::Array(items) => items.iter().collect(),
        value => vec![value],
    };
    for top in tops {
        let Value::Object(map) = top else { continue };
        let Some(context) = map.get("@context") else {
            continue;
        };
        reject_language(context)?;
    }
    Ok(())
}

fn reject_language(context: &Value) -> Result<(), ContextDiagnostic> {
    match context {
        Value::Array(items) => {
            for item in items {
                reject_language(item)?;
            }
            Ok(())
        }
        Value::Object(map) if map.contains_key("@language") => Err(ContextDiagnostic {
            rule: "JSONLD.md J3/J5",
            message: "JSON-LD context may not set @language; FHR values are plain strings",
        }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_null_language() {
        // Matches Python reference test_malformed_context_reports_a_clean_error.
        let doc: Value = serde_json::from_str(r#"{"@context":{"@language":null}}"#).unwrap();
        let err = check_context(&doc).unwrap_err();
        assert_eq!(err.rule, "JSONLD.md J3/J5");
    }

    #[test]
    fn rejects_string_language() {
        let doc: Value = serde_json::from_str(r#"{"@context":{"@language":"en"}}"#).unwrap();
        assert!(check_context(&doc).is_err());
    }

    #[test]
    fn accepts_context_url_and_no_context() {
        let url: Value = serde_json::from_str(r#"{"@context":"https://w3id.org/fair-bioheaders/fhr/v0.8.0/jsonld/fhr.context.jsonld"}"#).unwrap();
        assert!(check_context(&url).is_ok());
        let none: Value = serde_json::from_str(r#"{"genome":"S288C"}"#).unwrap();
        assert!(check_context(&none).is_ok());
    }

    #[test]
    fn rejects_language_in_context_array() {
        let doc: Value = serde_json::from_str(
            r#"{"@context":["https://example.org/c.jsonld",{"@language":null}]}"#,
        )
        .unwrap();
        assert!(check_context(&doc).is_err());
    }

    #[test]
    fn json_ld_raw_expansion_divergence_is_documented() {
        // Focused compatibility test against the named Python reference
        // (Tools-Python tests/jsonld_test.py::test_malformed_context_reports_a_clean_error)
        // and the accepted contract (docs/JSONLD.md J3/J5). Raw expansion by
        // json-ld 0.21.4 accepts a null @language context; PyLD rejects it.
        // The guard above rejects it explicitly; input is never normalized.
        use json_ld::syntax::{Parse, Value as JsonLdValue};
        use json_ld::{JsonLdProcessor, RemoteDocument};
        futures::executor::block_on(async {
            let doc = RemoteDocument::new(
                None,
                None,
                JsonLdValue::parse_str(r#"{"@context":{"@language":null},"genome":"x"}"#)
                    .unwrap()
                    .0,
            );
            let loader = json_ld::NoLoader;
            let expanded = doc
                .expand(&loader)
                .await
                .expect("raw json-ld 0.21.4 accepts this context (divergence)");
            let _ = expanded; // expansion returned Ok (PyLD would raise)
        });
        let value: serde_json::Value =
            serde_json::from_str(r#"{"@context":{"@language":null},"genome":"x"}"#).unwrap();
        assert!(check_context(&value).is_err());
    }
}

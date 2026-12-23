// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The record limits (`yaml_nodes`, `yaml_depth`, `scalar_bytes`) on the
//! working record, while the caller's operations and edits apply and after
//! the automatic changes (specs/020 contracts/migrate.md M3.1 step 7, M12).
//!
//! The values of `operations` and `edits` count toward the working record's
//! limits (M12). They are measured before they are copied into the record,
//! without recursion, so neither a composition of operations nor a value
//! built in Rust can make the working record deep enough to overflow the
//! stack when it is copied, compared or dropped (the never-trap rule).

use super::pointer::Pointer;
use crate::diagnostics::Code;
use crate::report::Diagnostic;
use crate::value::Value;
use crate::yaml::YamlLimits;

/// Which limit a value passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Over {
    Nodes,
    Depth,
    Scalar,
}

/// The nodes of `value`, counted as the readers count a record: every value
/// is a node and, with `count_keys` (a YAML-family container: the FASTA,
/// GFA and GFF3 headers and metadata YAML), every mapping key is one too
/// (the YAML reader counts key scalars; the JSON reader does not).
/// `base_depth` is the depth of `value` itself (the root is depth 0; a node
/// at `limits.depth` is refused, as the readers refuse it). Strings, number
/// lexemes and keys are held to `limits.scalar_bytes`.
///
/// Iterative, so a value of any depth is measured without recursion, and it
/// stops at the first limit passed, so a value of any size costs at most
/// about `limits.nodes` steps.
pub(crate) fn tally(
    value: &Value,
    base_depth: u64,
    count_keys: bool,
    limits: &YamlLimits,
) -> Result<u64, Over> {
    let scalar = |len: usize| {
        if len as u64 > limits.scalar_bytes {
            Err(Over::Scalar)
        } else {
            Ok(())
        }
    };
    let mut nodes: u64 = 1;
    if nodes > limits.nodes {
        return Err(Over::Nodes);
    }
    let mut stack: Vec<(&Value, u64)> = vec![(value, base_depth)];
    while let Some((at, depth)) = stack.pop() {
        if depth >= limits.depth {
            return Err(Over::Depth);
        }
        match at {
            Value::String(s) => scalar(s.len())?,
            Value::Number(n) => scalar(n.lexeme().len())?,
            Value::Array(items) => {
                nodes = nodes.saturating_add(items.len() as u64);
                if nodes > limits.nodes {
                    return Err(Over::Nodes);
                }
                stack.extend(items.iter().map(|item| (item, depth + 1)));
            }
            Value::Object(items) => {
                let per_member = if count_keys { 2 } else { 1 };
                nodes = nodes.saturating_add((items.len() as u64).saturating_mul(per_member));
                if nodes > limits.nodes {
                    return Err(Over::Nodes);
                }
                for (key, item) in items {
                    scalar(key.len())?;
                    stack.push((item, depth + 1));
                }
            }
            _ => {}
        }
    }
    Ok(nodes)
}

/// The `LIMIT.*` diagnostic of `over`.
pub(crate) fn diagnostic(over: Over, limits: &YamlLimits, pointer: Option<&str>) -> Diagnostic {
    let d = match over {
        Over::Nodes => Diagnostic::new(
            Code::LimitYamlNodes,
            format!("the migrated record exceeds {} YAML nodes", limits.nodes),
        ),
        Over::Depth => Diagnostic::new(
            Code::LimitYamlDepth,
            "the migrated record is nested too deeply",
        ),
        Over::Scalar => Diagnostic::new(
            Code::LimitScalarBytes,
            "a value of the migrated record exceeds the scalar size limit",
        ),
    };
    match pointer {
        Some(p) => d.at_pointer(p),
        None => d,
    }
}

/// The running node count of the working record while operations and edits
/// apply (M12: operation values count toward `yaml_nodes`).
#[derive(Debug)]
pub(crate) struct Budget {
    limits: YamlLimits,
    count_keys: bool,
    nodes: u64,
}

impl Budget {
    /// The budget of `record` (the source record, already within the
    /// limits; a record over them is its limit diagnostic).
    pub(crate) fn new(
        record: &Value,
        count_keys: bool,
        limits: YamlLimits,
    ) -> Result<Budget, Box<Diagnostic>> {
        let nodes = tally(record, 0, count_keys, &limits)
            .map_err(|o| Box::new(diagnostic(o, &limits, None)))?;
        Ok(Budget {
            limits,
            count_keys,
            nodes,
        })
    }

    /// Admit `value`, written at `pointer` (its depth is the pointer's
    /// length), in place of `replaced` when it overwrites a value, and with
    /// the member name `key` when it adds an object member. Nothing is
    /// changed when it does not fit.
    pub(crate) fn admit(
        &mut self,
        pointer: &Pointer,
        value: &Value,
        key: Option<&str>,
        replaced: Option<&Value>,
    ) -> Result<(), Box<Diagnostic>> {
        let limits = self.limits;
        let over = |o: Over| Box::new(diagnostic(o, &limits, Some(pointer.as_str())));
        let depth = pointer.tokens().len() as u64;
        let added = tally(value, depth, self.count_keys, &limits).map_err(over)?;
        let mut key_nodes = 0;
        if let Some(key) = key {
            if key.len() as u64 > limits.scalar_bytes {
                return Err(over(Over::Scalar));
            }
            key_nodes = u64::from(self.count_keys);
        }
        let removed = replaced.map_or(0, |r| self.size(r));
        let total = self
            .nodes
            .saturating_sub(removed)
            .saturating_add(added)
            .saturating_add(key_nodes);
        if total > limits.nodes {
            return Err(over(Over::Nodes));
        }
        self.nodes = total;
        Ok(())
    }

    /// `removed` left the record (with its member name, for `key`).
    pub(crate) fn release(&mut self, removed: &Value, key: bool) {
        let n = self.size(removed) + u64::from(key && self.count_keys);
        self.nodes = self.nodes.saturating_sub(n);
    }

    /// The nodes of a value already in the record (within the limits).
    fn size(&self, value: &Value) -> u64 {
        let unbounded = YamlLimits {
            nodes: u64::MAX,
            depth: u64::MAX,
            scalar_bytes: u64::MAX,
        };
        tally(value, 0, self.count_keys, &unbounded).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(nodes: u64, depth: u64, scalar_bytes: u64) -> YamlLimits {
        YamlLimits {
            nodes,
            depth,
            scalar_bytes,
        }
    }

    #[test]
    fn keys_count_only_for_yaml() {
        let v = Value::Object(vec![
            ("a".into(), Value::String("x".into())),
            ("b".into(), Value::Array(vec![Value::Null, Value::Null])),
        ]);
        let any = limits(u64::MAX, u64::MAX, u64::MAX);
        assert_eq!(tally(&v, 0, false, &any), Ok(5));
        assert_eq!(tally(&v, 0, true, &any), Ok(7));
        assert_eq!(tally(&v, 0, true, &limits(6, 9, 9)), Err(Over::Nodes));
        // The list items are at depth 2: a depth limit of 3 holds them.
        assert_eq!(tally(&v, 0, true, &limits(7, 3, 9)), Ok(7));
        assert_eq!(tally(&v, 0, true, &limits(7, 2, 9)), Err(Over::Depth));
        assert_eq!(tally(&v, 1, true, &limits(7, 3, 9)), Err(Over::Depth));
        assert_eq!(tally(&v, 0, true, &limits(7, 3, 0)), Err(Over::Scalar));
    }

    #[test]
    fn a_very_deep_value_is_measured_without_recursion() {
        let mut v = Value::Null;
        for _ in 0..200_000 {
            v = Value::Array(vec![v]);
        }
        // Dismantled on drop, also when an assertion fails.
        let v = super::super::tests::Deep(v);
        assert_eq!(
            tally(&v.0, 0, false, &limits(u64::MAX, 64, 9)),
            Err(Over::Depth)
        );
        assert_eq!(
            tally(&v.0, 0, false, &limits(u64::MAX, u64::MAX, 9)),
            Ok(200_001)
        );
    }
}

//! Shared dependency planning for full and incremental hosts.
use crate::{Manifest, Result};
use anyhow::{bail, ensure};
use std::collections::{HashMap, HashSet};

/// Stable topological sort with complete preflight before side effects.
/// The live host permits absent providers so it can park their consumers.
/// Optional edges count only when a provider exists. The first ready plugin
/// in declaration order wins each tie.
pub(super) fn resolve(specs: &[Manifest], allow_missing: bool) -> Result<Vec<usize>> {
    let mut names = HashSet::new();
    let mut providers = HashMap::new();
    for m in specs {
        ensure!(!m.name.trim().is_empty(), "empty plugin name");
        ensure!(names.insert(&m.name), "duplicate plugin {}", m.name);
        for key in &m.provides {
            if let Some(other) = providers.insert(key, &m.name) {
                bail!(
                    "duplicate service {} from {} and {}",
                    key.name,
                    other,
                    m.name
                );
            }
        }
    }
    for m in specs {
        for key in &m.requires {
            ensure!(
                allow_missing || providers.contains_key(key),
                "{} requires missing service {}",
                m.name,
                key.name
            );
        }
    }
    let mut ready = HashSet::new();
    let mut pending: Vec<usize> = (0..specs.len()).collect();
    let mut order = vec![];
    while !pending.is_empty() {
        let Some(pos) = pending.iter().position(|&i| {
            specs[i]
                .requires
                .iter()
                .chain(&specs[i].optional)
                .all(|k| !providers.contains_key(k) || ready.contains(k))
        }) else {
            bail!(
                "dependency cycle blocks {:?}",
                pending.iter().map(|&i| &specs[i].name).collect::<Vec<_>>()
            )
        };
        let i = pending.remove(pos);
        ready.extend(specs[i].provides.iter().copied());
        order.push(i);
    }
    Ok(order)
}

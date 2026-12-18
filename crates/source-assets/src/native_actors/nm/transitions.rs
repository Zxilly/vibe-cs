//! Authored Animgraph2 transition timing from compiled `.vnmgraph_c` graphs.
//!
//! `animation/graphs/worldmodel/worldmodel.vnmgraph_c` (`pak01_dir.vpk`) ships 62
//! `CNmStateMachineNode::CDefinition` and 271 `CNmTransitionNode::CDefinition` nodes whose
//! `m_flDuration` values are `0.0` x183, `0.2` x63, `0.1` x23, `0.5` x1 and `0.4` x1, all with
//! `m_blendWeightEasing = "Linear"`.

use serde::{Deserialize, Serialize};

use crate::{Kv3Value, Result};

/// Compiled third-person character graph.
pub(in crate::native_actors) const WORLD_GRAPH: &str =
    "animation/graphs/worldmodel/worldmodel.vnmgraph";

const TRANSITION: &str = "CNmTransitionNode::CDefinition";
const STATE_MACHINE: &str = "CNmStateMachineNode::CDefinition";

/// One `CNmTransitionNode::CDefinition` reached from a state machine's
/// `m_stateDefinitions[].m_transitionDefinitions[]`.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::native_actors) struct GraphTransition {
    pub(in crate::native_actors) node: usize,
    pub(in crate::native_actors) duration: f32,
    pub(in crate::native_actors) easing: String,
}

/// The transitions and state machines of one compiled graph.
#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::native_actors) struct GraphTransitions {
    pub(in crate::native_actors) state_machines: usize,
    pub(in crate::native_actors) transitions: Vec<GraphTransition>,
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "stored as single precision"
)]
fn single(value: &Kv3Value) -> Result<f32> {
    Ok(value.float()? as f32)
}

/// Reads every transition node of a decoded graph `DATA` block.
pub(in crate::native_actors) fn read_graph(data: &Kv3Value) -> Result<GraphTransitions> {
    let mut out = GraphTransitions::default();
    for (node, value) in data.field("m_nodes")?.array()?.iter().enumerate() {
        match value.get("_class").map(Kv3Value::string).transpose()? {
            Some(STATE_MACHINE) => out.state_machines += 1,
            Some(TRANSITION) => out.transitions.push(GraphTransition {
                node,
                duration: single(value.field("m_flDuration")?)?,
                easing: value
                    .get("m_blendWeightEasing")
                    .map(Kv3Value::string)
                    .transpose()?
                    .unwrap_or("Linear")
                    .to_owned(),
            }),
            _ => {}
        }
    }
    Ok(out)
}

/// Authored crossfade durations (seconds) for animation branch changes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NativeAnimTransitionDurations {
    /// Idle/move, stand/crouch and stance changes.
    pub stance: f32,
    /// Jump and land.
    pub airborne: f32,
    /// Weapon deploy/switch.
    pub weapon_switch: f32,
    /// Fire, reload, throw and other weapon actions.
    pub weapon_action: f32,
    /// First-person viewmodel branch changes.
    pub viewmodel_branch: f32,
    /// Every authored transition blends with `m_blendWeightEasing = "Linear"`.
    pub linear_easing: bool,
}

/// Most common (`0.2`) and shortest (`0.1`) non-zero `m_flDuration` of `worldmodel.vnmgraph_c`.
const AUTHORED_BLEND: f32 = 0.2;
const AUTHORED_QUICK: f32 = 0.1;

impl Default for NativeAnimTransitionDurations {
    fn default() -> Self {
        Self {
            stance: AUTHORED_BLEND,
            airborne: AUTHORED_QUICK,
            weapon_switch: AUTHORED_BLEND,
            weapon_action: AUTHORED_QUICK,
            viewmodel_branch: AUTHORED_QUICK,
            linear_easing: true,
        }
    }
}

impl NativeAnimTransitionDurations {
    /// Derives durations from a graph's authored transitions: the most common non-zero
    /// duration drives stance and deploy blends, the shortest drives jump/land, weapon
    /// actions and viewmodel branches. `None` when no transition blends at all.
    #[must_use]
    pub(in crate::native_actors) fn from_graph(graph: &GraphTransitions) -> Option<Self> {
        let mut counts: Vec<(f32, usize)> = Vec::new();
        for transition in graph.transitions.iter().filter(|t| t.duration > 1e-4) {
            match counts
                .iter_mut()
                .find(|(d, _)| (*d - transition.duration).abs() < 1e-4)
            {
                Some((_, count)) => *count += 1,
                None => counts.push((transition.duration, 1)),
            }
        }
        let modal = counts
            .iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.total_cmp(&a.0)))?
            .0;
        let quick = counts.iter().map(|&(d, _)| d).min_by(f32::total_cmp)?;
        Some(Self {
            stance: modal,
            airborne: quick,
            weapon_switch: modal,
            weapon_action: quick,
            viewmodel_branch: quick,
            linear_easing: graph.transitions.iter().all(|t| t.easing == "Linear"),
        })
    }
}

#[cfg(test)]
#[path = "transitions_tests.rs"]
mod tests;

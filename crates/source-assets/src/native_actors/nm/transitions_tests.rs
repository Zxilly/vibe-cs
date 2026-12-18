use std::collections::BTreeMap;

use super::{NativeAnimTransitionDurations, read_graph};
use crate::Kv3Value;

fn node(class: &str, fields: &[(&str, Kv3Value)]) -> Kv3Value {
    let mut map = BTreeMap::from([("_class".to_owned(), Kv3Value::String(class.to_owned()))]);
    map.extend(fields.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
    Kv3Value::Object(map)
}

fn transition(duration: f64) -> Kv3Value {
    node(
        "CNmTransitionNode::CDefinition",
        &[
            ("m_flDuration", Kv3Value::Float(duration)),
            ("m_blendWeightEasing", Kv3Value::String("Linear".to_owned())),
        ],
    )
}

#[test]
fn synthetic_graph_transitions_yield_authored_durations() {
    let mut nodes = vec![node("CNmStateMachineNode::CDefinition", &[])];
    nodes.extend([0.0, 0.0, 0.2, 0.2, 0.2, 0.1, 0.5].map(transition));
    let data = Kv3Value::Object(BTreeMap::from([(
        "m_nodes".to_owned(),
        Kv3Value::Array(nodes),
    )]));
    let graph = read_graph(&data).unwrap();
    assert_eq!(graph.state_machines, 1);
    assert_eq!(graph.transitions.len(), 7);
    assert_eq!(graph.transitions[0].node, 1);
    let durations = NativeAnimTransitionDurations::from_graph(&graph).unwrap();
    assert_eq!(durations, NativeAnimTransitionDurations::default());
}

#[test]
fn graph_without_blending_transitions_has_no_durations() {
    let data = Kv3Value::Object(BTreeMap::from([(
        "m_nodes".to_owned(),
        Kv3Value::Array(vec![transition(0.0)]),
    )]));
    let graph = read_graph(&data).unwrap();
    assert!(NativeAnimTransitionDurations::from_graph(&graph).is_none());
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn worldmodel_vnmgraph_transitions_match_defaults() {
    let store = crate::Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    let graph = crate::native_actors::with_source(&store, super::super::read_world_graph).unwrap();
    assert_eq!(graph.state_machines, 62);
    assert_eq!(graph.transitions.len(), 271);
    assert!(graph.transitions.iter().all(|t| t.easing == "Linear"));
    assert_eq!(
        NativeAnimTransitionDurations::from_graph(&graph),
        Some(NativeAnimTransitionDurations::default())
    );
}

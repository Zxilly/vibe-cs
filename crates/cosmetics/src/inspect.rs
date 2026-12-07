mod aggregate;

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::thread;

use source2_demo::proto::{CSvcMsgPacketEntities, EDemoCommands, Message, SvcMessages};
use source2_demo::{
    Context, DemoRunner, Entity, EntityEvents, Interests, Observer, ObserverResult, Parser,
};

use self::aggregate::{aggregate_items, candidate_from_snapshot};
use crate::source2_backend::snapshot_entity;
use crate::{CosmeticInspectionReport, EntitySnapshot, LimitKind, RewriteError, RewriteLimits};

const SOURCE2_WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Inspects only the fixed identity, item-definition, and fallback cosmetic
/// fields used by the safe rewrite planner.
///
/// # Errors
///
/// Returns [`RewriteError`] when the path or demo is invalid, parsing fails,
/// or a configured resource bound is exceeded.
pub fn inspect_demo(
    input: impl AsRef<Path>,
    limits: &RewriteLimits,
) -> Result<CosmeticInspectionReport, RewriteError> {
    limits.validate()?;
    let input = resolve_input(input.as_ref())?;
    let input_bytes = input
        .metadata()
        .map_err(|error| RewriteError::io("inspect input", &input, error))?
        .len();
    if input_bytes > limits.max_input_bytes {
        return Err(RewriteError::LimitExceeded {
            kind: LimitKind::InputBytes,
            limit: limits.max_input_bytes,
            observed: input_bytes,
        });
    }

    let parser_path = input.clone();
    let limits = *limits;
    let parsed = thread::scope(|scope| {
        let worker = thread::Builder::new()
            .name("vibe-cs-cosmetics-inspector".to_owned())
            .stack_size(SOURCE2_WORKER_STACK_BYTES)
            .spawn_scoped(scope, move || inspect_source2(&parser_path, limits))
            .map_err(|error| RewriteError::io("start inspection worker", &input, error))?;
        worker.join().map_err(|_| {
            RewriteError::Backend(crate::BackendError::Stream(
                "Source 2 inspection worker panicked".to_owned(),
            ))
        })?
    })?;

    Ok(CosmeticInspectionReport {
        input_path: input,
        input_bytes,
        demo_messages: parsed.demo_messages,
        entity_updates: parsed.entity_updates,
        distinct_entities: parsed.distinct_entities,
        items: aggregate_items(&parsed.snapshots),
    })
}

fn resolve_input(input: &Path) -> Result<PathBuf, RewriteError> {
    if !input.is_absolute() {
        return Err(RewriteError::PathNotAbsolute {
            role: "input",
            path: input.to_path_buf(),
        });
    }
    if !input
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dem"))
    {
        return Err(RewriteError::InvalidExtension {
            role: "input",
            path: input.to_path_buf(),
        });
    }
    let input =
        fs::canonicalize(input).map_err(|error| RewriteError::io("resolve input", input, error))?;
    if !input
        .metadata()
        .map_err(|error| RewriteError::io("inspect input", &input, error))?
        .is_file()
    {
        return Err(RewriteError::invalid("input must be a regular file"));
    }
    Ok(input)
}

#[derive(Debug)]
struct ParsedInspection {
    demo_messages: u64,
    entity_updates: u64,
    distinct_entities: u64,
    snapshots: Vec<EntitySnapshot>,
}

fn inspect_source2(input: &Path, limits: RewriteLimits) -> Result<ParsedInspection, RewriteError> {
    let file = File::open(input).map_err(|error| RewriteError::io("open input", input, error))?;
    let mut parser = Parser::from_reader(file)
        .map_err(|error| RewriteError::Backend(crate::BackendError::Stream(error.to_string())))?;
    let state = parser.add_observer(CosmeticInspectionObserver::new(limits));
    let run_result = parser.run_to_end();
    let mut state = state.borrow_mut();
    if let Some((kind, limit, observed)) = state.limit_violation.take() {
        return Err(RewriteError::LimitExceeded {
            kind,
            limit,
            observed,
        });
    }
    run_result
        .map_err(|error| RewriteError::Backend(crate::BackendError::Stream(error.to_string())))?;
    Ok(ParsedInspection {
        demo_messages: state.demo_messages,
        entity_updates: state.entity_updates,
        distinct_entities: state.distinct_entities.len() as u64,
        snapshots: std::mem::take(&mut state.snapshots).into_values().collect(),
    })
}

#[derive(Debug)]
struct CosmeticInspectionObserver {
    limits: RewriteLimits,
    demo_messages: u64,
    entity_updates: u64,
    distinct_entities: HashSet<u32>,
    snapshots: BTreeMap<u32, EntitySnapshot>,
    limit_violation: Option<(LimitKind, u64, u64)>,
}

impl CosmeticInspectionObserver {
    fn new(limits: RewriteLimits) -> Self {
        Self {
            limits,
            demo_messages: 0,
            entity_updates: 0,
            distinct_entities: HashSet::new(),
            snapshots: BTreeMap::new(),
            limit_violation: None,
        }
    }

    fn fail_limit(&mut self, kind: LimitKind, limit: u64, observed: u64) -> ObserverResult {
        self.limit_violation.get_or_insert((kind, limit, observed));
        Err(anyhow::anyhow!(
            "{kind:?} limit {limit} exceeded (observed {observed})"
        ))
    }
}

impl Observer for CosmeticInspectionObserver {
    fn interests(&self) -> Interests {
        Interests::DEMO_MESSAGE
            | Interests::SVC_MESSAGE
            | Interests::ENTITY_STATE
            | Interests::ENTITY_EVENTS
    }

    fn on_demo_command(
        &mut self,
        _ctx: &Context,
        _msg_type: EDemoCommands,
        _payload: &[u8],
    ) -> ObserverResult {
        let observed = self.demo_messages.saturating_add(1);
        if observed > self.limits.max_demo_messages {
            return self.fail_limit(
                LimitKind::DemoMessages,
                self.limits.max_demo_messages,
                observed,
            );
        }
        self.demo_messages = observed;
        Ok(())
    }

    fn on_svc_message(
        &mut self,
        _ctx: &Context,
        msg_type: SvcMessages,
        payload: &[u8],
    ) -> ObserverResult {
        if msg_type != SvcMessages::SvcPacketEntities {
            return Ok(());
        }
        let message = CSvcMsgPacketEntities::decode(payload)?;
        let updates = u64::try_from(message.updated_entries())
            .map_err(|_| anyhow::anyhow!("packet entity update count cannot be negative"))?;
        let observed = self.entity_updates.saturating_add(updates);
        if observed > self.limits.max_entity_updates {
            return self.fail_limit(
                LimitKind::EntityUpdates,
                self.limits.max_entity_updates,
                observed,
            );
        }
        self.entity_updates = observed;
        Ok(())
    }

    fn on_entity(
        &mut self,
        _ctx: &Context,
        event: EntityEvents,
        entity: &Entity,
    ) -> ObserverResult {
        if event == EntityEvents::Deleted {
            return Ok(());
        }
        let handle = entity.handle();
        if self.distinct_entities.insert(handle) {
            let observed = self.distinct_entities.len() as u64;
            if observed > self.limits.max_distinct_entities {
                return self.fail_limit(
                    LimitKind::DistinctEntities,
                    self.limits.max_distinct_entities,
                    observed,
                );
            }
        }
        let snapshot = snapshot_entity(entity);
        if candidate_from_snapshot(&snapshot).is_some() {
            self.snapshots.insert(handle, snapshot);
        }
        Ok(())
    }
}

/**
 * The wire contract, mirrored from Rust.
 *
 * Almost entirely re-exports of `./generated/**`, grouped into cohesive domain
 * sub-modules under `./dto/*`. `EntityId` is the only hand-written alias.
 * View models live in `./viewModels`.
 */

/** An opaque server-owned identifier. Rust spells these `Uuid` or `String`. */
export type EntityId = string;

export * from './dto/analysis';
export * from './dto/editing';
export * from './dto/system';

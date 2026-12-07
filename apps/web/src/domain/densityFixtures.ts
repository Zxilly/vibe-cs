/*
 * Domain layer, 2 of 3 — real data volume constants and fixture builders.
 *
 * Re-exported from one entry point so density tests import both provenance-tagged
 * volume ceilings (`densityConstants.ts`) and deterministic builders
 * (`densityBuilderFixtures.ts`) through the canonical `domain/densityFixtures` path.
 */

export * from './densityConstants';
export * from './densityBuilderFixtures';

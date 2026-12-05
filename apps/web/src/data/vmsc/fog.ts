/** The fog of the map's view, in map units: a gradient of one colour and a cubemap fog coloured by a sky cube. */
import { check, count, finite, finites, object, optional, triple, type Triple } from './fields';

/** An `env_gradient_fog`. Equal heights leave the height term one. */
export interface MapGradientFog {
  readonly start: number;
  readonly end: number;
  readonly exponent: number;
  readonly heightStart: number;
  readonly heightEnd: number;
  readonly heightExponent: number;
  /** Linear, times the strength. */
  readonly color: Triple;
  readonly opacity: number;
}

/** An `env_cubemap_fog`. Equal heights leave the height term one. */
export interface MapCubemapFog {
  readonly start: number;
  readonly end: number;
  readonly exponent: number;
  readonly heightStart: number;
  readonly heightEnd: number;
  readonly heightExponent: number;
  /** How much denser fog sharpens the cube, from its blurriest level. */
  readonly lodBias: number;
  readonly opacity: number;
  /** Linear multiplier of the cube. */
  readonly brightness: number;
  /** Degrees about the vertical axis. */
  readonly yaw: number;
  /** Index into the scene's cubes. */
  readonly cube: number;
}

export interface MapFog {
  readonly gradient: MapGradientFog | null;
  readonly cubemap: MapCubemapFog | null;
}

function shape(source: Record<string, unknown>) {
  const fog = finites(source, 'start', 'end', 'exponent', 'heightStart', 'heightEnd', 'heightExponent', 'opacity');
  check(fog.start < fog.end && fog.exponent >= 0 && fog.heightExponent >= 0 && fog.opacity >= 0 && fog.opacity <= 1);
  return fog;
}

export function decodeGradientFog(value: unknown): MapGradientFog {
  const source = object(value);
  const color = triple(source['color']);
  check(color.every((channel) => channel >= 0));
  return { ...shape(source), color };
}

export function decodeFog(value: unknown, cubes: number): MapFog {
  const source = object(value);
  return {
    gradient: optional(source['gradient'], decodeGradientFog),
    cubemap: optional(source['cubemap'], (entry) => {
      const fog = object(entry);
      const cube = count(fog['cube']);
      const brightness = finite(fog['brightness']);
      check(cube < cubes && brightness >= 0);
      return { ...shape(fog), lodBias: finite(fog['lodBias']), brightness, yaw: finite(fog['yaw']), cube };
    }),
  };
}

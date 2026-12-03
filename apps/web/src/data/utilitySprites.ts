import { useQuery } from '@tanstack/react-query';
import type { AssetTexture } from './assetContainer';
import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { readUtilitySprites, type FireSpriteSheet } from './utilitySpriteBinary';

export interface NativeUtilitySprites {
  readonly textures: Readonly<
    Record<'scopeCircle' | 'scopeLens' | 'scopeLineBlur' | 'tracer' | 'c4Led' | 'c4Cookie', AssetTexture<'rgba8'>>
    & Record<'molotovScorch' | 'heScorch' | 'bloodDecal' | 'concreteDecal' | 'woodDecal' | 'metalDecal', AssetTexture<'bc7'>>
  >;
  readonly sheets: Readonly<Record<
    'muzzleFire' | 'muzzleFlame' | 'muzzleAlternate' | 'muzzleSmoke' | 'impactSpark' | 'impactDust' | 'bloodSpray' | 'headshot',
    FireSpriteSheet<'bc3'>
  >>;
}

/** The renderer passes consume this directly from the utility atlas. */
export interface NativeUtilitySpriteBundle {
  readonly native: NativeUtilitySprites;
  readonly heFlare: AssetTexture<'bc3'>;
}

export function useUtilitySprites(enabled: boolean) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.maps.utilitySprites(),
    queryFn: async ({ signal }) => {
      const bytes = await client.getUtilitySpritesBinary(signal);
      signal.throwIfAborted();
      return readUtilitySprites(bytes);
    },
    enabled,
    structuralSharing: false,
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: 60_000,
  });
}

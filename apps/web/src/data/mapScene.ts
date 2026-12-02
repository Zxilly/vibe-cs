import { useQuery } from '@tanstack/react-query';

import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { decodeMapLightProbes, decodeMapScene } from './mapSceneBinary';
import { resolveQueryTuning, type DataQueryTuning } from './queryTuning';

// Views share one large backing buffer. Keep it for nearby seeks and avoid re-uploading a live map.
const mapCacheOptions = { structuralSharing: false, gcTime: 60_000, staleTime: Infinity };

/** The complete textured scene: geometry and textures arrive together or not at all. */
export function useMapScene(mapName: string | null, tuning: DataQueryTuning = {}) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.maps.scene(mapName ?? ''),
    queryFn: async ({ signal }) => {
      const bytes = await client.getMapSceneBinary(mapName!, signal);
      signal.throwIfAborted();
      return decodeMapScene(bytes);
    },
    ...mapCacheOptions,
    ...resolveQueryTuning(tuning, { enabled: mapName !== null }),
  });
}

export function useMapLightProbes(mapName: string | null) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.maps.lightProbes(mapName ?? ''),
    queryFn: async ({ signal }) => {
      const bytes = await client.getMapLightProbesBinary(mapName!, signal);
      signal.throwIfAborted();
      return decodeMapLightProbes(bytes);
    },
    enabled: mapName !== null,
    ...mapCacheOptions,
  });
}

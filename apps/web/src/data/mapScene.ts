import { useQuery } from '@tanstack/react-query';

import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { decodeMapScene } from './mapSceneBinary';
import { resolveQueryTuning, type DataQueryTuning } from './queryTuning';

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
    // Typed-array views over one large buffer, not a JSON tree. Drop unused maps
    // after a minute instead of retaining every visited one.
    structuralSharing: false,
    gcTime: 60_000,
    // A refetch would move the whole artifact again and make every live
    // renderer re-upload it. Clearing the cache invalidates the key explicitly.
    staleTime: Number.POSITIVE_INFINITY,
    ...resolveQueryTuning(tuning, { enabled: mapName !== null }),
  });
}

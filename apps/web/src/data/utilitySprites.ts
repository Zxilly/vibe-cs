import { useQuery } from '@tanstack/react-query';
import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { readUtilitySprites } from './utilitySpriteBinary';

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

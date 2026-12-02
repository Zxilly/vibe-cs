import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { resolveQueryTuning, type DataQueryTuning } from './queryTuning';

/* The generated map files on disk, as Settings reports and clears them. */

export function useMapGeometryCache(tuning: DataQueryTuning = {}) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.config.mapGeometryCache(),
    queryFn: ({ signal }) => client.mapGeometryCache(signal),
    ...resolveQueryTuning(tuning),
  });
}

export function useClearMapGeometryCache() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => client.clearMapGeometryCache(),
    // Existing views keep their presented frame. Reload only when needed again;
    // immediately refetching active maps would undo the user's cleanup.
    onSuccess: () => Promise.all([
      queryClient.invalidateQueries({ queryKey: qk.maps.scenes(), refetchType: 'none' }),
      queryClient.invalidateQueries({ queryKey: qk.maps.playerAssets(), refetchType: 'none' }),
      queryClient.invalidateQueries({ queryKey: qk.maps.utilitySprites(), refetchType: 'none' }),
      queryClient.invalidateQueries({ queryKey: qk.projects.cameraPreviews(), refetchType: 'none' }),
    ]).then(() => undefined),
    onSettled: () => queryClient.invalidateQueries({ queryKey: qk.config.mapGeometryCache() }),
  });
}

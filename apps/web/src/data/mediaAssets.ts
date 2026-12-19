import {
  skipToken,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from '@tanstack/react-query';

import type {
  EditorMarker,
  MediaAsset,
  WaveformResponse,
} from '../shared/desktop/dto';
import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { resolveQueryTuning, type DataQueryTuning } from './queryTuning';

export const DEFAULT_WAVEFORM_BUCKETS = 120;

export function useMediaAssets(projectId: string | null, tuning: DataQueryTuning = {}) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.media.assets(projectId),
    queryFn: ({ signal }) => client.listMediaAssets(projectId ?? undefined, signal),
    ...resolveQueryTuning(tuning),
  });
}

export function useAssetWaveform(
  assetId: string | null,
  buckets: number = DEFAULT_WAVEFORM_BUCKETS,
  tuning: DataQueryTuning = {},
) {
  const client = useDesktopClient();
  return useQuery<WaveformResponse>({
    queryKey: qk.media.waveform(assetId ?? '', buckets),
    queryFn:
      assetId === null
        ? skipToken
        : ({ signal }) => client.getAssetWaveform(assetId, buckets, signal),
    ...resolveQueryTuning(tuning, { enabled: assetId !== null }),
  });
}

export interface ImportMediaAssetInput {
  readonly path: string;
  readonly projectId?: string | undefined;
  readonly name?: string | undefined;
  readonly kind?: string | undefined;
}

export function useRelinkMediaAsset() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, path }: { id: string; path: string }): Promise<MediaAsset> =>
      client.relinkMediaAsset(id, path),
    onSuccess: async (_asset, { id }) => {
      forgetMediaAsset(queryClient, id);
      await invalidateMediaAssets(queryClient);
    },
  });
}

export function useImportMediaAsset() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ path, projectId, name, kind }: ImportMediaAssetInput): Promise<MediaAsset> =>
      client.importMediaAsset(path, {
        ...(projectId === undefined ? {} : { projectId }),
        ...(name === undefined ? {} : { name }),
        ...(kind === undefined ? {} : { kind }),
      }),
    onSuccess: () => invalidateMediaAssets(queryClient),
  });
}

export function useDeleteMediaAsset() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (assetId: string) => client.deleteMediaAsset(assetId),
    onSuccess: async (_result, assetId) => {
      await invalidateMediaAssets(queryClient);
      forgetMediaAsset(queryClient, assetId);
    },
  });
}

export function useReplaceMediaAssetMarkers() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, markers }: { readonly id: string; readonly markers: readonly EditorMarker[] }) =>
      client.replaceMediaAssetMarkers(id, markers),
    onSuccess: async (_asset, { id }) => {
      forgetMediaAsset(queryClient, id);
      await invalidateMediaAssets(queryClient);
    },
  });
}

export function useGenerateMediaProxy() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (assetId: string): Promise<MediaAsset> => client.generateMediaProxy(assetId),
    onSuccess: () => invalidateMediaAssets(queryClient),
  });
}

export function useCleanupMediaProxies() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => client.cleanupMediaProxies(),
    onSuccess: () => invalidateMediaAssets(queryClient),
  });
}

export function mediaAssetStreamPath(assetId: string): string {
  return `/api/media/assets/${encodeURIComponent(assetId)}/stream`;
}

export function mediaAssetThumbnailPath(
  assetId: string,
  timeSeconds: number,
  width = 320,
  height = 180,
): string {
  const parameters = new URLSearchParams({
    time: String(Math.max(0, timeSeconds)),
    width: String(width),
    height: String(height),
  });
  return `/api/media/assets/${encodeURIComponent(assetId)}/thumbnail?${parameters.toString()}`;
}

export function mediaAssetProxyStreamPath(assetId: string): string {
  return `/api/media/assets/${encodeURIComponent(assetId)}/proxy/stream`;
}

export function invalidateMediaAssets(client: QueryClient): Promise<void> {
  return client.invalidateQueries({ queryKey: qk.media.assetsAll });
}

export function forgetMediaAsset(client: QueryClient, assetId: string): void {
  client.removeQueries({ queryKey: qk.media.waveformsOf(assetId) });
}

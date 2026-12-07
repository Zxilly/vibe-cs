import { analysisCommands } from './client/analysisCommands';
import { mediaAndSystemCommands } from './client/mediaAndSystemCommands';
import { projectCommands } from './client/projectCommands';

export { DesktopError, desktopMediaUrl, readableError, request } from './client/transport';
export {
  normalizeAnalysis,
  normalizeDemo,
  normalizeRecordedClip,
  normalizeSide,
} from './client/normalizers';

export const commands = {
  ...projectCommands,
  ...analysisCommands,
  ...mediaAndSystemCommands,
};

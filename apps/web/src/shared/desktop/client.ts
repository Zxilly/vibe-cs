import { analysisCommands } from './client/analysisCommands';
import { mediaAndSystemCommands } from './client/mediaAndSystemCommands';
import { projectCommands } from './client/projectCommands';

export { DesktopError, desktopMediaUrl, request } from './client/transport';
export {
  normalizeDemo,
  normalizeSide,
} from './client/normalizers';

export const commands = {
  ...projectCommands,
  ...analysisCommands,
  ...mediaAndSystemCommands,
};

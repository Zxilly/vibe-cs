import { t } from '@lingui/core/macro';

import type { HlaeCameraStyle } from '../../shared/desktop/dto';

export function cameraStyleLabel(style: HlaeCameraStyle): string {
  switch (style) {
    case 'free': return t`自由摄像机`;
    case 'pov': return t`第一人称`;
    case 'static': return t`固定`;
    case 'tracking': return t`跟随`;
    case 'dolly': return t`推轨`;
    case 'orbit': return t`环绕`;
    case 'crane': return t`升降`;
    case 'flyby': return t`掠过`;
  }
}

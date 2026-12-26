import { useLingui } from '@lingui/react/macro';
import { ChevronDown, ChevronUp, Minus, Plus, RotateCcw, ScanLine } from 'lucide-react';
import { DEFAULT_CUT_HEIGHT, MAX_CUT_HEIGHT, MIN_CUT_HEIGHT } from '../renderer/cutHeight';
import { roofView } from '../renderer/roofMode';
import { useWatchStore } from '../store/useWatchStore';
import '../cutHeight.css';

export function CutHeight() {
  const { t } = useLingui();
  const stream = useWatchStore(s => s.cameraPreset === 'stream');
  const enabled = useWatchStore(s => roofView(s.roofMode, s.floorMode, s.directorEnabled, s.revealLower).cut);
  const height = useWatchStore(s => s.cutHeight);
  const change = useWatchStore(s => s.setCutHeight);
  const toggle = useWatchStore(s => s.toggleRoofCut);
  if (stream) return null;

  const label = t`剖切高度`;
  const caption = enabled ? t`关闭剖切` : t`开启剖切`;
  const reset = t`恢复默认剖切高度`;
  const value = height.toFixed(1) + ' m';
  const adjust = (delta: number) => change(Math.round(height * 10 + delta) / 10);
  return (
    <div className="cut-region">
      <div className="cut-height" role="group" aria-label={label}>
        <button type="button" className="cut-toggle" title={caption} aria-label={caption}
          aria-keyshortcuts="C" aria-pressed={enabled} onClick={toggle}>
          <ScanLine size={15} /><span>{t`剖切`}</span>
        </button>
        {enabled && <>
          <span className="cut-value">{value}</span>
          <button type="button" className="cut-step cut-up" aria-label={t`升高剖切面`}
            disabled={height >= MAX_CUT_HEIGHT} onClick={() => adjust(1)}>
            <ChevronUp size={15} /><Plus size={15} />
          </button>
          <input type="range" min={MIN_CUT_HEIGHT} max={MAX_CUT_HEIGHT} step={0.1} value={height}
            aria-label={label} aria-valuetext={value}
            onChange={e => change(e.currentTarget.valueAsNumber)} />
          <button type="button" className="cut-step cut-down" aria-label={t`降低剖切面`}
            disabled={height <= MIN_CUT_HEIGHT} onClick={() => adjust(-1)}>
            <ChevronDown size={15} /><Minus size={15} />
          </button>
          <button type="button" className="cut-reset" title={reset} aria-label={reset}
            disabled={height === DEFAULT_CUT_HEIGHT} onClick={() => change(DEFAULT_CUT_HEIGHT)}>
            <RotateCcw size={12} /><span>{DEFAULT_CUT_HEIGHT} m</span>
          </button>
        </>}
      </div>
    </div>
  );
}

import { useLingui } from '@lingui/react/macro';
import { GripHorizontal, KeyboardOff, X } from 'lucide-react';
import { useRef, useState } from 'react';
import { useWatchStore } from '../store/useWatchStore';
import './inputHud.css';

// Source 2 action bits (vendor/demoparser/parser/src/maps.rs BUTTONMAP).
// The labels are default bindings, not the player's physical key codes.
const keys = [
  ['W', 3], ['E', 5], ['R', 13],
  ['A', 9], ['S', 4], ['D', 10], ['F', 35],
  ['SHIFT', 16], ['CTRL', 2], ['SPACE', 1],
] as const;
const home = { x: 0, y: 100 };
const clamp = (value: number) => Math.max(0, Math.min(100, value));

export function InputHud() {
  const { t } = useLingui();
  const pov = useWatchStore(s => !!s.povId);
  const input = useWatchStore(s => {
    const id = s.povId ?? s.selectedPlayerId;
    if (!s.showInputs || !id) return null;
    const player = s.currentFrame?.players.find(p => p.id === id);
    return player?.alive ? player.buttons : null;
  });
  const toggle = useWatchStore(s => s.toggleInputs);
  // Percent of the available travel, so resizing the arena (including when
  // docking a video) keeps the whole panel within reach.
  const [position, move] = useState(home);
  const drag = useRef({ x: 0, y: 0 });
  if (input === null) return null;

  // A JS bitwise shift would truncate inspect (bit 35) to forward (bit 3).
  const down = (bit: number) => input != null && (Math.floor(input / 2 ** bit) & 1) !== 0;
  const close = t`关闭按键面板`;
  const reset = t`拖动面板，双击复位`;
  return <div className="input-bounds" data-pov={pov || undefined}>
    <aside className="input-hud" aria-label={t`选手操作（默认键位）`}
      style={{ left: position.x + '%', top: position.y + '%', transform: `translate(-${position.x}%, -${position.y}%)` }}
      onPointerDown={e => {
        if (!e.isPrimary || e.button !== 0) return;
        const node = e.currentTarget;
        const rect = node.getBoundingClientRect();
        drag.current = { x: e.clientX - rect.left, y: e.clientY - rect.top };
        node.setPointerCapture(e.pointerId);
      }}
      onPointerMove={e => {
        const node = e.currentTarget;
        if (!node.hasPointerCapture(e.pointerId)) return;
        const bounds = node.parentElement!.getBoundingClientRect();
        move({
          x: clamp(100 * (e.clientX - bounds.left - drag.current.x) / Math.max(1, bounds.width - node.offsetWidth)),
          y: clamp(100 * (e.clientY - bounds.top - drag.current.y) / Math.max(1, bounds.height - node.offsetHeight)),
        });
      }}
      onDoubleClick={() => move(home)}>
      <button className="input-grip" title={reset} aria-label={reset}
        onClick={e => { if (e.detail === 0) move(home); }}
        onKeyDown={e => {
          if (!e.key.startsWith('Arrow')) return;
          e.preventDefault();
          move(({ x, y }) => ({
            x: clamp(x + (e.key === 'ArrowRight' ? 5 : e.key === 'ArrowLeft' ? -5 : 0)),
            y: clamp(y + (e.key === 'ArrowDown' ? 5 : e.key === 'ArrowUp' ? -5 : 0)),
          }));
        }}>
        <GripHorizontal size={18} />
      </button>
      <button className="input-close" title={close} aria-label={close}
        onPointerDown={e => e.stopPropagation()} onClick={toggle}><X size={14} /></button>
      {input === undefined
        ? <span className="input-missing"><KeyboardOff size={15} />{t`未记录按键`}</span>
        : <>
          <div className="input-keys">
            {keys.map(([key, bit]) => <kbd key={key} data-down={down(bit)}>{key}</kbd>)}
          </div>
          <div className="input-mouse">
            <kbd aria-label={t`鼠标左键`} data-down={down(0)} />
            <kbd aria-label={t`鼠标右键`} data-down={down(11)} />
          </div>
        </>}
    </aside>
  </div>;
}

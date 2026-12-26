import { Bomb, Flame, Skull, Syringe } from 'lucide-react';
import { category } from '../renderer/itemKey';

// Silhouettes shared by the spectator HUD and event feed.
export function ItemIcon({ item }: { item: string }) {
  const kind = category(item);
  if (/molotov|inferno|incgrenade/.test(item)) return <Flame size={15} />;
  if (kind === 'c4') return <Bomb size={16} />;
  if (item === 'healthshot') return <Syringe size={16} />;
  if (/flash|decoy/.test(item)) return (
    <svg viewBox="0 0 16 20" width="14" height="18" fill="currentColor">
      <path fillRule="evenodd" d="M4 1h7l3 5v2l-4-5v2h1v2h1v12H3V7h1V5h1V3H4ZM5 9v3h1V9Zm4 0v3h1V9Zm-4 5v3h1v-3Zm4 0v3h1v-3Z" />
    </svg>
  );
  if (/smoke/.test(item)) return (
    <svg viewBox="0 0 16 20" width="14" height="18" fill="currentColor">
      <path d="M5 1h6l3 6v9h-1V7l-3-4v2l2 1v8H3V6l3-1V3H5ZM3 15h9v3l-2 1H5l-2-1Z" />
    </svg>
  );
  if (kind === 'throwable') return (
    <svg viewBox="0 0 18 20" width="15" height="17" fill="currentColor">
      <path d="M5 1h7l5 8v4l-2-4-4-6v3a7 7 0 1 1-5 0V3H5Z" />
    </svg>
  );
  if (kind === 'knife') return (
    <svg viewBox="0 0 32 14" width="27" height="13" fill="currentColor">
      <path d="M1 5h10V2h2v2l18-2q-4 7-18 7v3h-2V9H1Z" />
    </svg>
  );
  if (kind === 'pistol') return (
    <svg viewBox="0 0 22 16" width="21" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M2 1h18v5h-7l-2 4H8l-1 5H1l3-9H1Zm6 5v3h2l1-3Z" />
    </svg>
  );
  if (kind === 'sniper') return (
    <svg viewBox="0 0 40 15" width="38" height="15" fill="currentColor">
      <path d="M9 1h3v1h6V1h4v4h-4V4h-5v2h11v1h15v2H24v1h-5v3h-4v-3h-2l-2 4H8l1-4H6l-5 3V6h10V4H9Z" />
    </svg>
  );
  if (!kind) return <Skull size={14} />;
  if (kind === 'ak') return (
    <svg viewBox="0 0 40 16" width="38" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M1 6h7l2-2h4V3h6v1h3V3h5v1h3v2h4V3h1v3h3v2h-9v1h-6l2 3 3 2-2 2-4-2-3-5h-2l-4 2-1 4h-3l1-6H8l-7 4Zm13 2v2l3-1V8Z" />
    </svg>
  );
  if (kind === 'm4') return (
    <svg viewBox="0 0 43 16" width="40" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M1 5h10V4h2V1h9v3h4V3h5V1h1v4h10v2H32v1h-9l1 6h-4l-1-5h-5l-2 5H9l1-6H6l-5 4Zm14-2v1h5V3Zm-1 4v1h3V7Z" />
    </svg>
  );
  return (
    <svg viewBox="0 0 34 15" width="32" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M1 4h7v1h2V3h2v1h7V3h6V1h1v4h7v2h-8v1h-6l2 5-3 1-3-5h-3l-1 5H8l1-6H7l-6 3Zm11 2v2h3V6Z" />
    </svg>
  );
}

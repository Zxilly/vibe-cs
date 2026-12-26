import { Skull, Syringe } from 'lucide-react';
import { category } from '../renderer/itemKey';

// Silhouettes shared by the spectator HUD and event feed.
export function ItemIcon({ item }: { item: string }) {
  const kind = category(item);
  if (item === 'incgrenade') return (
    <svg viewBox="0 0 15 24" width="11" height="17" fill="currentColor">
      <path fillRule="evenodd" d="M4 1h6l4 6v8h-1V8l-4-5v2l3 1v16l-1 1H3l-1-1V6l3-1V3H4ZM7 8c-1 3-4 5-3 8a3 3 0 0 0 6 0q1-2-1-5l-1 2q0-4-1-5Zm-4 12h8v1H3Z" />
      <path d="M6 17q0-1 1-2l1 2a1 1 0 0 1-2 0Z" />
    </svg>
  );
  if (item === 'molotov' || item === 'inferno') return (
    <svg viewBox="0 0 18 24" width="12" height="17" fill="currentColor">
      <path d="M7 2h4v5c0 4 4 4 4 8v8H3v-8c0-4 4-4 4-8ZM8 2q1-4 7 0l2 4-5-3Z" />
    </svg>
  );
  if (kind === 'c4') return (
    <svg viewBox="0 0 32 20" width="23" height="15" fill="currentColor" aria-hidden="true">
      <path fillRule="evenodd" d="M1 4h30v14H1Zm4 3v7h8V7Zm13-1v2h10V6Zm0 4v2h2v-2Zm4 0v2h2v-2Zm4 0v2h2v-2Zm-8 4v2h2v-2Zm4 0v2h2v-2Zm4 0v2h2v-2Z" />
      <path d="M6 6C6 0 16 0 16 5M9 6C12 0 22 0 24 5M9 12v7" fill="none" stroke="currentColor" strokeWidth="1.5" />
    </svg>
  );
  if (item === 'healthshot') return <Syringe size={16} />;
  if (item === 'decoy') return (
    <svg viewBox="0 0 16 20" width="14" height="18" fill="currentColor">
      <path fillRule="evenodd" d="M4 1h7l3 5v2l-4-5v2h1v2h1v12H3V7h1V5h1V3H4ZM5 9v3h1V9Zm4 0v3h1V9Zm-4 5v3h1v-3Zm4 0v3h1v-3Z" />
    </svg>
  );
  if (item === 'flashbang') return (
    <svg viewBox="0 0 19 24" width="13" height="18" fill="currentColor">
      <path fillRule="evenodd" d="M6 1h6l5 5v7h-1V7l-5-4v3h2v16H5V6h2V3H6ZM7 9v4h1V9Zm3 0v4h1V9Zm-3 6v4h1v-4Zm3 0v4h1v-4Z" />
      <path d="M5 7 2 5l1 5-3 1 4 3-2 5 4-2 2 7 3-5 5 3-1-5 4-3-5-2 5-6-6 2v13H5Z" />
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
  if (item === 'knife_karambit' || item === 'knife_widowmaker') return (
    <svg viewBox="0 0 48 20" width="32" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M3 11a4 4 0 1 1 5-6Q18 0 26 5l2-3 3 4q12 3 15 13Q39 13 30 12l-4 2 1-4-4-1-2 2-3-2-2 1-3-2-4 1Q6 13 3 11ZM6 9a2 2 0 1 0-2-4 2 2 0 0 0 2 4Z"/>
    </svg>
  );
  if (item === 'knife_butterfly') return (
    <svg viewBox="0 0 60 14" width="36" height="12" fill="currentColor">
      <path fillRule="evenodd" d="M1 3q9-2 22 1h4l3-2 2 2Q40 1 50 4l9-1q-5 6-16 6l-10-1-3 2h-3Q8 7 2 11L0 8l22-1L1 6Zm24 2v2h2V5Zm5 0v2h2V5Z" />
    </svg>
  );
  if (kind === 'knife') return (
    <svg viewBox="0 0 32 14" width="27" height="13" fill="currentColor">
      <path d="M1 5h10V2h2v2l18-2q-4 7-18 7v3h-2V9H1Z" />
    </svg>
  );
  if (item === 'usp_silencer') return (
    <svg viewBox="0 0 42 18" width="32" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M4 1h3V0h2v1h13V0h2v2h17v3H24v2h-5l-2 4h-6l-1 6-8-1 3-8-2-1Zm8 6-1 3h5l1-3h-3l1 2-2-1Z"/>
    </svg>
  );
  if (item === 'taser') return (
    <svg viewBox="0 0 24 18" width="21" height="15" fill="currentColor">
      <path fillRule="evenodd" d="M3 2h2V1h15v2h3v5h-8l-2 3H9l-2 6H1l3-9L1 7Zm7 5-1 3h3l2-3Z" />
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
    <svg viewBox="0 0 94 30" width="38" height="14" fill="currentColor">
      <path fillRule="evenodd" d="M1 8 20 6l6-1h4l2-2h11V2h4v1h4l4 2h12V4h7l1 3h10l2-6h2v6h4v3h-8V9H75l-3 2h-5l-1 1-14-1-1 4 3 6 4 4-4 4q-9-6-10-16h-4l-2 3h-8l-5 8-5-2 4-9h-3L1 20Zm31 4-1 3h6l2-3h-5l1 2-2-1v-1Z" />
      <path d="M70 5h10l2 2H71ZM17 5l4-1 2 2Z"/>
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

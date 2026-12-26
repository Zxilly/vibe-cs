import { useEffect, useRef, useState } from 'react';

export function useMenu<T extends string>(hidden = false) {
  const ref = useRef<HTMLElement>(null);
  const [menu, setMenu] = useState<T | null>(null);

  useEffect(() => {
    if (!menu) return;
    if (hidden) {
      setMenu(null);
      return;
    }
    function dismiss(event: PointerEvent) {
      if (!ref.current?.contains(event.target as Node)) setMenu(null);
    }
    function escape(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.defaultPrevented) setMenu(null);
    }
    window.addEventListener('keydown', escape);
    window.addEventListener('pointerdown', dismiss);
    return () => {
      window.removeEventListener('keydown', escape);
      window.removeEventListener('pointerdown', dismiss);
    };
  }, [menu, hidden]);

  return { ref, menu, close: () => setMenu(null), toggle: (next: T) => setMenu(m => m === next ? null : next) };
}

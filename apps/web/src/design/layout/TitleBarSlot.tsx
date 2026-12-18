import { createContext, useContext, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

/**
 * The one window title bar row a focused route may fill. The shell provides
 * the slot element inside its draggable `<header>`; outside the shell (tests,
 * stories) the content renders in place.
 */
export const TitleBarSlotContext = createContext<HTMLElement | null>(null);

export function TitleBarPortal({ children }: { readonly children: ReactNode }) {
  const slot = useContext(TitleBarSlotContext);
  return slot === null ? children : createPortal(children, slot);
}

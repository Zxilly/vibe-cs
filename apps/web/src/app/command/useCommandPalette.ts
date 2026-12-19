/*
 * App shell — the Ctrl K / ⌘K binding and the palette's open state.
 *
 * The accelerator cannot live inside `CommandPalette` itself: the palette
 * renders nothing while closed (a requirement of `design/feedback/overlayFocus`,
 * which needs the panel in the DOM before it can move focus into it), so there
 * would be no mounted component left to hear the key that opens it. The state
 * therefore belongs to the shell, and this hook is what the shell holds.
 *
 * `AppShell` wires it to both entry points:
 *   <WindowTitleBar onOpenCommandPalette={openPalette} …/>
 *   <CommandPalette open={open} onClose={closePalette} navigate={navigate} />
 *
 * The binding toggles rather than only opening. Ctrl K is how the palette is
 * summoned, so it is also the reflex for dismissing it; Esc (handled inside the
 * overlay) remains the documented close, and the artboard prints it in the
 * header chip.
 */

import { useCallback, useEffect, useState } from 'react';

export interface CommandPaletteController {
  readonly open: boolean;
  readonly openPalette: () => void;
  readonly closePalette: () => void;
  readonly togglePalette: () => void;
}

export interface CommandPaletteHotkeyOptions {
  /**
   * Inside the focused Project Workspace (`/projects/:id`), Premiere's `Ctrl/Cmd+K`
   * belongs exclusively to "Split at Playhead" across every docked panel;
   * `Ctrl/Cmd+Shift+P` remains the keyboard chord for the Command Palette.
   */
  readonly studioMode?: boolean | undefined;
}

/**
 * True for `Ctrl/Cmd+Shift+P` everywhere, plus `Ctrl/Cmd+K` outside Studio mode.
 *
 * Shift and Alt are excluded on `Ctrl/Cmd+K`: `Ctrl+Shift+K` is Firefox's console
 * shortcut outside Studio and "Split All Tracks" inside Studio.
 */
export function isCommandPaletteHotkey(
  event: KeyboardEvent,
  options: CommandPaletteHotkeyOptions = {},
): boolean {
  if (event.isComposing || event.keyCode === 229) return false;
  if (!(event.ctrlKey || event.metaKey) || event.altKey) return false;
  const key = event.key.toLowerCase();
  if (event.shiftKey) return key === 'p';
  if (options.studioMode === true) return false;
  return key === 'k';
}

export function useCommandPalette(options: CommandPaletteHotkeyOptions = {}): CommandPaletteController {
  const [open, setOpen] = useState(false);
  const studioMode = options.studioMode === true;

  const openPalette = useCallback(() => {
    setOpen(true);
  }, []);
  const closePalette = useCallback(() => {
    setOpen(false);
  }, []);
  const togglePalette = useCallback(() => {
    setOpen((current) => !current);
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isCommandPaletteHotkey(event, { studioMode })) return;
      // A focused editor may already own Ctrl K: the Timeline binds it to
      // Premiere's Add Edit and calls preventDefault. That claim wins — a
      // navigation shortcut must never also cut a clip underneath the palette.
      if (event.defaultPrevented) return;
      // Chrome and Firefox both bind Ctrl K to their address bar's search mode.
      // The desktop build has no address bar, but `pnpm dev` in a browser does.
      event.preventDefault();
      setOpen((current) => !current);
    };

    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [studioMode]);

  return { open, openPalette, closePalette, togglePalette };
}

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { DropdownMenu as DropdownMenuPrimitive } from 'radix-ui';
import {
  ChartNoAxesCombined,
  Check,
  ChevronDown,
  Clapperboard,
  type LucideIcon,
} from 'lucide-react';
import type { ReactNode } from 'react';

import { MenuItem, cn, menuSurfaceVariants } from '../../design/primitives';
import type { WorkspaceMode } from './navigation';

export interface WorkspaceModeMenuProps {
  mode: WorkspaceMode;
  collapsed: boolean;
  showBrand?: boolean;
  onModeChange?: ((mode: WorkspaceMode) => void) | undefined;
}

/* The menu is a portalled floating layer, so it is sized by its content
   rather than by the rail it opens from: at the rail's width the two
   descriptions (「作品、剪辑单、录制与成品」) lost their last word to an
   ellipsis. It never grows past a panel width. */
const CONTENT_CLASS = cn(
  menuSurfaceVariants(),
  'z-30 w-max min-w-[var(--w-nav)] max-w-[var(--w-panel)] p-1.5',
);

export function WorkspaceModeMenu({ mode, collapsed, showBrand = true, onModeChange }: WorkspaceModeMenuProps) {
  const currentModeLabel = mode === 'edit' ? t`剪辑模式` : t`分析模式`;
  const ModeIcon = mode === 'edit' ? Clapperboard : ChartNoAxesCombined;

  return (
    <DropdownMenuPrimitive.Root modal={false}>
      <DropdownMenuPrimitive.Trigger
        type="button"
        aria-label={t`切换工作模式，当前：${currentModeLabel}`}
        data-workspace-mode-trigger
        className={cn(
          'flex h-full w-full items-center rounded-none text-text transition-colors focus-visible:-outline-offset-2 hover:bg-neutral-200 ' +
            'data-[state=open]:bg-neutral-200',
          collapsed ? 'justify-center gap-1 px-1.5' : 'gap-3 px-6',
        )}
      >
        {showBrand
          ? <img src="/favicon.svg" alt="" aria-hidden="true" className="size-6 flex-none" />
          : <ModeIcon className="size-4 flex-none" aria-hidden="true" />}
        {collapsed ? null : (
          <span className="min-w-0 flex-1 truncate text-left text-base font-medium">
            {currentModeLabel}
          </span>
        )}
        <ChevronDown size={13} strokeWidth={1.5} aria-hidden="true" className="flex-none text-neutral-600" />
      </DropdownMenuPrimitive.Trigger>

      <DropdownMenuPrimitive.Portal>
        <DropdownMenuPrimitive.Content
          align="start"
          sideOffset={4}
          aria-label={t`工作模式`}
          data-workspace-mode-menu
          className={CONTENT_CLASS}
        >
          <DropdownMenuPrimitive.Label className="px-3 py-1.5 font-heading text-xs tracking-caps text-neutral-600">
            <Trans>工作模式</Trans>
          </DropdownMenuPrimitive.Label>
          <DropdownMenuPrimitive.RadioGroup
            value={mode}
            onValueChange={(value) => {
              if (value === 'edit' || value === 'analysis') onModeChange?.(value);
            }}
          >
            <ModeItem
              value="edit"
              icon={Clapperboard}
              title={<Trans>剪辑模式</Trans>}
              description={<Trans>作品、时间轴、录制与成品</Trans>}
            />
            <ModeItem
              value="analysis"
              icon={ChartNoAxesCombined}
              title={<Trans>分析模式</Trans>}
              description={<Trans>比赛、选手、证据与回放</Trans>}
            />
          </DropdownMenuPrimitive.RadioGroup>
        </DropdownMenuPrimitive.Content>
      </DropdownMenuPrimitive.Portal>
    </DropdownMenuPrimitive.Root>
  );
}

function ModeItem({
  value,
  icon: Icon,
  title,
  description,
}: {
  value: WorkspaceMode;
  icon: LucideIcon;
  title: ReactNode;
  description: ReactNode;
}) {
  return (
    <MenuItem
      asChild
      className="grid h-auto min-h-[var(--h-row-evidence)] grid-cols-[auto_1fr_auto] rounded-sm px-3 whitespace-normal data-[state=checked]:text-accent-800"
    >
      <DropdownMenuPrimitive.RadioItem value={value}>
        <Icon size={16} strokeWidth={1.5} aria-hidden="true" className="text-accent-700" />
        <span className="flex min-w-0 flex-col gap-0.5">
          <span className="font-heading text-sm font-medium text-text">{title}</span>
          <span className="text-xs text-neutral-600">{description}</span>
        </span>
        <DropdownMenuPrimitive.ItemIndicator>
          <Check size={14} strokeWidth={1.5} aria-hidden="true" />
        </DropdownMenuPrimitive.ItemIndicator>
      </DropdownMenuPrimitive.RadioItem>
    </MenuItem>
  );
}

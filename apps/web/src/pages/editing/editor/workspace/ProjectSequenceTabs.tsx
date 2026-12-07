import { t } from '@lingui/core/macro';
import { X } from 'lucide-react';

import { Button, cn } from '../../../../design/primitives';
import type { Project } from '../../../../shared/desktop/dto';

export function ProjectSequenceTabs({ ids, activeId, projects, onOpen, onClose }: {
  readonly ids: readonly string[];
  readonly activeId: string;
  readonly projects: readonly Project[];
  readonly onOpen: (id: string) => void;
  readonly onClose: (id: string) => void;
}) {
  if (ids.length < 2) return null;
  const projectById = new Map(projects.map((project) => [project.id, project] as const));
  return (
    <nav className="flex h-8 flex-none items-end overflow-x-auto border-b border-divider bg-neutral-50 px-2" aria-label={t`打开的序列`}>
      {ids.map((id) => {
        const item = projectById.get(id);
        const active = id === activeId;
        return (
          <span key={id} className={cn(
            'flex h-7 min-w-28 max-w-56 items-center border-x border-t px-2 text-xs',
            active ? 'border-divider bg-bg font-semibold text-text' : 'border-transparent text-neutral-500 hover:bg-neutral-100',
          )}>
            <Button
              variant="ghost"
              size="xs"
              title={item?.name ?? id}
              className="h-full min-w-0 flex-1 justify-start rounded-none border-0 px-0 text-left text-inherit hover:not-disabled:bg-transparent active:not-disabled:bg-transparent"
              aria-current={active ? 'page' : undefined}
              onClick={() => onOpen(id)}
            >
              <span className="truncate">{item?.name ?? id}</span>
            </Button>
            <Button
              variant="ghost"
              size="xs"
              icon
              className="ml-1 rounded-sm hover:not-disabled:bg-neutral-200"
              aria-label={t`关闭序列 ${item?.name ?? id}`}
              onClick={() => onClose(id)}
            >
              <X className="size-3" aria-hidden="true" />
            </Button>
          </span>
        );
      })}
    </nav>
  );
}

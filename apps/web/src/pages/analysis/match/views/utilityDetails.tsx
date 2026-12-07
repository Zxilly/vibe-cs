import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { formatFixed, formatMoney } from './playersModel';
import {
  UTILITY_ITEM_LABEL,
  utilityItemKind,
  utilityItems,
  type EconomyRow,
  type UtilityRow,
} from './utilityModel';

/**
 * A sub-panel head. The artboard draws it at 32px; `--h-thead` (34) is the §3.4
 * token for a header strip above rows, which is the 2px fold `DataTable` already
 * signed off on, so no bare 32 is written down.
 */
function PanelHead({ children }: { readonly children: ReactNode }) {
  return (
    <div className="flex h-[var(--h-thead)] flex-none items-center border-b border-divider px-2.5 font-heading text-xs tracking-widest text-neutral-700">
      {children}
    </div>
  );
}

export interface PlayerUtilityDetailProps {
  readonly row: UtilityRow;
  readonly damageAvailable: boolean;
  readonly flashAvailable: boolean;
}

/** One player's utility account: the counted items, then the measured effects. */
export function PlayerUtilityDetail({
  row,
  damageAvailable,
  flashAvailable,
}: PlayerUtilityDetailProps) {
  const { i18n } = useLingui();
  const items = utilityItems(row);
  const most = items.reduce((maximum, item) => Math.max(maximum, item.count), 0);

  return (
    <div data-utility-detail={row.playerId} className="flex flex-col gap-3.5">
      <dl className="grid grid-cols-2 gap-px border border-divider bg-divider">
        <DetailCell label={<Trans>投出</Trans>} value={formatFixed(row.throws, 0)} />
        <DetailCell label={<Trans>生效</Trans>} value={formatFixed(row.detonations, 0)} />
        {damageAvailable ? (
          <DetailCell label={<Trans>道具伤害</Trans>} value={formatFixed(row.damage, 0)} />
        ) : null}
        {flashAvailable ? (
          <DetailCell label={<Trans>致盲人次</Trans>} value={formatFixed(row.flashEvents, 0)} />
        ) : null}
      </dl>

      <section className="border border-divider">
        <PanelHead>
          <Trans>投掷物构成</Trans>
        </PanelHead>
        {items.length === 0 ? (
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>这一场没有记到他投出的道具。</Trans>
          </p>
        ) : (
          <ul className="flex list-none flex-col gap-2.5 p-2.5 text-sm">
            {items.map((item) => {
              const kind = utilityItemKind(item.name);
              const share = most <= 0 ? 0 : Math.round((item.count / most) * 100);
              return (
                <li key={item.name}>
                  <div className="mb-1 flex items-baseline justify-between gap-2">
                    <span className="min-w-0 truncate">
                      {kind === null ? item.name : i18n._(UTILITY_ITEM_LABEL[kind])}
                    </span>
                    <span className="flex-none font-mono text-xs">{formatFixed(item.count, 0)}</span>
                  </div>
                  {/* Redundant with the count beside it; a computed width, so an
                      inline style rather than a Tailwind arbitrary value. */}
                  <div aria-hidden="true" className="h-2 bg-neutral-200">
                    <div className="h-2 bg-accent" style={{ width: `${String(share)}%` }} />
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </div>
  );
}

export interface RoundEconomyDetailProps {
  readonly row: EconomyRow;
  readonly spendAvailable: boolean;
}

/** One round's purchases, by side. */
export function RoundEconomyDetail({ row, spendAvailable }: RoundEconomyDetailProps) {
  return (
    <div data-economy-detail={row.round} className="flex flex-col gap-3.5">
      {row.sides.map((side) => (
        <section key={side.side} className="border border-divider">
          <PanelHead>{side.side}</PanelHead>
          <dl className="grid grid-cols-2 gap-px bg-divider">
            <DetailCell label={<Trans>购买条数</Trans>} value={formatFixed(side.purchaseCount, 0)} />
            {spendAvailable ? (
              <DetailCell label={<Trans>花费</Trans>} value={formatMoney(side.spend)} />
            ) : null}
          </dl>
          {side.items.length === 0 ? null : (
            <p className="px-2.5 py-2.5 text-base leading-normal text-neutral-700">
              {side.items.map((item) => `${item.name} ${String(item.count)}`).join(' · ')}
            </p>
          )}
        </section>
      ))}
      {row.unattributed === 0 ? null : (
        <p className="text-base leading-normal text-neutral-600">
          <Trans>还有 {row.unattributed} 条购买事件没有带阵营，无法归属到任何一方。</Trans>
        </p>
      )}
    </div>
  );
}

function DetailCell({ label, value }: { readonly label: ReactNode; readonly value: string }) {
  return (
    <div className="bg-bg px-3 py-2.5">
      <dt className="text-xs text-neutral-600">{label}</dt>
      <dd className="font-mono text-lg tabular-nums">{value}</dd>
    </div>
  );
}

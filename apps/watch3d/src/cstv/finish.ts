import { finishes } from './finishCatalog.ts';

export function weaponFinish(weaponDefIndex: number | undefined, paintKit: number | undefined, locale: string) {
  if (!weaponDefIndex || !paintKit) return;
  const finish = finishes[weaponDefIndex + '/' + paintKit];
  if (finish) return { name: finish[locale.startsWith('zh') ? 1 : 0], color: finish[2] };
}

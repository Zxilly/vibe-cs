export function partitionPoint<T>(values: readonly T[], precedes: (value: T) => boolean): number {
  let lo = 0;
  let hi = values.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (precedes(values[mid]!)) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export function visitTickRange<T extends { readonly tick: number }>(
  values: readonly T[],
  start: number,
  end: number,
  visit: (value: T) => void,
): void {
  const first = partitionPoint(values, (value) => value.tick < start);
  for (let i = first; i < values.length && values[i]!.tick <= end; i += 1) {
    visit(values[i]!);
  }
}

/*
 * `markup` project — 「02 Demo 资料库」 as it renders.
 *
 * Four things are asserted here and nowhere else:
 *
 *   1. the frame the artboard draws — Page + Toolbar + filter strip + table +
 *      Inspector — is really assembled from `design/**`, not re-implemented
 *   2. the three states are all reachable and none of them invents data (no
 *      percentage, no progress bar, no fabricated count)
 *   3. the two §7 views, table and card, both come off the same address
 *
 * Nothing here touches IPC: the bridge is an empty stub and the rows arrive by
 * seeding the cache, which is the only way a `renderToStaticMarkup` tree can
 * hold data at all (no effect runs, so no query fetches).
 */

import { describe, expect, it } from 'vitest';

import {
  FOLD_CONTENT_WIDTH_WITH_DOCKED_INSPECTOR_PX,
  LIBRARY_MATCH_COUNT,
} from '../../../domain/densityFixtures';
import {
  CONFIG_FIXTURE,
  DEMO_FIXTURE,
  METADATA_FIXTURE,
  TAG_FIXTURE,
  WATCH_FIXTURE,
  demoPage,
  makeDemo,
  renderLibraryMarkup,
} from './test/renderLibrary';

/**
 * A percentage in rendered *text*. Class names carry `color-mix(… 18%)` and a
 * skeleton bar carries `width:88%`, so a bare `toContain('%')` would fail on
 * styling rather than on invented progress.
 */
const TEXT_PERCENTAGE = />[^<]*\d+\s*%/u;

const ONLINE = {
  demos: demoPage([DEMO_FIXTURE]),
  watch: WATCH_FIXTURE,
  tags: [TAG_FIXTURE],
  config: CONFIG_FIXTURE,
} as const;

describe('the frame', () => {
  const html = renderLibraryMarkup({ seed: ONLINE });

  it('is the design system’s Page, with all four slots in use', () => {
    expect(html).toContain('data-page=');
    expect(html).toContain('data-page-toolbar');
    expect(html).toContain('data-page-bar');
    expect(html).toContain('data-page-body');
  });

  it('carries the artboard’s title and its 「248 场 · 3 个监听目录」 meta line', () => {
    expect(html).toContain('data-toolbar-title="true"');
    expect(html).toContain('Demo 资料库');
    expect(html).toContain('1 场');
    expect(html).toContain('3 个监听目录');
  });

  it('keeps 导入 Demo in the Toolbar’s primary slot, which never folds (§8)', () => {
    const primary = html.slice(html.indexOf('data-toolbar-primary'));
    expect(primary).toContain('导入 Demo');
  });

  it('draws the filter strip with all four dropdowns and the two right-hand links', () => {
    expect(html).toContain('data-library-filters');
    expect(html).toContain('地图');
    expect(html).toContain('状态');
    // The platform chip is 平台, not the table column's 来源: one is
    // `match_source`, the other is how the file arrived.
    expect(html).toContain('aria-label="平台"');
    expect(html).not.toContain('：全部');
    expect(html).toContain('标签');
    expect(html).toContain('列配置');
    expect(html).toContain('导出元数据');
  });

  it('keeps the search box from being squeezed by the right-hand buttons', () => {
    const strip = html.slice(html.indexOf('data-library-filters'), html.indexOf('data-page-body'));
    // A floor and a ceiling on the search box, and no second `flex-1` spacer
    // to split the slack with it — the right-hand buttons sit on `ml-auto`.
    expect(strip).toContain('min-w-[var(--w-subnav)]');
    expect(strip).toContain('max-w-[var(--w-panel)]');
    expect(strip).not.toContain('<div class="flex-1" aria-hidden="true"></div>');
    expect(strip).toContain('ml-auto');
  });

  it('lists the whole map catalogue in the 地图 chip, not the maps of this page', () => {
    const catalogue = renderLibraryMarkup({
      at: '/library?map=de_mirage',
      seed: { ...ONLINE, maps: ['de_ancient', 'de_inferno', 'de_mirage'] },
    });
    // The chip names the current map in readable form; the menu itself only
    // opens on a press, so the catalogue is asserted through the interaction test.
    expect(catalogue).toContain('地图：Mirage');
  });

  it('docks the Inspector rather than re-implementing one', () => {
    expect(html).toContain('data-inspector="docked"');
    expect(html).toContain('比赛详情');
  });
});

describe('the table', () => {
  const html = renderLibraryMarkup({ seed: ONLINE });

  it('renders the row with the artboard’s own cell formats', () => {
    expect(html).toContain('Aurora vs Meridian');
    expect(html).toContain('Mirage');
    expect(html).toContain('08-14 20:11');
    expect(html).toContain('41:02');
  });

  it('offers a checkbox column but no select-all, because the selection is capped', () => {
    // `DataTable` drops the header box when `selectionLimit` is set — a
    // select-all contradicts 「上限 12 场」.
    expect(html).toContain('选择 Aurora vs Meridian');
    expect(html).not.toContain('全选本页');
  });

  it('prints the server’s total in the pager, not the length of this page', () => {
    const html248 = renderLibraryMarkup({
      seed: {
        ...ONLINE,
        demos: demoPage(Array.from({ length: 20 }, (_, index) => makeDemo(index)), 248),
      },
    });
    expect(html248).toContain('共 248 条');
    // The failure this guards against is printing 「共 20 条」 — the length of
    // what arrived — which is §10.3's silent truncation with a number on it.
    expect(html248).not.toContain('共 20 条');
  });

  it('takes an analysed row to its workspace', () => {
    expect(html).toContain('href="/match/demo-a"');
    expect(html).toContain('打开');
  });

  it('names the full match on the truncated identity cell', () => {
    // `TableCell`'s contract for `truncate`: the clipped text is readable on
    // hover through `title`.
    expect(html).toContain('title="Aurora vs Meridian"');
  });

  it('gives 地图 and 来源 a column width, so headers stay put across result sets', () => {
    const empty = renderLibraryMarkup({ seed: { ...ONLINE, demos: demoPage([]) } });
    for (const page of [html, empty]) {
      expect(page).toContain('min-width:136px');
      expect(page).toContain('<col style="width:76px"');
      expect(page).toContain('<col style="width:92px"');
      expect(page).toContain('<col style="width:72px"');
      expect(page).toContain('min-width:76px');
    }
  });

  it('marks 「已就绪」 with the same status dot and words the card and the Inspector use', () => {
    const table = html.slice(html.indexOf('<table'), html.indexOf('</table>'));
    const cell = table.slice(table.lastIndexOf('<span data-status', table.indexOf('已就绪')), table.indexOf('已就绪'));
    expect(cell).toContain('data-status="ok"');
    expect(cell).toContain('rounded-full');
    expect(cell).toContain('bg-ok-surface');
    expect(cell).toContain('bg-ok');
    expect(cell).not.toContain('bg-accent-100');
  });

  it('renders tinted status pills with a spinner for analyzing demos', () => {
    const mixed = renderLibraryMarkup({
      seed: {
        ...ONLINE,
        demos: demoPage([
          makeDemo(0, { lifecycle_status: 'analyzing' }),
          makeDemo(1, { lifecycle_status: 'failed' }),
        ]),
      },
    });
    const table = mixed.slice(mixed.indexOf('<table'), mixed.indexOf('</table>'));
    const runningPill = table.slice(
      table.lastIndexOf('<span data-status', table.indexOf('分析中')),
      table.indexOf('分析中'),
    );
    expect(runningPill).toContain('data-status="running"');
    expect(runningPill).toContain('animate-spin');
    expect(runningPill).toContain('bg-accent-100');

    const failPill = table.slice(
      table.lastIndexOf('<span data-status', table.indexOf('索引失败')),
      table.indexOf('索引失败'),
    );
    expect(failPill).toContain('data-status="fail"');
    expect(failPill).toContain('bg-fail-surface');
  });
});

describe('the states', () => {
  it('loads with a skeleton, omits misleading zero counts in meta, and invents no percentage', () => {
    const html = renderLibraryMarkup({ seed: {} });
    expect(html).toContain('正在读取资料库');
    expect(html).not.toContain('0 场');
    expect(html).not.toContain('0 个监听目录');
    // A percentage in *text*, not in a class or a skeleton bar's width — the
    // rule is 「有真实分母时才用进度条，否则只给阶段名」.
    expect(html).not.toMatch(TEXT_PERCENTAGE);
    expect(html).not.toContain('role="progressbar"');
  });

  it('loads the card view with six card skeletons and a visible status caption', () => {
    const html = renderLibraryMarkup({ at: '/library?view=card', seed: {} });
    expect(html).toContain('data-library-cards-loading="true"');
    expect(html).toContain('role="status"');
    expect(html).toContain('正在读取资料库');
    expect(html.match(/data-demo-card-skeleton=/gu)).toHaveLength(6);
    expect(html).not.toMatch(TEXT_PERCENTAGE);
  });

  it('offers a way to fill an empty library', () => {
    const html = renderLibraryMarkup({ seed: { ...ONLINE, demos: demoPage([]) } });
    expect(html).toContain('还没有比赛');
    expect(html).toContain('导入 Demo');
    expect(html).toContain('添加目录');
  });

  it('says 「没有匹配的比赛」 — not 「还没有比赛」 — when a filter is what emptied it', () => {
    const html = renderLibraryMarkup({
      at: '/library?q=nothing',
      seed: { ...ONLINE, demos: demoPage([]) },
    });
    expect(html).toContain('没有匹配的比赛');
    // The library's own words: its rows are matches, and it has no time range
    // to widen — the 证据检索 preset copy must not leak in.
    expect(html).not.toContain('没有命中的证据');
    expect(html).not.toContain('放宽时间范围');
    expect(html).toContain('清空地图、状态、平台、标签筛选');
    expect(html).toContain('清空条件');
  });
});

describe('the card view', () => {
  const html = renderLibraryMarkup({ at: '/library?view=card', seed: ONLINE });

  it('is what ?view=card selects', () => {
    expect(html).toContain('data-library-cards');
    expect(html).not.toContain('data-library-table');
  });

  it('shows what the wire has and does not fake a highlight count', () => {
    expect(html).toContain('13 : 11');
    expect(html).toContain('24 回合');
    expect(html).not.toContain('条高光');
    expect(html).not.toMatch(TEXT_PERCENTAGE);
  });
});

describe('the Inspector', () => {
  const html = renderLibraryMarkup({
    at: '/library',
    seed: { ...ONLINE, detail: DEMO_FIXTURE, metadata: METADATA_FIXTURE },
  });

  it('invites a selection rather than showing an empty shell', () => {
    expect(html).toContain('在左侧选一场比赛');
  });

  it('never claims a file size or a checksum the wire does not carry', () => {
    expect(html).not.toContain('大小');
    expect(html).not.toContain('校验');
  });
});

describe('density (§10.3)', () => {
  it('pages the real corpus into 20 rows and prints the whole count in the footer', () => {
    // `LIBRARY_MATCH_COUNT` is 「02 Demo 资料库」's own 「248 场」, recorded with
    // its provenance in `domain/densityFixtures.ts` — the count §10.3 measured
    // the unpaged table at 10 416px with.
    const html = renderLibraryMarkup({
      seed: {
        ...ONLINE,
        demos: demoPage(
          Array.from({ length: 20 }, (_, index) => makeDemo(index)),
          LIBRARY_MATCH_COUNT,
        ),
      },
    });

    expect(html.match(/data-row-id=/gu)).toHaveLength(20);
    expect(html).toContain(`共 ${String(LIBRARY_MATCH_COUNT)} 条`);
    expect(html).toContain('第 1–20 条');
  });

  it('leaves the docked Inspector out of the fold, where 9 columns share 616px', () => {
    // §8 rule 2 and §10.3's arithmetic: 996 − 380 = 616, ~68px a column. The
    // page never renders that arrangement — below the breakpoint the Inspector
    // is a strip and the table gets the whole 996 — and the interaction test
    // proves the switch. This pins the number the decision rests on.
    expect(FOLD_CONTENT_WIDTH_WITH_DOCKED_INSPECTOR_PX).toBe(616);
  });

  it('scrolls the table inside its own box, never on the body', () => {
    const html = renderLibraryMarkup({ seed: ONLINE });
    // `DataTable`'s own `overflow-auto` box; §10.3 rule 1 是横向滚动必须发生在
    // 容器内部.
    expect(html).toContain('overflow-auto');
    expect(html).toContain('data-library-filters');
    expect(html.slice(html.indexOf('data-library-filters'))).toContain('flex-wrap');
  });

  it('truncates the identity column instead of letting a long name push 状态 out', () => {
    const html = renderLibraryMarkup({
      seed: {
        ...ONLINE,
        demos: demoPage([
          makeDemo(0, { display_name: 'Aurora vs Meridian · 一个长到必须截断的比赛名'.repeat(4) }),
        ]),
      },
    });
    expect(html).toContain('truncate');
  });
});

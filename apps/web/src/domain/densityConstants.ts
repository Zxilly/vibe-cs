/*
 * Domain layer, 2 of 3 — the real data volumes, written down once.
 *
 * Phase 2's exit condition (spec §9 risk 6) is 「用真实数据量在 1100×700 复核」.
 * Four agents wrote `match/`, `map/`, `media/` and `task/` against artboard-sized
 * samples — two evidence rows, four clips, twenty-four rounds. This file is the
 * other half of that sentence: the counts a real session produces, each one
 * carrying where it came from, so a density test asserts against a number
 * somebody can argue with rather than against a number somebody invented.
 *
 * ── Provenance tags ────────────────────────────────────────────────────────
 *
 * Every constant below is tagged in its comment with exactly one of:
 *
 *   [画板]   printed on an artboard. `design-reference.html`, quoted verbatim,
 *            with the screen it appears on.
 *   [规则]   a CS2 rule or a Valve artefact property. Not negotiable, not ours.
 *   [推导]   arithmetic on top of a [画板] or [规则] number, with the arithmetic
 *            written out.
 *   [猜测]   nobody has measured this. It is a plausible ceiling chosen so a
 *            density test has something to push against, and it is marked so
 *            that a later measurement replaces it instead of agreeing with it.
 *
 * ── Not a component fixture ────────────────────────────────────────────────
 *
 * Nothing here is imported by a component, and nothing here goes through a
 * Lingui macro: `lingui.config.ts` excludes `*.test.*` and `**\/test\/**` from
 * extraction but not this path, so a macro here would push fixture copy into the
 * shipped catalogue. Every string is a plain literal, which renders as itself in
 * any `ReactNode` slot. The same rule `match/matchFixtures.testing.ts` follows.
 */

/* ── the window ──────────────────────────────────────────────────────────── */

/**
 * [画板] The 「補齊 · 壳层规格」 artboard is drawn at 1100 × 700 and spec §8 names
 * the same number as the single shell breakpoint. `design/layout/collapse.ts`
 * holds it as `COLLAPSE_BREAKPOINT_PX`; it is repeated here so a fixture module
 * that a node test imports does not have to pull in a React hook file.
 */
export const FOLD_WIDTH_PX = 1100;

/**
 * [推导] What is left for page content at the fold, from
 * `match/roundTimelineLayout.ts`'s own derivation:
 *
 *     1100 window − 56 collapsed icon rail (--w-nav-collapsed)
 *          − 48 page gutters (24 each side)  =  996
 *
 * The Inspector is a drawer at this width (§8 rule 2), so it takes nothing.
 */
export const FOLD_CONTENT_WIDTH_PX = 996;

/**
 * [推导] The same subtraction with a docked 380px Inspector still in place
 * (`--w-inspector`): 996 − 380 = 616. This is *not* what §8 asks for — rule 2
 * says the Inspector folds — and it exists so a test can show what the unfolded
 * arrangement would cost.
 */
export const FOLD_CONTENT_WIDTH_WITH_DOCKED_INSPECTOR_PX = 616;

/* ── one match ───────────────────────────────────────────────────────────── */

/**
 * [规则] + [画板] MR12: first to 13, so regulation is at most 24 rounds. 「03
 * 比赛工作区」 prints 「24 回合」 and 「04」 prints 「回合 21 / 24」.
 */
export const REGULATION_ROUNDS = 24;

/**
 * [规则] CS2's default overtime is MR3 — six more rounds, first to 4 — added at
 * 12:12. 24 + 6 = 30, which is the count the brief names as the one that has to
 * fit at the fold.
 */
export const OVERTIME_ROUNDS = 30;

/**
 * [推导] Overtime repeats until somebody wins it. `roundTimelineLayout.ts` was
 * written against 「a long one runs past 50」 and its worst case is 58, i.e. five
 * overtimes plus one round of a sixth (24 + 5×6 + 4). Kept identical so the
 * strip's own arithmetic and this file cannot drift.
 */
export const LONG_OVERTIME_ROUNDS = 58;

/** [规则] 5v5. The ceiling on how many players a focus set can name. */
export const MATCH_ROSTER_SIZE = 10;

/**
 * [推导] Halves plus overtimes, as `Scoreboard` draws them: 上半 · 下半 for
 * regulation, one more per overtime. A match that reaches `LONG_OVERTIME_ROUNDS`
 * has 2 + 5 = 7 of them, but the common long case is 2 + 2.
 */
export const PERIODS_WITH_OVERTIME = 4;

/* ── evidence ────────────────────────────────────────────────────────────── */

/**
 * [画板] 「05 证据检索」 header: 「248 场比赛 · 1 284 632 条规范化证据」. Divided
 * out that is 5180 normalised facts per match — every tick-stamped event of
 * every kind, which is the corpus a query runs against, not a list anybody
 * scrolls.
 */
export const NORMALIZED_EVIDENCE_TOTAL = 1_284_632;

/** [画板] 「05 证据检索」: 「命中 47 条 · 排序：时间倒序」. One query's result set. */
export const EVIDENCE_SEARCH_HITS = 47;

/**
 * [猜测] The brief states the per-match evidence a workspace panel lists as
 * 60–200. It is consistent with the artboards — 「13 条首杀证据」, 「18 条高光证据」,
 * 「3 条比赛证据」 are all single-filter subsets of one match — but no artboard
 * prints the unfiltered per-match figure, so the upper end is a stated ceiling
 * and not a measurement.
 */
export const EVIDENCE_PER_MATCH_MIN = 60;
export const EVIDENCE_PER_MATCH_MAX = 200;

/** [画板] 「03 比赛工作区 · 高光列表」 filter row: 「全部 18」. */
export const HIGHLIGHTS_PER_MATCH = 18;

/* ── the library and the directory ───────────────────────────────────────── */

/** [画板] 「02 Demo 资料库」: 「248 场 · 3 个监听目录」; 「05」 and 「06」 repeat 248. */
export const LIBRARY_MATCH_COUNT = 248;

/** [画板] 「02 Demo 资料库」: 「3 个监听目录」. */
export const WATCHED_FOLDER_COUNT = 3;

/**
 * [画板] 「06 玩家目录」: 「312 名选手 · 来自 248 场已分析比赛」.
 *
 * The brief asks for 「40+ 人」; 312 is the artboard's own number and is the one
 * used, because 40 would let a table pass a density test that 312 fails. 40 is
 * the right order for a *roster* view, which is `MATCH_ROSTER_SIZE` × a handful
 * of matches, not for the directory.
 */
export const PLAYER_DIRECTORY_COUNT = 312;

/* ── tasks and outputs ───────────────────────────────────────────────────── */

/**
 * [画板] 「12 设置与诊断 · 保留多久」 is a segmented control whose checked option is
 * 「最近 50 条」. That is the retention default, so it is also the size of the
 * task record list a default install ever shows.
 */
export const TASK_RECORD_COUNT = 50;

/**
 * [猜测] The brief says 3–5 tasks run at once; the top of that range is used.
 * The artboards draw at most two simultaneously (「01 工作台首页」), so this is a
 * stated ceiling rather than an observation.
 */
export const CONCURRENT_TASK_COUNT = 5;

/** [画板] 「11 输出与任务记录」 header: 「34 个输出 · 218 GB 可用」. */
export const OUTPUT_COUNT = 34;

/**
 * [推导] A recording pipeline logs one line per stage per clip: six stages
 * (`recordingStages()` — 启动 · 跳转 · 采集 · 稳定 · 编码 · 发布) over a
 * 20-clip run is 120 lines. Marked derived rather than observed because no
 * artboard draws a full log; 「补齐 · 规范与状态」 draws five lines of one.
 */
export const STAGE_LOG_ENTRY_COUNT = 120;

/* ── the montage ─────────────────────────────────────────────────────────── */

/** [画板] 「09 快速合辑」 header: 「5 段素材 · 2 分 04 秒 · 上次保存 3 分钟前」. */
export const MONTAGE_CLIP_COUNT = 5;

/**
 * [猜测] A per-round highlight reel of one match. `HIGHLIGHTS_PER_MATCH` is 18
 * and a user who keeps every one of them plus a few from elsewhere lands near
 * 24; nothing measures this.
 */
export const MONTAGE_CLIP_COUNT_MAX = 24;

/** [画板] 「09 快速合辑」: 「2 分 04 秒」 = 124 seconds. */
export const MONTAGE_DURATION_SECONDS = 124;

/**
 * [推导] One thumbnail every two seconds of `MONTAGE_DURATION_SECONDS` is 62
 * cells. The interval is the choice; two seconds is what makes a 132px cell
 * (`--w-track-head`) about one screen-width per minute of footage.
 */
export const FILM_FRAME_COUNT = 62;

/* ── the map ─────────────────────────────────────────────────────────────── */

/**
 * [推导] `map/MapCanvas.tsx`'s own budget: 「heat up to ~10⁴ raw points」, which
 * matches the brief's 「热力图上万个点」. 12 000 is one cross-match death map —
 * 「覆盖 12 场比赛」 on 「04」's legend — at ~1000 deaths a match.
 */
export const HEAT_SAMPLE_COUNT = 12_000;

/**
 * [推导] Ten players × 24 rounds = 240 tracks, which is the brief's 「几百条
 * 折线」 for a whole-match path view.
 */
export const PLAYER_PATH_COUNT = 240;

/**
 * [推导] `map/PathLayer.tsx` is written against 「a 600-sample track」. At the
 * artboard's 「采样 64 tick」 that is a little under ten seconds of a round; a
 * whole round at that rate would be ~7000, which is why the page downsamples
 * before it gets here and why 600 is the number the layer names.
 */
export const PATH_SAMPLE_COUNT = 600;

/**
 * [推导] 24 rounds × 8 kills is 192; rounded to 190. 「04」 draws four duels and
 * states no total, so the multiplier is the assumption — a 5v5 round ends with
 * between five and ten deaths.
 */
export const ENGAGEMENT_COUNT = 190;

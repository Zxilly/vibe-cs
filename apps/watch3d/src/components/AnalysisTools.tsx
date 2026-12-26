import { useEffect, useId, useRef, useState } from 'react';
import { useLingui } from '@lingui/react/macro';
import { Camera, Copy, Crosshair, FileUp, MoveRight, PanelTopClose, PanelTopOpen, Route, Search, Spline, Tag, X } from 'lucide-react';
import { recentMoments, searchAnalysis } from '../cstv/moments';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import { useWatchStore } from '../store/useWatchStore';
import { countdown } from '../sync/timecode';
import { ObserverScore } from './ObserverScore';
import type { SandboxFrame } from '../types/sandbox';
import '../analysis.css';

interface AnalysisProps {
  timeline: FrameTimeline;
  seek: (seconds: number) => void;
  snapshot: () => HTMLCanvasElement | null;
  clean: boolean;
  toggleClean: () => void;
}

function PlayerSearch({ frame, timeline, seek, clean, toggleClean }: Omit<AnalysisProps, 'snapshot'> & { frame: SandboxFrame }) {
  const { t } = useLingui();
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const selectedId = useWatchStore(s => s.selectedPlayerId);
  const select = useWatchStore(s => s.selectPlayer);
  const selected = frame.players.find(p => p.id === selectedId);
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const [items, setItems] = useState<ReturnType<typeof recentMoments> | null>(null);
  const rows = items ? searchAnalysis(frame.players, items.filter(m => m.time >= (timeline.first?.matchTimeSec ?? 0)
    && m.time <= frame.matchTimeSec), query) : [];
  const current = rows[active];

  useEffect(() => {
    const focus = (e: KeyboardEvent) => {
      if (e.key !== '/' || e.ctrlKey || e.altKey || e.metaKey || e.defaultPrevented ||
          (e.target instanceof HTMLElement && (e.target.matches('input:not([type=range]), textarea, select') || e.target.isContentEditable))) return;
      if (clean && useWatchStore.getState().povId) {
        e.preventDefault();
        toggleClean();
        requestAnimationFrame(() => input.current?.focus());
        return;
      }
      if (!input.current?.checkVisibility({ visibilityProperty: true })) return;
      e.preventDefault();
      input.current.focus();
    };
    window.addEventListener('keydown', focus);
    return () => window.removeEventListener('keydown', focus);
  }, [clean, toggleClean]);

  function choose(row: (typeof rows)[number]) {
    if (row.kind === 'player') select(row.player.id);
    else {
      if (row.kill) {
        const attacker = timeline.atTime(row.time)?.players.find(p => p.name === row.kill?.attackerName);
        select(attacker?.id ?? null);
      }
      seek(row.kill ? Math.max(timeline.first?.matchTimeSec ?? 0, row.time - 3) : row.time);
    }
    input.current?.blur();
  }

  return <div className="tactical-search">
    <Search size={15} />
    <input ref={input} type="text" role="combobox" autoComplete="off" spellCheck={false}
      aria-label={t`搜索选手、回合或击杀`} aria-expanded={!!items} aria-controls={items ? id : undefined}
      aria-activedescendant={current ? id + active : undefined} aria-keyshortcuts="/"
      placeholder={selectedId && !items ? '' : t`搜索选手、回合或击杀`}
      value={query} onChange={e => {
        setQuery(e.target.value);
        setActive(0);
        document.getElementById(id)?.scrollTo(0, 0);
      }}
      onFocus={() => { setItems(recentMoments(timeline, frame.matchTimeSec)); setActive(0); }}
      onBlur={() => { setItems(null); setQuery(''); }}
      onKeyDown={e => {
        if (e.nativeEvent.isComposing) return;
        if (e.key === 'Escape') input.current?.blur();
        else if (e.key === 'Enter' && current) choose(current);
        else if ((e.key === 'ArrowUp' || e.key === 'ArrowDown') && rows.length) {
          const next = (active + (e.key === 'ArrowUp' ? -1 : 1) + rows.length) % rows.length;
          setActive(next);
          document.getElementById(id + next)?.scrollIntoView({ block: 'nearest' });
        } else return;
        e.preventDefault();
      }} />
    {!items && (selectedId ? <>
      <span className="tactical-selection">
        {selected && <i data-team={selected.team} />}
        <strong>{selected?.name || t`选手暂离`}</strong>
        {selected && <small>{selected.alive ? selected.health + ' HP' : t`已阵亡`}</small>}
      </span>
      <button type="button" aria-label={t`取消选中`} onClick={() => select(null)}><X size={15} /></button>
    </> : <kbd>/</kbd>)}
    {items && <div role="listbox" id={id} aria-label={t`选手和已播放片段`} className="tactical-results">
      {!rows.length && <p>{t`当前缓存中没有匹配项`}</p>}
      {rows.map((row, index) => (
        <div key={index} id={id + index} role="option" aria-selected={index === active}
          onMouseDown={e => e.preventDefault()} onClick={() => choose(row)}>
          {row.kind === 'player' ? <>
            <i data-team={row.player.team} /><strong>{row.player.name}</strong>
            <small>{row.player.alive ? row.player.health + ' HP' : t`已阵亡`}</small>
          </> : <>
            <small>R{row.round}</small>
            {row.kill ? <>
              <strong>{row.kill.attackerName}</strong><MoveRight size={14} />
              <span>{row.kill.victimName}</span><small>{row.kill.weapon}</small>
            </> : <strong>{t`回合开始`}</strong>}
          </>}
        </div>
      ))}
    </div>}
  </div>;
}

function Snapshot({ snapshot }: Pick<AnalysisProps, 'snapshot'>) {
  const { t } = useLingui();
  const ready = useWatchStore(s => !s.mapLoadProgress || s.mapLoadProgress.phase === 'detail');
  const { setStatusMessage, setErrorMessage } = useWatchStore.getState();
  async function capture(copy: boolean) {
    try {
      const image = snapshot();
      if (!image) return setStatusMessage(t`沙盘尚未就绪`);
      const png = new Promise<Blob>((resolve, reject) =>
        image.toBlob(blob => blob ? resolve(blob) : reject(), 'image/png'));
      if (copy) {
        await navigator.clipboard.write([new ClipboardItem({ 'image/png': png })]);
        setStatusMessage(t`战术图已复制`);
      } else {
        const { selectedMapId, currentFrame } = useWatchStore.getState();
        const link = document.createElement('a');
        link.download = selectedMapId + (currentFrame ? '-r' + currentFrame.score.roundNumber + '-' + currentFrame.tick : '') + '.png';
        link.href = URL.createObjectURL(await png);
        link.click();
        window.setTimeout(() => URL.revokeObjectURL(link.href), 10000);
      }
    } catch {
      setErrorMessage(copy ? t`无法复制，请改用保存战术图` : t`战术图保存失败`);
    }
  }

  return <div className="tactical-export">
    <button type="button" disabled={!ready} title={t`保存战术图`} aria-label={t`保存战术图`}
      onClick={() => void capture(false)}><Camera size={16} /></button>
    {window.top === window && typeof navigator.clipboard?.write === 'function' && <button type="button" disabled={!ready}
      title={t`复制战术图`} aria-label={t`复制战术图`} onClick={() => void capture(true)}><Copy size={15} /></button>}
  </div>;
}

function MatchScore({ frame }: { frame: SandboxFrame }) {
  const { t } = useLingui();
  const { score, players } = frame;
  const team = (side: 'CT' | 'T', name: string, points: number) => (
    <div className="score-team" data-side={side}>
      <span title={name}>{name}</span>
      <div className="tactical-counts" aria-label={t`存活人数`} title={t`存活人数`}>
        {players.filter(p => p.team === side).map(p =>
          <i key={p.id} data-alive={p.alive} title={p.name} />)}
      </div>
      <b>{points}</b>
    </div>
  );
  return <div className="watch-score">
    {team('CT', score.ctName, score.ctScore)}
    <strong data-planted={score.roundPhase === 'bomb_planted'}>
      <small>R{score.roundNumber}</small>
      {countdown(frame.bomb?.fuseTimeRemainingSec ?? score.roundTimeRemainingSec)}
    </strong>
    {team('T', score.tName, score.tScore)}
  </div>;
}

function Legend() {
  const { t } = useLingui();
  const trails = useWatchStore(s => s.showTrails);
  const utility = useWatchStore(s => s.showUtility);
  const aim = useWatchStore(s => s.showSightlines);
  const names = useWatchStore(s => s.showLabels);
  const { toggleTrails, toggleUtility, toggleSightlines, toggleLabels } = useWatchStore.getState();
  const layers = [
    [Route, t`走位`, t`本回合走位`, trails, toggleTrails],
    [Spline, t`投掷物`, t`投掷物轨迹`, utility, toggleUtility],
    [Crosshair, t`瞄准线`, t`瞄准线`, aim, toggleSightlines],
    [Tag, t`姓名`, t`选手姓名`, names, toggleLabels],
  ] as const;
  return <div className="tactical-legend" role="group" aria-label={t`战术图层`}>
    {layers.map(([Icon, label, title, enabled, toggle]) =>
      <button type="button" key={title} aria-pressed={enabled} aria-label={title} title={title} onClick={toggle}>
        <Icon size={15} /><span>{label}</span>
      </button>)}
  </div>;
}

export function AnalysisTools({ timeline, seek, snapshot, clean, toggleClean }: AnalysisProps) {
  const { t } = useLingui();
  const frame = useWatchStore(s => s.currentFrame);
  const empty = useWatchStore(s => !s.sources.data && !s.sources.video);
  const stream = useWatchStore(s => s.cameraPreset === 'stream');
  const studio = useWatchStore(s => s.layout === 'studio');
  const pov = useWatchStore(s => s.povId);
  if (stream) return null;
  const label = clean ? t`退出专注模式` : t`专注模式`;
  return <div className="analysis-tools">
    {frame ? <>
      <PlayerSearch frame={frame} timeline={timeline} seek={seek} clean={clean} toggleClean={toggleClean} />
      {pov ? <ObserverScore frame={frame} pov={pov} clean={clean} /> : <MatchScore frame={frame} />}
      {!pov && <Legend />}
    </> : empty && <label className="open-demo">
      <FileUp size={15} />{t`打开本地 Demo`}
      <input className="sr-only" type="file" accept=".dem" onChange={e => {
        const file = e.target.files?.[0];
        if (file) useWatchStore.getState().connect({ data: file, video: null, auto: false });
      }} />
    </label>}
    <Snapshot snapshot={snapshot} />
    {!studio && <button type="button" className="clean-toggle" aria-pressed={clean} aria-keyshortcuts="H"
      aria-label={label} title={label + ' (H)'} onClick={toggleClean}>
      {clean ? <PanelTopOpen size={16} /> : <PanelTopClose size={16} />}
    </button>}
  </div>;
}

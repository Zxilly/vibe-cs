import { useState } from 'react';
import { useLingui } from '@lingui/react/macro';
import { ArrowLeft, Check, ExternalLink, Play, Search, X } from 'lucide-react';
import { replayName, searchReplays, type Replay } from '../replays/index.ts';

export function useEventTitle(event: string) {
  const { t } = useLingui();
  switch (event) {
    case '新加坡 Major': return t`新加坡 Major`;
    case '极限之地': return t`极限之地`;
    case 'ECL 亚太区决赛': return t`ECL 亚太区决赛`;
    case '鱼姚妹jor S3': return t`鱼姚妹jor S3`;
    case '鱼姚妹jor S3 训练赛': return t`鱼姚妹jor S3 训练赛`;
    default: return event;
  }
}

export function ReplayDetails({ replay }: { replay: Replay }) {
  const { t } = useLingui();
  const { series } = replay;
  const title = useEventTitle(series.event);
  return (
    <div className="record-info">
      <strong>{replayName(replay)}</strong>
      <div className="record-meta">
        <span>{series.date.slice(5)} · {title}</span>
        {series.demoId ? (
          <a target="_blank" rel="noreferrer" href={'https://www.hltv.org/matches/' + series.matchId + '/' + series.slug}>
            HLTV Demo #{series.demoId} <ExternalLink size={11} />
          </a>
        ) : <span className="source-warning">{t`未核实 Demo`}</span>}
      </div>
    </div>
  );
}

export function ReplayPicker({ matches, currentUrl, select, back, close }: {
  matches: Replay[];
  currentUrl?: string;
  select: (url: string) => void;
  back: () => void;
  close: () => void;
}) {
  const { t } = useLingui();
  const [query, setQuery] = useState('');
  const items = searchReplays(query);
  const results = query.trim() ? items : [...matches.filter(m => m.videos.length), ...items.filter(m => !matches.includes(m))];

  return (
    <section className="source-sheet replay-picker" aria-label={t`回放索引`}
      onKeyDown={e => {
        if (e.key === 'Escape') {
          e.preventDefault();
          back();
        }
      }}>
      <div className="source-heading">
        <button type="button" className="source-icon" aria-label={t`返回信号源`} onClick={back}><ArrowLeft size={17} /></button>
        <h2>{t`回放索引`}</h2>
        <span className="source-note">{t`${results.length} 张地图`}</span>
        <button type="button" className="source-icon" aria-label={t`关闭面板`} onClick={close}><X size={17} /></button>
      </div>
      <label className="record-search">
        <Search size={15} />
        <input type="search" value={query} autoFocus onChange={e => setQuery(e.target.value)}
          aria-label={t`搜索回放`} placeholder={t`队名、地图、日期、BV 或 Demo ID`} />
      </label>
      <div className="source-scroll">
        {results.map(r => (
          <div key={r.videos[0].url} className="record-item">
            <ReplayDetails replay={r} />
            <div className="record-links">
              {r.videos.map(v => (
                <button key={v.url} type="button" aria-pressed={currentUrl === v.url} onClick={() => select(v.url)}>
                  {currentUrl === v.url ? <Check size={12} /> : <Play size={11} />}
                  {v.creator} · {v.source.page ? 'P' + v.source.page : v.source.platform === 'twitch' ? 'Twitch' : 'YouTube'}
                  {v.partial && <span className="source-warning">{t`部分转播`}</span>}
                </button>
              ))}
            </div>
          </div>
        ))}
        {!results.length && <p className="record-empty">{t`没有匹配的录像，可返回信号源粘贴视频链接。`}</p>}
      </div>
    </section>
  );
}

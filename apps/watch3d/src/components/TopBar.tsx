import { useEffect, useState } from 'react';
import { useLingui } from '@lingui/react/macro';
import {
  AlertCircle, Bone, Box, Check, ChevronDown, Columns2, Download, Expand, Globe2, Map, MonitorPlay,
  PictureInPicture2, Plug, Projector, Shrink, X,
} from 'lucide-react';
import { PageSignal, SourcePanel } from './SourcePanel';
import { useMenu } from './useMenu';
import { RigMenu } from './RigMenu';
import type { RigSelection } from '../renderer/viewmodel/RigSelection';
import { useWatchStore, type VideoLayout } from '../store/useWatchStore';
import { useLanguage } from '../i18n/language';
import { BRIDGE_LATEST_VERSION, BRIDGE_USERSCRIPT_PATH } from '../types/bridge';
import { ACTIVE_DUTY_MAPS } from '../types/sandbox';

function Notice() {
  const { t } = useLingui();
  const status = useWatchStore(s => s.statusMessage);
  const error = useWatchStore(s => s.errorMessage);
  const close = () => {
    const state = useWatchStore.getState();
    state.setErrorMessage(null);
    state.setStatusMessage('');
  };
  useEffect(() => {
    if (!status || error) return;
    const id = window.setTimeout(() => useWatchStore.getState().setStatusMessage(''), 4800);
    return () => window.clearTimeout(id);
  }, [status, error]);
  if (!status && !error) return null;
  return (
    <div role={error ? 'alert' : 'status'} className="watch-notice">
      {error ? <AlertCircle size={16} /> : <Check size={16} />}
      <span>{error || status}</span>
      <button type="button" aria-label={t`关闭通知`} onClick={close}><X size={15} /></button>
    </div>
  );
}

function Fullscreen() {
  const { t } = useLingui();
  const [active, setActive] = useState(!!document.fullscreenElement);
  useEffect(() => {
    const update = () => setActive(!!document.fullscreenElement);
    document.addEventListener('fullscreenchange', update);
    return () => document.removeEventListener('fullscreenchange', update);
  }, []);
  if (!document.fullscreenEnabled) return null;
  const label = active ? t`退出全屏` : t`全屏`;
  return (
    <button type="button" aria-label={label} title={label} className="watch-icon" onClick={async () => {
      try {
        if (document.fullscreenElement) await document.exitFullscreen();
        else await document.documentElement.requestFullscreen();
      } catch {
        useWatchStore.getState().setErrorMessage(t`浏览器未允许全屏显示`);
      }
    }}>
      {active ? <Shrink size={18} /> : <Expand size={18} />}
    </button>
  );
}

export function TopBar({ hosted, onLayout, rigs }: {
  hosted: boolean; onLayout: (layout: VideoLayout) => void; rigs: RigSelection;
}) {
  const { t } = useLingui();
  const { language, setLanguage, locale } = useLanguage();
  const { ref, menu, toggle, close } = useMenu<'source' | 'bridge' | 'language' | 'map' | 'rig'>();
  const pov = useWatchStore(s => !!s.povId);
  const { video } = useWatchStore(s => s.sources);
  const layout = useWatchStore(s => s.layout);
  const selected = useWatchStore(s => s.selectedMapId);
  const follows = useWatchStore(s => !!s.currentFrame?.score.mapName);
  const bridge = useWatchStore(s => s.bridgeVersion);
  const name = ACTIVE_DUTY_MAPS.find(m => m.id === selected)?.shortName ?? selected;
  const install = bridge ? t`更新脚本` : t`安装油猴脚本`;
  const modes = [
    ['split', t`双屏`, Columns2], ['pip', t`小窗`, PictureInPicture2], ['studio', t`影院`, Projector],
  ] as const;
  return (
    <header className="watch-header" ref={ref}>
      <div className="watch-bar">
        {!hosted && <div className="watch-brand"><Box size={25} strokeWidth={2.1} /><strong>Watch3D</strong></div>}
        <button type="button" aria-label={t`打开信号源与地图设置`} className="watch-action source-switch"
          aria-expanded={menu === 'source'} disabled={hosted && !video} onClick={() => toggle('source')}>
          <MonitorPlay size={17} />{t`观赛信号`}<ChevronDown size={14} />
        </button>
        <button type="button" className="watch-action map-switch" title={follows ? t`地图跟随比赛` : t`选择地图`}
          aria-expanded={menu === 'map'} disabled={follows} onClick={() => toggle('map')}>
          <Map size={16} />{name}{!follows && <ChevronDown size={14} />}
        </button>
        <div className="watch-spacer" />
        {!hosted && video && (
          <div className="watch-segment layout-switch" role="group" aria-label={t`观赛布局`}>
            {modes.map(([id, label, Icon]) => id === 'studio' && video.kind === 'online' ? null : (
              <button key={id} type="button" title={label} aria-label={label} aria-pressed={layout === id}
                onClick={() => onLayout(id)}><Icon size={16} /><span>{label}</span></button>
            ))}
          </div>
        )}
        {pov && <button type="button" className="watch-action" aria-label={t`第一人称模型`}
          title={t`第一人称模型`} aria-expanded={menu === 'rig'} onClick={() => toggle('rig')}>
          <Bone size={18} />
        </button>}
        {!hosted && bridge !== BRIDGE_LATEST_VERSION && (
          <button type="button" className="watch-action bridge-trigger" onClick={() => toggle('bridge')}
            aria-expanded={menu === 'bridge'} aria-label={install} title={install}>
            <Plug size={16} /><span>{install}</span>
          </button>
        )}
        <button type="button" className="watch-action locale-switch" title={t`语言`} aria-label={t`语言`}
          aria-expanded={menu === 'language'} onClick={() => toggle('language')}>
          <Globe2 size={17} /><span>{locale === 'zh-CN' ? '简体中文' : 'English'}</span><ChevronDown size={13} />
        </button>
        {!hosted && <Fullscreen />}
      </div>
      <RigMenu open={pov && menu === 'rig'} rigs={rigs} />
      {menu === 'source' && <div className="watch-source">
        <SourcePanel key={video?.kind === 'host' ? video.source.url : ''} close={close} />
      </div>}
      {menu === 'map' && <div className="watch-menu map-menu">
        {ACTIVE_DUTY_MAPS.map(map => (
          <button type="button" key={map.id} aria-pressed={selected === map.id} disabled={follows} onClick={() => {
            useWatchStore.getState().setSelectedMapId(map.id);
            close();
          }}>
            {locale === 'zh-CN' ? map.name : map.shortName}{map.id === selected && <Check size={15} />}
          </button>
        ))}
      </div>}
      {menu === 'language' && <div className="watch-menu language-menu">
        {([['auto', t`跟随浏览器`], ['zh-CN', '简体中文'], ['en-US', 'English']] as const).map(([id, label]) => (
          <button type="button" key={id} aria-pressed={language === id} onClick={() => { setLanguage(id); close(); }}>
            {label}{language === id && <Check size={15} />}
          </button>
        ))}
      </div>}
      {menu === 'bridge' && <aside className="watch-menu bridge-menu">
        <strong>Watch3D Bridge <small>v{BRIDGE_LATEST_VERSION}</small></strong>
        <p>{t`在视频页直接打开沙盘，或让独立播放器与 Demo 同步。`}</p>
        <ol>
          <li><a href="https://www.tampermonkey.net/" target="_blank" rel="noreferrer">{t`安装 Tampermonkey`}</a></li>
          <li>{t`在扩展程序设置里允许用户脚本，然后安装下方脚本。`}</li>
          <li>{t`刷新观看页，点击右侧的 Watch3D。`}</li>
        </ol>
        <a href={BRIDGE_USERSCRIPT_PATH} className="watch-primary" target="_blank" rel="noreferrer">
          <Download size={15} />{install}
        </a>
      </aside>}
      {menu !== 'source' && video?.kind === 'host' && <PageSignal key={video.source.url} video={video} />}
      {!menu && <Notice />}
    </header>
  );
}

import { useWatchStore } from '../store/useWatchStore';
import { floorAt, floorName } from '../renderer/floors';

export function FloorPicker() {
  const floors = useWatchStore(s => s.floors);
  const mode = useWatchStore(s => s.floorMode);
  const active = useWatchStore(s => s.activeFloor);
  const select = useWatchStore(s => s.setFloorMode);
  const frame = useWatchStore(s => s.floors.length > 1 ? s.currentFrame : null);
  const stream = useWatchStore(s => s.cameraPreset === 'stream');
  if (floors.length < 2 || stream) return null;

  const label = active === null ? '全图' : floorName(floors[active]);
  const bomb = frame?.bomb;
  return (
    <div role="group" aria-label="沙盘楼层" className="watch3d-floors watch3d-glass">
      <button type="button" aria-pressed={mode === 'auto'} onClick={() => select('auto')}
        title="开启导播时跟随目标所在楼层，关闭导播时显示全图">
        自动
        {mode === 'auto' && <span className="text-[11px]" aria-live="polite">{label}</span>}
      </button>
      {floors.map((floor, i) => {
        const players = frame?.players.filter(p => p.alive && floorAt(floors, p.position.z) === i);
        const ct = players?.filter(p => p.team === 'CT').length ?? 0;
        const t = (players?.length ?? 0) - ct;
        const planted = bomb?.state === 'planted' && floorAt(floors, bomb.position.z) === i;
        const name = floorName(floor);
        return (
          <button key={floor.name} type="button" aria-pressed={mode === i} aria-current={active === i}
            title={name + ' (' + (i === 0 ? '[' : ']') + ')'} onClick={() => select(i)}>
            {name}
            {players && (
              <span className="floor-counts" aria-label={`CT 存活 ${ct}，T 存活 ${t}`}>
                <span>{ct}</span><span>{t}</span>
              </span>
            )}
            {planted && <strong>C4</strong>}
          </button>
        );
      }).reverse()}
      <button type="button" aria-pressed={mode === 'all'} onClick={() => select('all')} title="显示所有楼层">
        全图
      </button>
    </div>
  );
}

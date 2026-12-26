import { useLingui } from '@lingui/react/macro';
import { useEffect, useMemo, useRef, useState } from 'react';
import { lineup } from '../cstv/lineup';
import { radarMap, type RadarSurface } from '../cstv/radar';
import { useWatchStore } from '../store/useWatchStore';

function floorTexture({ mask, bounds, split }: RadarSurface, lower: boolean) {
  const { data, width, height } = mask;
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext('2d')!;
  const image = context.createImageData(width, height);
  const level = split === undefined ? undefined : (split - bounds[4]) * 255 / (bounds[5] - bounds[4]);
  for (let i = 0; i < data.length; i += 4) {
    if (!data[i] && data[i + 3] > 24) continue;
    const active = level === undefined || (lower ? data[i + 1] < level : data[i + 2] >= level);
    const color = data[i] ? Math.round(82 + data[i + 1] * .17) : 172;
    image.data[i] = color;
    image.data[i + 1] = color + 8;
    image.data[i + 2] = color + 14;
    image.data[i + 3] = active ? 234 : 64;
  }
  context.putImageData(image, 0, 0);
  return canvas;
}

export function Radar({ surface }: { surface: RadarSurface }) {
  const { t } = useLingui();
  const frame = useWatchStore(s => s.currentFrame);
  const id = useWatchStore(s => s.povId);
  const subject = frame?.players.find(p => p.id === id);
  const [expanded, setExpanded] = useState(false);
  const canvas = useRef<HTMLCanvasElement>(null);
  const lower = surface.split !== undefined && !!subject && subject.position.z < surface.split;
  const map = useMemo(() => radarMap(surface.bounds), [surface]);
  const texture = useMemo(() => floorTexture(surface, lower), [surface, lower]);

  useEffect(() => {
    const ctx = canvas.current?.getContext('2d');
    if (!ctx || !frame) return;
    ctx.clearRect(0, 0, 512, 512);
    ctx.save();
    ctx.translate(map.x, map.y + map.height);
    ctx.scale(1, -1);
    ctx.drawImage(texture, 0, 0, map.width, map.height);
    ctx.restore();
    const floorAlpha = (z: number) => surface.split !== undefined && lower !== (z < surface.split) ? .48 : 1;
    ctx.save();
    for (const smoke of frame.smokes) {
      ctx.globalAlpha = floorAlpha(smoke.position.z);
      ctx.beginPath();
      ctx.arc(...map.point(smoke.position), smoke.radius * map.scale, 0, 2 * Math.PI);
      ctx.fillStyle = 'rgba(230,234,238,' + smoke.opacity * .48 + ')';
      ctx.fill();
    }
    for (const fire of frame.infernos) {
      ctx.fillStyle = '#ff773c99';
      for (const spot of fire.positions) {
        ctx.globalAlpha = floorAlpha(spot.z);
        ctx.beginPath();
        ctx.arc(...map.point(spot), map.scale * 45, 0, 2 * Math.PI);
        ctx.fill();
      }
    }
    const slots = [...lineup(frame.players, 'CT'), ...lineup(frame.players, 'T')];
    slots.sort((a, b) => Number(a.player.id === id) - Number(b.player.id === id));
    for (const { player: p, key } of slots) {
      if (!p.alive) continue;
      const active = p.id === id;
      const color = p.team === 'CT' ? '#88c7ff' : '#ffce72';
      ctx.save();
      ctx.globalAlpha = floorAlpha(p.position.z);
      ctx.translate(...map.point(p.position));
      ctx.save();
      ctx.rotate(-p.yaw * Math.PI / 180);
      if (active) {
        const cone = ctx.createLinearGradient(0, 0, 94, 0);
        cone.addColorStop(0, '#ffffffaa');
        cone.addColorStop(1, '#ffffff00');
        ctx.fillStyle = cone;
        ctx.beginPath();
        ctx.moveTo(0, 0);
        ctx.arc(0, 0, 104, -.7, .7);
        ctx.fill();
      }
      ctx.beginPath();
      ctx.moveTo(active ? 33 : 23, 0);
      ctx.lineTo(9, -8);
      ctx.lineTo(9, 8);
      ctx.fillStyle = active ? '#fff' : color;
      ctx.fill();
      ctx.restore();
      ctx.beginPath();
      ctx.arc(0, 0, active ? 16 : 13, 0, Math.PI * 2);
      ctx.fillStyle = color;
      ctx.fill();
      ctx.lineWidth = active ? 4 : 2;
      ctx.strokeStyle = active ? '#fff' : '#13181e';
      ctx.stroke();
      ctx.fillStyle = '#14191e';
      ctx.textAlign = 'center';
      ctx.font = 'bold 20px Arial';
      ctx.fillText(String(key), 0, 7);
      ctx.restore();
    }
    if (frame.bomb && ['dropped', 'planted'].includes(frame.bomb.state)) {
      const [x, y] = map.point(frame.bomb.position);
      ctx.globalAlpha = floorAlpha(frame.bomb.position.z);
      ctx.fillStyle = '#ff534a';
      ctx.fillRect(x - 9, y - 12, 18, 24);
      ctx.strokeStyle = '#1f0908';
      ctx.lineWidth = 2;
      ctx.strokeRect(x - 9, y - 12, 18, 24);
    }
    ctx.restore();
  }, [frame, id, map, texture, lower, surface]);
  if (!subject) return null;
  const label = expanded ? t`缩小雷达` : t`放大雷达`;
  return <button type="button" className="observer-radar" aria-label={label} title={label}
    aria-expanded={expanded} onClick={() => setExpanded(v => !v)}>
    <canvas ref={canvas} width="512" height="512" />
  </button>;
}

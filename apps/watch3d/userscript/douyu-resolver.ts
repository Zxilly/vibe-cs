import core from 'crypto-js/core.js?raw';
import md5 from 'crypto-js/md5.js?raw';
import type { DouyuResolveOptions, DouyuStreamResult } from '../src/types/bridge';
import { allowOrigin, douyuText, referer } from './gm-fetch-bridge';

// A Function alone is not a sandbox. Only the opaque-origin frame creates the
// disposable worker. Its inherited CSP denies network access and external scripts.
const sandbox = `<meta http-equiv="Content-Security-Policy"
  content="default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; worker-src blob:">
<script>
onmessage = ({data, ports: [port]}) => {
  const worker = new Worker(URL.createObjectURL(new Blob([data.code], {type:'text/javascript'})));
  worker.onmessage = e => { port.postMessage(e.data); worker.terminate() };
  worker.onerror = () => { port.postMessage(null); worker.terminate() };
  worker.postMessage(data.args);
};
</script>`;
const signer = `${core}\n${md5}\n
onmessage = ({data:[source, rid, did, tt]}) => {
  const sign = new Function('CryptoJS','window','document','rid','did','tt',
    source + '\\nreturn ub98484234(rid, did, tt);');
  postMessage(sign(CryptoJS, self, {}, rid, did, tt));
};`;

function signRoom(source: string, rid: string, signal?: AbortSignal) {
  return new Promise<string>((resolve, reject) => {
    signal?.throwIfAborted();
    const frame = document.createElement('iframe');
    const { port1, port2 } = new MessageChannel();
    const did = crypto.randomUUID().replaceAll('-', '');
    const tt = String(Math.floor(Date.now() / 1000));
    const timer = window.setTimeout(() => done(null), 5000);
    const abort = () => done(null);
    function done(value: unknown) {
      clearTimeout(timer);
      signal?.removeEventListener('abort', abort);
      port1.close();
      frame.remove();
      if (typeof value === 'string') resolve(value);
      else reject(signal?.reason ?? new Error('Douyu room signer failed'));
    }
    signal?.addEventListener('abort', abort, { once: true });
    port1.onmessage = e => done(e.data);
    frame.hidden = true;
    frame.sandbox.add('allow-scripts');
    frame.onload = () => frame.contentWindow?.postMessage({
      code: signer, args: [source, rid, did, tt],
    }, '*', [port2]);
    frame.srcdoc = sandbox;
    document.documentElement.append(frame);
  });
}

async function roomInfo(inputRid: string, signal?: AbortSignal) {
  try {
    const { room } = JSON.parse(await douyuText(`betard/${inputRid}`, signal));
    if (room?.show_status != null) {
      return {
        rid: String(room.room_id ?? inputRid),
        title: room.room_name as string,
        live: Number(room.show_status) === 1,
        html: '',
      };
    }
  } catch { signal?.throwIfAborted(); }
  const html = await douyuText(inputRid, signal).catch(() => '');
  const text = html.replaceAll('\\"', '"');
  // Vanity short room IDs (e.g. 6657 -> 6979222) declare their canonical room_id in page HTML.
  const rid = text.match(/(?:\$ROOM\.room_id|\broom_id)\s*[:=]\s*"?(\d{1,12})/)?.[1] ?? inputRid;
  if (rid !== inputRid) {
    try {
      const { room } = JSON.parse(await douyuText(`betard/${rid}`, signal));
      if (room?.show_status != null) {
        return {
          rid,
          title: room.room_name as string,
          live: Number(room.show_status) === 1,
          html,
        };
      }
    } catch { signal?.throwIfAborted(); }
  }
  const status = text.match(/(?:"show_status"|ROOM\.show_status)\s*[:=]\s*"?(\d+)/)?.[1];
  const title = text.match(/"room_name"\s*:\s*"([^"]+)"/)?.[1] ?? html.match(/<title>([^<]+)/i)?.[1];
  return { rid, title, live: status == null ? undefined : status === '1', html };
}

export async function resolveDouyuStream(roomId: string, options: DouyuResolveOptions = {}): Promise<DouyuStreamResult> {
  const inputRid = String(roomId).trim();
  if (!/^\d{1,12}$/.test(inputRid)) throw new Error('Invalid Douyu room ID');
  const { signal, rate = 0, cdn = '' } = options;
  const room = await roomInfo(inputRid, signal);
  const rid = room.rid;
  signal?.throwIfAborted();
  const base = { roomId: rid, title: room.title, headers: { Referer: referer }, cdn, rate };
  if (room.live === false) return { ...base, isLive: false };
  const script = await douyuText(`swf_api/homeH5Enc?rids=${rid}`, signal)
    .then(raw => JSON.parse(raw).data?.[`room${rid}`] as string | undefined).catch(() => undefined);
  signal?.throwIfAborted();
  const source = script || (room.html || await douyuText(rid, signal))
    .match(/<script\b[^>]*>((?:(?!<\/script>)[\s\S])*?function ub98484234[\s\S]*?)<\/script>/i)?.[1];
  if (!source) throw new Error('Missing Douyu room signer');
  const signed = new URLSearchParams(await signRoom(source, rid, signal));
  const body = new URLSearchParams({ cdn, rate: String(rate), iar: '0', ive: '0', hevc: '0' });
  for (const key of ['v', 'did', 'tt', 'sign']) {
    const value = signed.get(key);
    if (!value) throw new Error(`Missing Douyu parameter: ${key}`);
    body.set(key, value);
  }
  const { error, data } = JSON.parse(await douyuText(`lapi/live/getH5Play/${rid}`, signal, body));
  if (Number(error) !== 0 || !data) throw new Error(`Douyu playback error: ${error}`);
  const flvUrl = data.rtmp_url && data.rtmp_live
    ? `${data.rtmp_url.replace(/\/$/, '')}/${data.rtmp_live.replace(/^\//, '')}` : undefined;
  const hlsUrl = data.hls_url && data.hls_live ? `${data.hls_url}/${data.hls_live}` : data.hls_url || data.hls;
  if (!flvUrl && !hlsUrl) throw new Error('Douyu returned no playable stream');
  allowOrigin(flvUrl);
  allowOrigin(hlsUrl);
  return { ...base, isLive: true, flvUrl, hlsUrl, cdn: data.rtmp_cdn ?? cdn, rate: Number(data.rate ?? rate) };
}

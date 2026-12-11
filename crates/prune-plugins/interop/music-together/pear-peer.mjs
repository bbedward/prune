// A stand-in for Pear's Music Together, for interop tests: the same peerjs (1.5.5) client, the
// same ICE servers and Pear's message flow (src/plugins/music-together/index.ts), over
// libwebrtc from @roamhq/wrtc instead of Electron's.
//
//   npm install peerjs@1.5.5 @roamhq/wrtc
//   node pear-peer.mjs host  <server-url>
//   node pear-peer.mjs guest <server-url> <host-id>
//
// Prints one line per event: `ID <peer id>`, `OPEN`, `RECV <json>`, `CLOSE`.
import wrtc from '@roamhq/wrtc';

Object.assign(globalThis, {
  RTCPeerConnection: wrtc.RTCPeerConnection,
  RTCSessionDescription: wrtc.RTCSessionDescription,
  RTCIceCandidate: wrtc.RTCIceCandidate,
});
const peerjs = await import('peerjs');
const { Peer } = peerjs.default ?? peerjs;

const [mode, serverUrl, hostId] = process.argv.slice(2);
const u = new URL(serverUrl);
const peer = new Peer({
  host: u.hostname,
  port: Number(u.port || (u.protocol === 'https:' ? 443 : 80)),
  path: u.pathname,
  secure: u.protocol === 'https:',
  debug: 0,
  config: {
    iceServers: [{ urls: 'stun:stun.l.google.com:19302' }],
    sdpSemantics: 'unified-plan',
  },
});
const out = (s) => process.stdout.write(s + '\n');
const profile = (id) => ({ id, handleId: '@pear', name: 'Pear User', thumbnail: '' });

const videoList = [
  { videoId: 'pear0000000', ownerId: null },
  { videoId: 'pear1111111', ownerId: null },
];

peer.on('error', (e) => out('ERROR ' + e.type));
peer.on('open', (id) => {
  out('ID ' + id);
  videoList.forEach((v) => (v.ownerId = id));
  if (mode === 'guest') {
    const conn = peer.connect(hostId, { reliable: true });
    conn.on('open', async () => {
      out('OPEN');
      conn.on('data', (d) => {
        out('RECV ' + JSON.stringify(d));
        // A Pear guest adding a song once it has the queue (queue injection → ADD_SONGS).
        if (d.type === 'SYNC_QUEUE' && d.payload && !globalThis.added) {
          globalThis.added = true;
          conn.send({ type: 'ADD_SONGS', payload: { videoList: [{ videoId: 'pearguest00', ownerId: id }] }, after: undefined });
        }
      });
      conn.send({ type: 'IDENTIFY', payload: { profile: profile(id) }, after: undefined });
      conn.send({ type: 'SYNC_PROFILE', payload: undefined, after: undefined });
      conn.send({ type: 'PERMISSION', payload: undefined, after: undefined });
      conn.send({ type: 'SYNC_QUEUE', payload: undefined, after: undefined });
    });
    conn.on('close', () => out('CLOSE'));
  }
});

if (mode === 'host') {
  const conns = new Set();
  const profiles = {};
  const broadcast = (type, payload, after) => conns.forEach((c) => c.send({ type, payload, after }));
  peer.on('connection', (conn) => {
    conn.on('open', () => {
      conns.add(conn);
      out('OPEN');
      conn.on('data', (d) => {
        out('RECV ' + JSON.stringify(d));
        switch (d.type) {
          case 'IDENTIFY': profiles[conn.peer] = d.payload.profile; break;
          case 'SYNC_PROFILE': broadcast('SYNC_PROFILE', { profiles: { [peer.id]: profile(peer.id), ...profiles } }); break;
          case 'PERMISSION': broadcast('PERMISSION', 'playlist'); break;
          case 'SYNC_QUEUE': broadcast('SYNC_QUEUE', { videoList }); break;
          case 'ADD_SONGS': {
            const list = d.payload.videoList.map((v) => ({ ...v, ownerId: v.ownerId ?? conn.peer }));
            videoList.splice(d.payload.index ?? videoList.length, 0, ...list);
            broadcast('ADD_SONGS', { ...d.payload, videoList: list }, d.after);
            break;
          }
        }
      });
    });
    conn.on('close', () => { conns.delete(conn); out('CLOSE'); });
  });
  let t = 30;
  setInterval(() => broadcast('SYNC_PROGRESS', { progress: (t += 1), state: 1, index: 1 }), 1000);
}

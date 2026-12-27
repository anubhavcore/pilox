// phone.ps1 -Link: the page's sealed connections with real data, in the hidden Chrome that phone.mjs has
// just paired. A file to the PC and one from it are compared byte for byte; the live screen has to show
// moving pictures and the sound has to arrive. All of it goes through a listener that records every byte, as
// somebody on the Wi-Fi could, and nothing private may be readable in the recording. Sets the exit code.
import fs from 'node:fs'; import net from 'node:net'; import path from 'node:path'; import crypto from 'node:crypto';
const sha = (b) => crypto.createHash('sha256').update(b).digest('hex');
// Stands between the browser and Pilox and writes down what each says.
export function listen(url) {
  const pc = Number(new URL(url).port), tapes = [];
  return new Promise((done) => {
    const s = net.createServer((phone) => {
      const to = net.connect(pc, '127.0.0.1'), tape = { phone: [], pc: [] }; tapes.push(tape);
      let head = true;
      phone.on('data', (b) => {
        tape.phone.push(b);
        // Pilox answers only to its own address.
        to.write(head ? Buffer.from(b.toString('latin1').replaceAll(`:${s.address().port}`, `:${pc}`), 'latin1') : b);
        head = false;
      });
      to.on('data', (b) => { tape.pc.push(b); phone.write(b); });
      for (const [a, b] of [[phone, to], [to, phone]]) { a.on('end', () => b.end()); a.on('error', () => b.destroy()); }
    });
    s.listen(0, '127.0.0.1', () => done({ url: `http://127.0.0.1:${s.address().port}/`, tapes }));
  });
}
// A browser masks what it sends with a mask that it sends along: taken off, as anybody can.
function unmask(b) {
  const out = []; let i = b.indexOf('\r\n\r\n') + 4;
  while (i + 6 <= b.length) {
    let n = b[i + 1] & 127, h = 2;
    if (n === 126) { n = b.readUInt16BE(i + 2); h = 4; } else if (n === 127) { n = Number(b.readBigUInt64BE(i + 2)); h = 10; }
    const m = b.subarray(i + h, i + h + 4), d = Buffer.from(b.subarray(i + h + 4, i + h + 4 + n));
    for (let k = 0; k < d.length; k++) d[k] ^= m[k & 3];
    out.push(d); i += h + 4 + n;
  }
  return Buffer.concat(out);
}
export async function link({ url, out, cdp, ev, sleep, keyFile, heard }) {
  const data = path.dirname(keyFile), got = path.join(out, 'saved'), slow = Number(process.env.PHONE_SLOW || 1);
  let bad = 0; const say = (ok, m) => { if (!ok) bad++; console.log((ok ? 'ok    ' : 'FAIL  ') + m); };
  const until = async (f, ms) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return Date.now() - t; await sleep(50); } return -1; };
  fs.mkdirSync(got, { recursive: true });
  await cdp('Browser.setDownloadBehavior', { behavior: 'allow', downloadPath: path.resolve(got) });
  if (slow > 1) await cdp('Emulation.setCPUThrottlingRate', { rate: slow });
  const status = () => ev(`(document.getElementById('status-text')||{}).textContent||location.pathname`);
  say(await until(async () => /^Connected/.test(await status()), 6000) >= 0, 'paired and connected: ' + await status());
  // Nothing on this page may use a connection that is not sealed.
  const plain = await ev(`[...document.querySelectorAll('img')].filter(i=>i.src&&!/^(blob|data):/.test(i.src)).length`);
  say(plain === 0, 'pictures that came outside the sealed connection: ' + plain);

  const typed = 'my secret words 4711';
  await ev(`document.querySelector('.dock [data-tab=control]').click()`);
  await sleep(300);
  await ev(`(()=>{document.getElementById('kb-btn').click();const t=document.getElementById('kb-in');if(t){t.value='${typed}';t.dispatchEvent(new InputEvent('input',{data:'${typed}',inputType:'insertText',bubbles:true}))}})()`);

  // The page sends it with its next frame; leaving the tab before that would drop it.
  await sleep(400);

  // To the PC: 20 MB.
  await ev(`document.querySelector('.dock [data-tab=transfer]').click()`);
  await sleep(300);
  await ev(`(async()=>{const b=new Uint8Array(20e6);for(let i=0;i<b.length;i+=65536)crypto.getRandomValues(b.subarray(i,i+65536));window.__b=b;const d=new DataTransfer();d.items.add(new File([b],'to pc.bin'));const f=document.getElementById('drop-input');f.files=d.files;f.dispatchEvent(new Event('change'))})()`);
  const file = path.join(data, 'uploads', 'to pc.bin');
  let up = await until(() => ev(`/^Saved as/.test(document.getElementById('xf-info').textContent)`), 40000);
  const sent = await ev(`(async()=>{let s='';const b=window.__b;for(let i=0;i<b.length;i+=1e5)s+=String.fromCharCode(...b.subarray(i,i+1e5));delete window.__b;return btoa(s)})()`);
  say(up >= 0 && fs.existsSync(file) && sha(fs.readFileSync(file)) === sha(Buffer.from(sent, 'base64')), `20 MB to the PC in ${up} ms, the same bytes: ` + await ev(`document.getElementById('xf-info').textContent`));

  // From the PC: the test offers its file 10 s in, and the page saves it by itself.
  const want = path.join(data, 'offer', 'from pc.bin'), saved = path.join(got, 'from pc.bin');
  const down = await until(() => fs.existsSync(saved) && fs.statSync(saved).size === fs.statSync(want).size, 30000);
  say(down >= 0 && sha(fs.readFileSync(saved)) === sha(fs.readFileSync(want)), '12 MB from the PC, the same bytes');

  // Live screen and sound.
  await ev(`document.querySelector('.dock [data-tab=control]').click()`);
  await sleep(200);
  await ev(`document.getElementById('mode-screen').click()`);
  const seen = await until(() => ev(`document.getElementById('scr-state').hidden&&document.getElementById('scr').width>0`), 8000);
  const lit = await ev(`(()=>{const c=document.getElementById('scr'),x=document.createElement('canvas');x.width=64;x.height=36;const g=x.getContext('2d');g.drawImage(c,0,0,64,36);const d=g.getImageData(0,0,64,36).data;return new Set(Array.from({length:2304},(_,i)=>d[4*i]>>4)).size})()`);
  say(seen >= 0 && lit > 1, `live screen after ${seen} ms, ${lit} brightness levels in it` + (seen < 0 ? ': ' + await ev(`document.getElementById('scr-h').textContent`) : ''));
  // The PC sends only what changes: a clock in this page's own window would not. Count over 4 s.
  const m0 = await cdp('Performance.enable') && (await cdp('Performance.getMetrics')).result.metrics, t0 = Date.now();
  const rates = []; for (let i = 0; i < 4; i++) { await sleep(1000); rates.push(await ev(`document.getElementById('fps').textContent`)); }
  const m1 = (await cdp('Performance.getMetrics')).result.metrics, val = (m, n) => m.find((x) => x.name === n).value;
  console.log(`      pictures: ${rates.join(' ')}; script time ${(100 * (val(m1, 'ScriptDuration') - val(m0, 'ScriptDuration')) / ((Date.now() - t0) / 1000)).toFixed(0)} % of a processor` + (slow > 1 ? ` (${slow} times slower than this PC's)` : ''));
  await ev(`document.getElementById('scr-spk').click()`);
  const sounds = await until(() => ev(`document.getElementById('scr-spk').classList.contains('on')&&!document.getElementById('scr-mute').hidden`), 3000);
  await sleep(1500);
  say(sounds >= 0 && await ev(`document.getElementById('scr-spk').classList.contains('on')`), 'the PC\'s sound is on and stays on');
  await ev(`document.getElementById('scr-spk').click()`);
  // Pilox writes its log now and then: the counts of this run, never the text.
  const log = path.join(process.env.APPDATA, 'Pilox.test', 'pilox.log');
  const count = () => [...fs.readFileSync(log, 'latin1').split('pilox start pid=').pop().matchAll(/remote typed (\d+) chars/g)].reduce((n, m) => n + Number(m[1]), 0);
  say(await until(() => count() === typed.length, 12000) >= 0, `the PC got ${count()} of ${typed.length} typed characters`);

  // What the listener has: the page itself, and noise.
  await sleep(300);
  const phone = JSON.parse(await ev(`localStorage.getItem('pilox.phone')`)), saved1 = JSON.parse(fs.readFileSync(keyFile, 'utf8'));
  const says = heard.tapes.map((t) => { const a = Buffer.concat(t.phone); return [a, Buffer.concat(t.pc), /^GET \/ws /.test(a.toString('latin1', 0, 8)) ? unmask(a) : a]; }).flat();
  const has = (x) => says.some((b) => b.includes(x)), kb = says.reduce((n, b) => n + b.length, 0) / 1024;
  say(has('<title>Pilox Remote') && has(Buffer.from(phone.id, 'hex')), `the listener heard ${Math.round(kb / 1024)} MB on ${heard.tapes.length} connections: the page, and this phone's id`);
  const upBytes = Buffer.from(sent, 'base64');
  const secrets = { 'the PIN': saved1.pin, "the phone's key": phone.key, "the phone's key, as bytes": Buffer.from(phone.key, 'hex'), 'what was typed': typed, 'a file name': 'to pc.bin', 'the other file name': 'from pc.bin', 'the file sent': upBytes.subarray(1000, 1032), 'the file received': fs.readFileSync(want).subarray(1000, 1032), 'a picture of the screen': 'JFIF\0\x01', 'a message': '"t":"' };
  const read = Object.entries(secrets).filter(([, x]) => has(x)).map(([k]) => k);
  say(read.length === 0, 'readable in the recording: ' + (read.join(', ') || 'none of ' + Object.keys(secrets).join(', ')));
  console.log(bad ? `link: ${bad} FAILED` : 'link: PASS');
  process.exitCode = bad ? 1 : 0;
}

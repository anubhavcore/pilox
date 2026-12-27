// Checks the phone page's cryptography (assets/remote/seal.js) without a phone, about 5 s: the standards'
// own examples, a few hundred random cases against OpenSSL (Node's crypto), a whole connection between
// two sides, and what the Rust half's test uses (src/modules/deck/seal.rs, `a_whole_connection`). Prints its speed.
//   node scripts/seal.mjs
import fs from 'fs';
import vm from 'vm';
import c from 'crypto';
const file = new URL('../assets/remote/seal.js', import.meta.url);
const box = { TextEncoder, TextDecoder, Uint8Array, Uint16Array, Uint32Array, DataView, BigInt, Math, Number, JSON };
vm.createContext(box);
vm.runInContext(fs.readFileSync(file, 'utf8') + ';this.T=PiloxSeal.test', box);
const T = box.T, hex = (b) => Buffer.from(b).toString('hex'), un = (h) => new Uint8Array(Buffer.from(h, 'hex'));
let bad = 0, n = 0;
const same = (what, got, want) => { n++; if (hex(got) !== hex(want)) { bad++; console.log(`FAIL ${what}\n  got  ${hex(got).slice(0, 96)}\n  want ${hex(want).slice(0, 96)}`); } };
const t8 = (s) => new Uint8Array(Buffer.from(s));

// The standards' examples.
same('FIPS 180-4 abc', T.sha256(t8('abc')), un('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'));
same('RFC 4231 2', T.hmac(t8('Jefe'), t8('what do ya want for nothing?')), un('5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843'));
const A = un('77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a'), B = un('5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb');
same('RFC 7748 6.1 public', T.x25519(A, T.NINE), un('8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a'));
same('RFC 7748 6.1 shared', T.x25519(A, T.x25519(B, T.NINE)), un('4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742'));

// Random cases against OpenSSL, every length around a block's edge among them.
const pkcs8 = (k) => c.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b656e04220420', 'hex'), k]), format: 'der', type: 'pkcs8' });
for (let i = 0; i < 300; i++) {
  const len = i < 150 ? i : c.randomInt(1, 5000), m = new Uint8Array(c.randomBytes(len)), k = new Uint8Array(c.randomBytes(i % 90));
  same('sha256 ' + len, T.sha256(m), c.createHash('sha256').update(m).digest());
  same('hmac ' + len, T.hmac(k, m), c.createHmac('sha256', k).update(m).digest());
  const key = new Uint8Array(c.randomBytes(32)), d = new T.Direction(key), e = new T.Direction(key), kind = i & 1;
  d.n = e.n = i % 3 === 2 ? 4294967296 + i : i;
  const nonce = Buffer.alloc(12); nonce.writeBigUInt64LE(BigInt(d.n), 4);
  const o = c.createCipheriv('chacha20-poly1305', key, nonce, { authTagLength: 16 });
  const want = Buffer.concat([o.update(m), o.update(Buffer.from([kind])), o.final(), o.getAuthTag()]);
  const got = d.seal(m, kind);
  same('seal ' + len, got, want);
  const back = e.open(got.buffer.slice(0));
  if (kind) same('open ' + len, back, m);
}
// All bits set: the largest numbers the limbs meet.
{ const key = new Uint8Array(32).fill(255), m = new Uint8Array(4096).fill(255), d = new T.Direction(key), o = c.createCipheriv('chacha20-poly1305', key, Buffer.alloc(12), { authTagLength: 16 });
  same('all ones', d.seal(m, 255), Buffer.concat([o.update(m), o.update(Buffer.from([255])), o.final(), o.getAuthTag()])); }
for (let i = 0; i < 40; i++) {
  const a = c.randomBytes(32), b = c.randomBytes(32), pa = pkcs8(a), pb = pkcs8(b);
  same('x25519', T.x25519(new Uint8Array(a), T.x25519(new Uint8Array(b), T.NINE)), c.diffieHellman({ privateKey: pa, publicKey: c.createPublicKey(pb) }));
}

// A connection from fixed secrets; seal.rs expects the same bytes.
const phone = { id: '0011223344556677', key: '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f' };
const said = T.hello(phone, A), answer = new Uint8Array([1, ...T.x25519(B, T.NINE)]);
const mine = T.keys(phone, A, said, answer);
const first = mine.phone.seal(t8('{"open":"remote"}'), 0), second = mine.phone.seal(new Uint8Array([1, 2, 3]), 1), reply = mine.pc.seal(t8('{"code":200}'), 0);
console.log('hello   ' + hex(said) + '\nanswer  ' + hex(answer) + '\nfirst   ' + hex(first) + '\nsecond  ' + hex(second) + '\nreply   ' + hex(reply));
const rs = fs.readFileSync(new URL('../src/modules/deck/seal.rs', import.meta.url), 'utf8').replace(/\s+/g, '');
for (const [name, b] of [['hello', said], ['first', first], ['second', second], ['reply', reply]]) { n++; if (!rs.includes(hex(b))) { bad++; console.log(`FAIL seal.rs does not have this ${name}`); } }
// Changed, repeated, left out.
const other = () => T.keys(phone, A, said, answer).phone;
let r = other(); n += 4;
if (r.open(first.slice().buffer) !== '{"open":"remote"}') { bad++; console.log('FAIL first'); }
if (r.open(first.slice().buffer) !== null) { bad++; console.log('FAIL a repeated message was taken'); }
r = other(); if (r.open(second.slice().buffer) !== null) { bad++; console.log('FAIL a message was left out unnoticed'); }
r = other(); const ch = first.slice(); ch[3] ^= 1; if (r.open(ch.buffer) !== null) { bad++; console.log('FAIL a changed message was taken'); }

// Speed: a picture of 200 KB, and a handshake.
const d = new T.Direction(new Uint8Array(32)), pic = new Uint8Array(200 * 1024);
for (let i = 0; i < 30; i++) d.seal(pic, 1);
let t = performance.now(); for (let i = 0; i < 50; i++) d.seal(pic, 1); t = performance.now() - t;
let u = performance.now(); for (let i = 0; i < 20; i++) T.x25519(A, T.NINE); u = performance.now() - u;
console.log(`speed: ${(50 * pic.length / 1048576 / (t / 1000)).toFixed(0)} MB/s, one key step ${(u / 20).toFixed(1)} ms`);
console.log(bad ? `seal: ${bad} of ${n} FAILED` : `seal: PASS (${n} checks)`);
process.exit(bad ? 1 : 0);

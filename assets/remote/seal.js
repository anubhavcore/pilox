"use strict";
// The sealed connection between Pilox Remote and the PC (docs/ARCHITECTURE.md, 9.4 "The sealed
// connection"; the PC's half is src/modules/deck/seal.rs). A page from plain http may not use the
// browser's own cryptography (crypto.subtle needs https), so the standard algorithms are written out here:
// SHA-256 (FIPS 180-4), HMAC and HKDF (RFC 2104, 5869), X25519 (RFC 7748), ChaCha20-Poly1305 (RFC 8439).
// scripts/seal.mjs checks them against the standards' own examples and against OpenSSL.
//
// PiloxSeal.open(purpose, phone) is used like a WebSocket: onopen, onmessage, onclose, send, close. Every
// message is one WebSocket message: the encrypted text or bytes with one more byte that says which.
var PiloxSeal = (function () {
  var enc = new TextEncoder(), dec = new TextDecoder();

  function join() {
    var n = 0, i;
    for (i = 0; i < arguments.length; i++) n += arguments[i].length;
    var out = new Uint8Array(n);
    for (i = 0, n = 0; i < arguments.length; i++) { out.set(arguments[i], n); n += arguments[i].length; }
    return out;
  }
  function fromHex(h) {
    var out = new Uint8Array(h.length / 2);
    for (var i = 0; i < out.length; i++) out[i] = parseInt(h.substr(2 * i, 2), 16);
    return out;
  }

  // ---- SHA-256, HMAC, HKDF ----
  // The constants are the first 32 bits of the fractional parts of the first primes' roots.
  var K = new Uint32Array(64), H0 = new Uint32Array(8);
  (function () {
    for (var p = 2, n = 0; n < 64; p++) {
      for (var q = 2; q * q <= p && p % q; q++);
      if (q * q <= p) continue;
      if (n < 8) H0[n] = (Math.sqrt(p) % 1) * 4294967296;
      K[n++] = (Math.cbrt(p) % 1) * 4294967296;
    }
  })();
  function sha256(m) {
    var len = m.length, all = new Uint8Array(((len + 8) >> 6) * 64 + 64);
    all.set(m);
    all[len] = 128;
    var v = new DataView(all.buffer), h = H0.slice(), w = new Uint32Array(64);
    v.setUint32(all.length - 8, Math.floor(len / 536870912));
    v.setUint32(all.length - 4, (len * 8) >>> 0);
    for (var at = 0; at < all.length; at += 64) {
      var i, x, y;
      for (i = 0; i < 16; i++) w[i] = v.getUint32(at + 4 * i);
      for (; i < 64; i++) {
        x = w[i - 15]; y = w[i - 2];
        w[i] = w[i - 16] + w[i - 7] + (((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3)) +
          (((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10));
      }
      var a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], k = h[7];
      for (i = 0; i < 64; i++) {
        var t1 = (k + (((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7))) + ((e & f) ^ (~e & g)) + K[i] + w[i]) | 0;
        var t2 = ((((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10))) + ((a & b) ^ (a & c) ^ (b & c))) | 0;
        k = g; g = f; f = e; e = (d + t1) | 0; d = c; c = b; b = a; a = (t1 + t2) | 0;
      }
      h[0] += a; h[1] += b; h[2] += c; h[3] += d; h[4] += e; h[5] += f; h[6] += g; h[7] += k;
    }
    var out = new Uint8Array(32), o = new DataView(out.buffer);
    for (i = 0; i < 8; i++) o.setUint32(4 * i, h[i]);
    return out;
  }
  function hmac(key, m) {
    var k = new Uint8Array(64), pad = function (x) { return k.map(function (b) { return b ^ x; }); };
    k.set(key.length > 64 ? sha256(key) : key);
    return sha256(join(pad(0x5c), sha256(join(pad(0x36), m))));
  }
  // HKDF's first 32 bytes: one block of its output is all that is used.
  function hkdf(salt, secret, info) { return hmac(hmac(salt, secret), join(enc.encode(info), new Uint8Array([1]))); }

  // ---- X25519 ----
  var P = (1n << 255n) - 19n;
  function toNumber(b) { var n = 0n; for (var i = 31; i >= 0; i--) n = (n << 8n) | BigInt(b[i]); return n; }
  function x25519(scalar, point) {
    var s = scalar.slice();
    s[0] &= 248; s[31] = (s[31] & 127) | 64;
    var k = toNumber(s), u = (toNumber(point) & ((1n << 255n) - 1n)) % P;
    var x2 = 1n, z2 = 0n, x3 = u, z3 = 1n, t;
    for (var i = 254n; i >= 0n; i--) {
      var bit = (k >> i) & 1n;
      if (bit) { t = x2; x2 = x3; x3 = t; t = z2; z2 = z3; z3 = t; }
      var a = x2 + z2, b = x2 - z2 + P, aa = a * a % P, bb = b * b % P, e = aa - bb + P;
      var da = (x3 - z3 + P) * a % P, cb = (x3 + z3) * b % P;
      x3 = (da + cb) * (da + cb) % P;
      z3 = u * ((da - cb) * (da - cb) % P) % P;
      x2 = aa * bb % P;
      z2 = e * (aa + 121665n * e) % P;
      if (bit) { t = x2; x2 = x3; x3 = t; t = z2; z2 = z3; z3 = t; }
    }
    // z2 to the power P - 2 is its inverse.
    var r = x2, y = z2, n = P - 2n;
    for (; n; n >>= 1n) { if (n & 1n) r = r * y % P; y = y * y % P; }
    var out = new Uint8Array(32);
    for (i = 0; i < 32; i++) { out[i] = Number(r & 255n); r >>= 8n; }
    return out;
  }
  var NINE = new Uint8Array(32); NINE[0] = 9;

  // ---- ChaCha20 ----
  // XORs the key stream from block `counter` on over `data` (which starts at a multiple of 4 in its buffer).
  function chacha(key, nonce, counter, data) {
    var k0 = key[0], k1 = key[1], k2 = key[2], k3 = key[3], k4 = key[4], k5 = key[5], k6 = key[6], k7 = key[7];
    var n0 = nonce[0], n1 = nonce[1], n2 = nonce[2], len = data.length, whole = len >> 6;
    var out = new Uint32Array(data.buffer, data.byteOffset, whole << 4), last = new Uint32Array(16);
    for (var blk = 0, o = 0; blk < whole || (blk === whole && (len & 63)); blk++, o += 16, counter++) {
      var x0 = 0x61707865, x1 = 0x3320646e, x2 = 0x79622d32, x3 = 0x6b206574, x4 = k0, x5 = k1, x6 = k2, x7 = k3;
      var x8 = k4, x9 = k5, x10 = k6, x11 = k7, x12 = counter, x13 = n0, x14 = n1, x15 = n2;
      for (var i = 0; i < 10; i++) {
        x0 = (x0 + x4) | 0; x12 ^= x0; x12 = (x12 << 16) | (x12 >>> 16); x8 = (x8 + x12) | 0; x4 ^= x8; x4 = (x4 << 12) | (x4 >>> 20);
        x0 = (x0 + x4) | 0; x12 ^= x0; x12 = (x12 << 8) | (x12 >>> 24); x8 = (x8 + x12) | 0; x4 ^= x8; x4 = (x4 << 7) | (x4 >>> 25);
        x1 = (x1 + x5) | 0; x13 ^= x1; x13 = (x13 << 16) | (x13 >>> 16); x9 = (x9 + x13) | 0; x5 ^= x9; x5 = (x5 << 12) | (x5 >>> 20);
        x1 = (x1 + x5) | 0; x13 ^= x1; x13 = (x13 << 8) | (x13 >>> 24); x9 = (x9 + x13) | 0; x5 ^= x9; x5 = (x5 << 7) | (x5 >>> 25);
        x2 = (x2 + x6) | 0; x14 ^= x2; x14 = (x14 << 16) | (x14 >>> 16); x10 = (x10 + x14) | 0; x6 ^= x10; x6 = (x6 << 12) | (x6 >>> 20);
        x2 = (x2 + x6) | 0; x14 ^= x2; x14 = (x14 << 8) | (x14 >>> 24); x10 = (x10 + x14) | 0; x6 ^= x10; x6 = (x6 << 7) | (x6 >>> 25);
        x3 = (x3 + x7) | 0; x15 ^= x3; x15 = (x15 << 16) | (x15 >>> 16); x11 = (x11 + x15) | 0; x7 ^= x11; x7 = (x7 << 12) | (x7 >>> 20);
        x3 = (x3 + x7) | 0; x15 ^= x3; x15 = (x15 << 8) | (x15 >>> 24); x11 = (x11 + x15) | 0; x7 ^= x11; x7 = (x7 << 7) | (x7 >>> 25);
        x0 = (x0 + x5) | 0; x15 ^= x0; x15 = (x15 << 16) | (x15 >>> 16); x10 = (x10 + x15) | 0; x5 ^= x10; x5 = (x5 << 12) | (x5 >>> 20);
        x0 = (x0 + x5) | 0; x15 ^= x0; x15 = (x15 << 8) | (x15 >>> 24); x10 = (x10 + x15) | 0; x5 ^= x10; x5 = (x5 << 7) | (x5 >>> 25);
        x1 = (x1 + x6) | 0; x12 ^= x1; x12 = (x12 << 16) | (x12 >>> 16); x11 = (x11 + x12) | 0; x6 ^= x11; x6 = (x6 << 12) | (x6 >>> 20);
        x1 = (x1 + x6) | 0; x12 ^= x1; x12 = (x12 << 8) | (x12 >>> 24); x11 = (x11 + x12) | 0; x6 ^= x11; x6 = (x6 << 7) | (x6 >>> 25);
        x2 = (x2 + x7) | 0; x13 ^= x2; x13 = (x13 << 16) | (x13 >>> 16); x8 = (x8 + x13) | 0; x7 ^= x8; x7 = (x7 << 12) | (x7 >>> 20);
        x2 = (x2 + x7) | 0; x13 ^= x2; x13 = (x13 << 8) | (x13 >>> 24); x8 = (x8 + x13) | 0; x7 ^= x8; x7 = (x7 << 7) | (x7 >>> 25);
        x3 = (x3 + x4) | 0; x14 ^= x3; x14 = (x14 << 16) | (x14 >>> 16); x9 = (x9 + x14) | 0; x4 ^= x9; x4 = (x4 << 12) | (x4 >>> 20);
        x3 = (x3 + x4) | 0; x14 ^= x3; x14 = (x14 << 8) | (x14 >>> 24); x9 = (x9 + x14) | 0; x4 ^= x9; x4 = (x4 << 7) | (x4 >>> 25);
      }
      var to = out, at = o;
      if (blk === whole) { to = last; at = 0; }
      to[at] ^= x0 + 0x61707865; to[at + 1] ^= x1 + 0x3320646e; to[at + 2] ^= x2 + 0x79622d32; to[at + 3] ^= x3 + 0x6b206574;
      to[at + 4] ^= x4 + k0; to[at + 5] ^= x5 + k1; to[at + 6] ^= x6 + k2; to[at + 7] ^= x7 + k3;
      to[at + 8] ^= x8 + k4; to[at + 9] ^= x9 + k5; to[at + 10] ^= x10 + k6; to[at + 11] ^= x11 + k7;
      to[at + 12] ^= x12 + counter; to[at + 13] ^= x13 + n0; to[at + 14] ^= x14 + n1; to[at + 15] ^= x15 + n2;
    }
    if (len & 63) {
      var rest = new Uint8Array(last.buffer);
      for (var j = whole << 6; j < len; j++) data[j] ^= rest[j & 63];
    }
  }

  // ---- Poly1305 of `m` as RFC 8439 wants it: padded to 16, then the two lengths. In limbs of 13 bits. ----
  function poly1305(otk, m) {
    var t = new Uint16Array(otk.buffer, otk.byteOffset, 16);
    // The first half, with the bits RFC 8439 2.5 clears.
    var a0 = t[0], a1 = t[1] & 0xfff, a2 = t[2] & 0xfffc, a3 = t[3] & 0xfff, a4 = t[4] & 0xfffc, a5 = t[5] & 0xfff, a6 = t[6] & 0xfffc, a7 = t[7] & 0xfff;
    var r0 = a0 & 8191, r1 = ((a0 >>> 13) | (a1 << 3)) & 8191, r2 = ((a1 >>> 10) | (a2 << 6)) & 8191, r3 = ((a2 >>> 7) | (a3 << 9)) & 8191;
    var r4 = ((a3 >>> 4) | (a4 << 12)) & 8191, r5 = (a4 >>> 1) & 8191, r6 = ((a4 >>> 14) | (a5 << 2)) & 8191, r7 = ((a5 >>> 11) | (a6 << 5)) & 8191;
    var r8 = ((a6 >>> 8) | (a7 << 8)) & 8191, r9 = (a7 >>> 5) & 8191;
    var s1 = 5 * r1, s2 = 5 * r2, s3 = 5 * r3, s4 = 5 * r4, s5 = 5 * r5, s6 = 5 * r6, s7 = 5 * r7, s8 = 5 * r8, s9 = 5 * r9;
    var h0 = 0, h1 = 0, h2 = 0, h3 = 0, h4 = 0, h5 = 0, h6 = 0, h7 = 0, h8 = 0, h9 = 0, c, d;
    var len = m.length, end = Math.ceil(len / 16) * 16, tail = new Uint8Array(32), full = len & ~15;
    tail.set(m.subarray(full));
    var lens = new DataView(tail.buffer), at = len & 15 ? 16 : 0;
    lens.setUint32(at + 8, len, true);
    for (var i = 0; i < end + 16; i += 16) {
      var b = m, p = i;
      if (i >= full) { b = tail; p = i - full; }
      var t0 = b[p] | (b[p + 1] << 8), t1 = b[p + 2] | (b[p + 3] << 8), t2 = b[p + 4] | (b[p + 5] << 8), t3 = b[p + 6] | (b[p + 7] << 8);
      var t4 = b[p + 8] | (b[p + 9] << 8), t5 = b[p + 10] | (b[p + 11] << 8), t6 = b[p + 12] | (b[p + 13] << 8), t7 = b[p + 14] | (b[p + 15] << 8);
      h0 += t0 & 8191; h1 += ((t0 >>> 13) | (t1 << 3)) & 8191; h2 += ((t1 >>> 10) | (t2 << 6)) & 8191; h3 += ((t2 >>> 7) | (t3 << 9)) & 8191;
      h4 += ((t3 >>> 4) | (t4 << 12)) & 8191; h5 += (t4 >>> 1) & 8191; h6 += ((t4 >>> 14) | (t5 << 2)) & 8191; h7 += ((t5 >>> 11) | (t6 << 5)) & 8191;
      h8 += ((t6 >>> 8) | (t7 << 8)) & 8191; h9 += (t7 >>> 5) | 2048;
      c = 0;
      d = c + h0 * r0 + h1 * s9 + h2 * s8 + h3 * s7 + h4 * s6; c = d >>> 13; d = (d & 8191) + h5 * s5 + h6 * s4 + h7 * s3 + h8 * s2 + h9 * s1; c += d >>> 13; var d0 = d & 8191;
      d = c + h0 * r1 + h1 * r0 + h2 * s9 + h3 * s8 + h4 * s7; c = d >>> 13; d = (d & 8191) + h5 * s6 + h6 * s5 + h7 * s4 + h8 * s3 + h9 * s2; c += d >>> 13; var d1 = d & 8191;
      d = c + h0 * r2 + h1 * r1 + h2 * r0 + h3 * s9 + h4 * s8; c = d >>> 13; d = (d & 8191) + h5 * s7 + h6 * s6 + h7 * s5 + h8 * s4 + h9 * s3; c += d >>> 13; var d2 = d & 8191;
      d = c + h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * s9; c = d >>> 13; d = (d & 8191) + h5 * s8 + h6 * s7 + h7 * s6 + h8 * s5 + h9 * s4; c += d >>> 13; var d3 = d & 8191;
      d = c + h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0; c = d >>> 13; d = (d & 8191) + h5 * s9 + h6 * s8 + h7 * s7 + h8 * s6 + h9 * s5; c += d >>> 13; var d4 = d & 8191;
      d = c + h0 * r5 + h1 * r4 + h2 * r3 + h3 * r2 + h4 * r1; c = d >>> 13; d = (d & 8191) + h5 * r0 + h6 * s9 + h7 * s8 + h8 * s7 + h9 * s6; c += d >>> 13; var d5 = d & 8191;
      d = c + h0 * r6 + h1 * r5 + h2 * r4 + h3 * r3 + h4 * r2; c = d >>> 13; d = (d & 8191) + h5 * r1 + h6 * r0 + h7 * s9 + h8 * s8 + h9 * s7; c += d >>> 13; var d6 = d & 8191;
      d = c + h0 * r7 + h1 * r6 + h2 * r5 + h3 * r4 + h4 * r3; c = d >>> 13; d = (d & 8191) + h5 * r2 + h6 * r1 + h7 * r0 + h8 * s9 + h9 * s8; c += d >>> 13; var d7 = d & 8191;
      d = c + h0 * r8 + h1 * r7 + h2 * r6 + h3 * r5 + h4 * r4; c = d >>> 13; d = (d & 8191) + h5 * r3 + h6 * r2 + h7 * r1 + h8 * r0 + h9 * s9; c += d >>> 13; var d8 = d & 8191;
      d = c + h0 * r9 + h1 * r8 + h2 * r7 + h3 * r6 + h4 * r5; c = d >>> 13; d = (d & 8191) + h5 * r4 + h6 * r3 + h7 * r2 + h8 * r1 + h9 * r0; c += d >>> 13; var d9 = d & 8191;
      c = c * 5 + d0; h0 = c & 8191; h1 = d1 + (c >>> 13);
      h2 = d2; h3 = d3; h4 = d4; h5 = d5; h6 = d6; h7 = d7; h8 = d8; h9 = d9;
    }
    // The number itself, less 2^130 - 5 when it is not below it, plus the key's second half.
    var n = 0n, h = [h0, h1, h2, h3, h4, h5, h6, h7, h8, h9];
    for (i = 9; i >= 0; i--) n = (n << 13n) + BigInt(h[i]);
    n %= (1n << 130n) - 5n;
    for (i = 0; i < 8; i++) n += BigInt(t[8 + i]) << BigInt(16 * i);
    var tag = new Uint8Array(16);
    for (i = 0; i < 16; i++) { tag[i] = Number(n & 255n); n >>= 8n; }
    return tag;
  }

  // ---- One direction of a connection: its key, and a nonce that counts the messages. ----
  function Direction(key) {
    this.key = new Uint32Array(key.buffer.slice(key.byteOffset, key.byteOffset + 32));
    this.n = 0;
  }
  Direction.prototype.next = function () {
    var n = this.n++;
    return new Uint32Array([0, n >>> 0, Math.floor(n / 4294967296)]);
  };
  function tagOf(key, nonce, sealed) {
    var otk = new Uint8Array(32);
    chacha(key, nonce, 0, otk);
    return poly1305(otk, sealed);
  }
  // `data` with its kind (0 text, 1 bytes), encrypted, and the tag behind it.
  Direction.prototype.seal = function (data, kind) {
    var nonce = this.next(), out = new Uint8Array(data.length + 17), body = out.subarray(0, data.length + 1);
    out.set(data);
    out[data.length] = kind;
    chacha(this.key, nonce, 1, body);
    out.set(tagOf(this.key, nonce, body), body.length);
    return out;
  };
  // The text or the bytes of a sealed message; null for one that was changed, repeated or left out.
  Direction.prototype.open = function (buffer) {
    var all = new Uint8Array(buffer), n = all.length - 16, nonce = this.next(), i, diff = 0;
    if (n < 1) return null;
    var body = all.subarray(0, n), tag = tagOf(this.key, nonce, body);
    for (i = 0; i < 16; i++) diff |= tag[i] ^ all[n + i];
    if (diff) return null;
    chacha(this.key, nonce, 1, body);
    var data = body.subarray(0, n - 1), kind = body[n - 1];
    return kind === 0 ? dec.decode(data) : kind === 1 ? data : null;
  };

  // ---- The connection ----
  var VERSION = 1, LABEL = "pilox remote 1", NOBODY = "0000000000000000";
  function hello(phone, mine) { return join(new Uint8Array([VERSION]), fromHex(phone ? phone.id : NOBODY), x25519(mine, NINE)); }
  // Both keys, from this connection's own secret, the phone's key and all that was said in the open.
  function keys(phone, mine, said, answer) {
    var salt = sha256(join(enc.encode(LABEL), said, answer));
    var secret = join(phone ? fromHex(phone.key) : new Uint8Array(32), x25519(mine, answer.subarray(1)));
    return {
      phone: new Direction(hkdf(salt, secret, LABEL + " phone")),
      pc: new Direction(hkdf(salt, secret, LABEL + " pc"))
    };
  }

  // `purpose`: {open: "remote"} and so on; `phone`: {id, key}, or null to pair. onopen gets the PC's
  // first message; onclose gets {code, refused}: refused is why the PC said no (401: this phone is
  // not paired), 0 when it said nothing.
  function open(purpose, phone) {
    var ws = new WebSocket("ws://" + location.host + "/ws"), mine = new Uint8Array(32), said = null, k = null;
    var s = {
      readyState: 0, onopen: null, onmessage: null, onclose: null,
      get bufferedAmount() { return ws.bufferedAmount; },
      send: function (m) {
        var text = typeof m === "string";
        ws.send(k.phone.seal(text ? enc.encode(m) : m, text ? 0 : 1));
      },
      close: function () { s.readyState = 2; ws.close(1000); }
    };
    var refused = 0;
    ws.binaryType = "arraybuffer";
    ws.onopen = function () {
      crypto.getRandomValues(mine);
      said = hello(phone, mine);
      ws.send(said);
    };
    ws.onmessage = function (e) {
      if (s.readyState > 1) return;
      if (!k) {
        var a = new Uint8Array(e.data);
        if (a.length !== 33 || a[0] !== VERSION) { ws.close(); return; }
        k = keys(phone, mine, said, a);
        mine.fill(0);
        s.send(JSON.stringify(purpose));
        return;
      }
      var m = k.pc.open(e.data);
      if (m === null) { ws.close(); return; }
      if (s.readyState === 1) { if (s.onmessage) s.onmessage({ data: m }); return; }
      var first = JSON.parse(m);
      if (first.code !== 200) { refused = first.code; ws.close(1000); return; }
      s.readyState = 1;
      if (s.onopen) s.onopen(first);
    };
    ws.onclose = function (e) {
      s.readyState = 3;
      if (s.onclose) s.onclose({ code: e.code, refused: refused || (e.code === 4401 ? 401 : 0) });
    };
    return s;
  }

  return { open: open, test: { sha256: sha256, hmac: hmac, hkdf: hkdf, x25519: x25519, hello: hello, keys: keys, Direction: Direction, NINE: NINE } };
})();

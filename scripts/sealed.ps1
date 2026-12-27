# A phone for the scripts: opens the remote's sealed connections (ARCHITECTURE 9.4, "The sealed connection")
# as the phone's page does. Written apart from both other halves (assets\remote\seal.js, src\modules\deck\seal.rs),
# so a mistake the two share would show here. Dot-source it after native.ps1: every run it starts then
# knows one paired phone, $script:TestPhone ("id key"), whose key is new each time.
if (-not ('PiloxSealed' -as [type])) {
    Add-Type -ReferencedAssemblies System, System.Core, System.Numerics -TypeDefinition @'
using System;
using System.IO;
using System.Linq;
using System.Net.WebSockets;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
public sealed class PiloxSealed : IDisposable {
    [StructLayout(LayoutKind.Sequential)] struct Info { public int cb, ver; public IntPtr nonce; public int cbNonce; public IntPtr aad; public int cbAad; public IntPtr tag; public int cbTag; public IntPtr mac; public int cbMac, cbAAD; public long cbData; public int flags; }
    [DllImport("bcrypt.dll")] static extern int BCryptGenerateSymmetricKey(IntPtr alg, out IntPtr key, IntPtr obj, int cbObj, byte[] secret, int cb, int flags);
    [DllImport("bcrypt.dll")] static extern int BCryptEncrypt(IntPtr key, byte[] i, int ci, ref Info info, IntPtr iv, int civ, byte[] o, int co, out int n, int flags);
    [DllImport("bcrypt.dll")] static extern int BCryptDecrypt(IntPtr key, byte[] i, int ci, ref Info info, IntPtr iv, int civ, byte[] o, int co, out int n, int flags);
    [DllImport("bcrypt.dll")] static extern int BCryptDestroyKey(IntPtr key);
    // ChaCha20-Poly1305 with this message's number as its nonce.
    sealed class Way {
        IntPtr key; ulong n;
        public Way(byte[] k) { if (BCryptGenerateSymmetricKey((IntPtr)929, out key, IntPtr.Zero, 0, k, 32, 0) != 0) throw new Exception("no ChaCha20-Poly1305 in this Windows"); }
        ~Way() { BCryptDestroyKey(key); }
        public byte[] Run(bool seal, byte[] data) {
            int len = seal ? data.Length : data.Length - 16, got;
            if (len < 0) return null;
            byte[] nonce = new byte[12], tag = new byte[16], o = new byte[len];
            BitConverter.GetBytes(n++).CopyTo(nonce, 4);
            if (!seal) Array.Copy(data, len, tag, 0, 16);
            GCHandle a = GCHandle.Alloc(nonce, GCHandleType.Pinned), b = GCHandle.Alloc(tag, GCHandleType.Pinned);
            try {
                var f = new Info { ver = 1, nonce = a.AddrOfPinnedObject(), cbNonce = 12, tag = b.AddrOfPinnedObject(), cbTag = 16 };
                f.cb = Marshal.SizeOf(f);
                int st = seal ? BCryptEncrypt(key, data, len, ref f, IntPtr.Zero, 0, o, len, out got, 0) : BCryptDecrypt(key, data, len, ref f, IntPtr.Zero, 0, o, len, out got, 0);
                if (st != 0) return null;
            }
            finally { a.Free(); b.Free(); }
            return seal ? o.Concat(tag).ToArray() : o;
        }
    }
    // X25519 (RFC 7748) with whole numbers.
    static readonly BigInteger P = BigInteger.Pow(2, 255) - 19;
    static BigInteger Mod(BigInteger v) { v %= P; return v.Sign < 0 ? v + P : v; }
    static BigInteger Num(byte[] b) { return new BigInteger(b.Concat(new byte[] { 0 }).ToArray()); }
    public static byte[] X25519(byte[] scalar, byte[] point) {
        byte[] s = (byte[])scalar.Clone(), u8 = (byte[])point.Clone();
        s[0] &= 248; s[31] = (byte)((s[31] & 127) | 64); u8[31] &= 127;
        BigInteger k = Num(s), u = Mod(Num(u8)), x2 = 1, z2 = 0, x3 = u, z3 = 1, t;
        for (int i = 254; i >= 0; i--) {
            bool bit = !((k >> i) & 1).IsZero;
            if (bit) { t = x2; x2 = x3; x3 = t; t = z2; z2 = z3; z3 = t; }
            BigInteger a = x2 + z2, b = x2 - z2, aa = Mod(a * a), bb = Mod(b * b), e = aa - bb, da = Mod((x3 - z3) * a), cb = Mod((x3 + z3) * b);
            x3 = Mod((da + cb) * (da + cb)); z3 = Mod(u * Mod((da - cb) * (da - cb))); x2 = Mod(aa * bb); z2 = Mod(e * (aa + 121665 * e));
            if (bit) { t = x2; x2 = x3; x3 = t; t = z2; z2 = z3; z3 = t; }
        }
        byte[] r = Mod(x2 * BigInteger.ModPow(z2, P - 2, P)).ToByteArray(), o = new byte[32];
        Array.Copy(r, o, Math.Min(32, r.Length));
        return o;
    }
    static byte[] Hex(string h) { return Enumerable.Range(0, h.Length / 2).Select(i => Convert.ToByte(h.Substring(2 * i, 2), 16)).ToArray(); }
    static byte[] Mac(byte[] key, params byte[][] parts) { using (var m = new HMACSHA256(key)) return m.ComputeHash(parts.SelectMany(x => x).ToArray()); }
    const string Label = "pilox remote 1";
    static byte[] T(string s) { return Encoding.UTF8.GetBytes(s); }

    ClientWebSocket ws = new ClientWebSocket();
    Way to, from;
    /// 0 until the PC has answered; 200 when it is open, else why not (401: not paired).
    public int Code;
    /// The PC's first message.
    public string First = "";
    public string State { get { return Code == 200 ? ws.State.ToString() : "Refused " + Code; } }

    /// `phone`: "id key", or "" to pair. Sends `open` and leaves the PC's answer to Answer().
    public static PiloxSealed Begin(int port, string phone, string open, int ms) {
        var c = new PiloxSealed();
        string[] p = (phone ?? "").Split(' ');
        byte[] id = p.Length == 2 ? Hex(p[0]) : new byte[8], key = p.Length == 2 ? Hex(p[1]) : new byte[32], mine = new byte[32], nine = new byte[32];
        nine[0] = 9;
        using (var r = RandomNumberGenerator.Create()) r.GetBytes(mine);
        try {
            c.ws.Options.SetRequestHeader("Origin", "http://127.0.0.1:" + port);
            if (!c.ws.ConnectAsync(new Uri("ws://127.0.0.1:" + port + "/ws"), CancellationToken.None).Wait(ms)) return c;
            byte[] said = new byte[] { 1 }.Concat(id).Concat(X25519(mine, nine)).ToArray();
            c.Raw(said);
            WebSocketMessageType kind;
            byte[] answer = c.RawReceive(ms, out kind);
            if (answer == null || answer.Length != 33) return c;
            byte[] salt; using (var h = SHA256.Create()) salt = h.ComputeHash(T(Label).Concat(said).Concat(answer).ToArray());
            byte[] prk = Mac(salt, key, X25519(mine, answer.Skip(1).ToArray())), one = new byte[] { 1 };
            c.to = new Way(Mac(prk, T(Label + " phone"), one)); c.from = new Way(Mac(prk, T(Label + " pc"), one));
            c.Raw(c.to.Run(true, T(open).Concat(new byte[] { 0 }).ToArray()));
        }
        catch (AggregateException) { }
        return c;
    }
    public int Answer(int ms) {
        int kind;
        byte[] b = from == null ? null : Receive(ms, out kind);
        if (b != null) { First = Encoding.UTF8.GetString(b); Code = int.Parse(System.Text.RegularExpressions.Regex.Match(First, "\"code\":(\\d+)").Groups[1].Value); }
        else if ((int?)ws.CloseStatus == 4401) Code = 401;
        return Code;
    }
    public static PiloxSealed Open(int port, string phone, string open, int ms) { var c = Begin(port, phone, open, ms); c.Answer(ms); return c; }

    void Raw(byte[] b) { ws.SendAsync(new ArraySegment<byte>(b), WebSocketMessageType.Binary, true, CancellationToken.None).Wait(3000); }
    // A message, or null: closed, or nothing in time (the socket is then given up, as .NET does).
    byte[] RawReceive(int ms, out WebSocketMessageType kind) {
        kind = WebSocketMessageType.Close;
        var o = new MemoryStream(); var buf = new byte[262144];
        using (var stop = new CancellationTokenSource(ms)) {
            try {
                while (true) {
                    var r = ws.ReceiveAsync(new ArraySegment<byte>(buf), stop.Token).Result;
                    kind = r.MessageType;
                    if (kind == WebSocketMessageType.Close) return null;
                    o.Write(buf, 0, r.Count);
                    if (r.EndOfMessage) return o.ToArray();
                }
            }
            catch (AggregateException) { return null; }
            catch (InvalidOperationException) { return null; }
        }
    }
    public void Send(byte[] data, int kind) {
        if (ws.State != WebSocketState.Open) return;
        var b = new byte[data.Length + 1]; data.CopyTo(b, 0); b[data.Length] = (byte)kind;
        try { Raw(to.Run(true, b)); } catch (AggregateException) { }
    }
    /// kind: 0 text, 1 bytes.
    public byte[] Receive(int ms, out int kind) {
        WebSocketMessageType k; kind = -1;
        if (ws.State != WebSocketState.Open) return null;
        byte[] b = RawReceive(ms, out k);
        if (b == null) return null;
        b = from.Run(false, b);
        if (b == null || b.Length == 0) throw new Exception("a message from the PC did not open");
        kind = b[b.Length - 1];
        Array.Resize(ref b, b.Length - 1);
        return b;
    }
    /// Closes as a browser does: the close first, then reads (and drops) what the PC still sends until its own.
    /// Not CloseAsync: .NET Framework's throws on a frame already on the wire and aborts the socket.
    public void Close() {
        try {
            if (ws.State == WebSocketState.Open) {
                ws.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, "done", CancellationToken.None).Wait(3000);
                WebSocketMessageType k; while (ws.State == WebSocketState.CloseSent && RawReceive(3000, out k) != null) { }
            }
        }
        catch (AggregateException) { }
        ws.Dispose();
    }
    /// Gone without a word.
    public void Dispose() { ws.Dispose(); }
}
'@
}
$script:TestPhone = & {
    $b = New-Object byte[] 40; $r = [Security.Cryptography.RandomNumberGenerator]::Create(); $r.GetBytes($b); $r.Dispose()
    $h = -join ($b | ForEach-Object { $_.ToString('x2') })
    $h.Substring(0, 16) + ' ' + $h.Substring(16)
}
# The PC's address in a test run, or 0 while the remote is off.
function Get-RemotePort {
    $f = Join-Path $script:TestDataDir 'deck-url.txt'
    if ((Test-Path $f) -and (Get-Content $f -Raw).Trim() -match '^http://127\.0\.0\.1:(\d+)/$') { return [int]$Matches[1] }
    return 0
}
function Open-Sealed([int]$Port, [string]$Phone, [string]$Open, [int]$Ms = 5000) { return [PiloxSealed]::Open($Port, $Phone, $Open, $Ms) }
# Why the PC refuses this (200: it does not).
function Get-Refusal([int]$Port, [string]$Phone, [string]$Open) { $c = Open-Sealed $Port $Phone $Open; $n = $c.Code; $c.Close(); return $n }
# Pairs with this PIN: @{ code; phone } ("id key" once it is allowed).
function Send-Pairing([int]$Port, [string]$Pin) {
    $c = Open-Sealed $Port '' ('{"open":"pair","pin":"' + $Pin + '"}') 8000
    $phone = if ($c.Code -eq 200) { $j = $c.First | ConvertFrom-Json; "$($j.id) $($j.key)" } else { '' }
    $c.Close()
    return @{ code = $c.Code; phone = $phone }
}

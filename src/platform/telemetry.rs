//! Telemetry sampler (ARCHITECTURE §9.6): exists only while the game strip shows, the PC-stats
//! widget is pinned or the island's Widgets tab is visible. CPU from PDH "% Processor
//! Utility", GPU from the kernel's per-node running time (D3DKMTQueryStatistics, the busiest
//! engine node of any adapter), RAM from GlobalMemoryStatusEx, network from the interface
//! counters, GPU temperature from NVAPI when the NVIDIA driver is present and asked for. FPS
//! comes from the ETW present counter (platform/etw.rs) in Pilox itself.
//!
//! GPU is not read from PDH "GPU Engine": that counter has one instance per process and engine
//! (868 on the owner's PC), and formatting them cost the child up to 62.5 ms of CPU per 10 s
//! (Phase 7 verification). The node statistics are a few calls per adapter whatever runs.
//!
//! The counters are read in a child process (`pilox.exe --sampler <flags>`, one text
//! line a second on stdout): PDH loads performance providers and keeps their state after the
//! query is closed (measured +3.5 MB private bytes and +8 handles left in Pilox after one
//! PC-stats session), so like the badge and thumbnail lookups it runs where it can be thrown
//! away whole. In Pilox a reader thread turns each line into a sample for T0; dropping the
//! sampler kills the child and joins the thread.

use std::thread::JoinHandle;

use windows::core::{w, PCSTR, PCWSTR};
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYSTATISTICS,
    D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_NODE, D3DKMT_QUERYSTATISTICS_QUERY_NODE,
};
use windows::Win32::Foundation::{FreeLibrary, LUID, NTSTATUS};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IF_OPER_STATUS;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use super::{Event, Wait};
use crate::modules::widgets::cells::Stats;

/// Sample period (docs/RULES.md §3: anything periodic runs at most once a second, only while
/// what it feeds is visible).
const PERIOD_MS: u32 = 1000;
/// Period when only the System stats widget reads the numbers: its rings need no more, and
/// the child wakes half as often.
const SLOW_PERIOD_MS: u32 = 2000;
/// Display adapters enumerated: capped (a PC has one to three, plus the basic render driver).
const MAX_ADAPTERS: usize = 16;
/// Engine nodes read per sample over all adapters: capped (a GPU has about 5 to 40).
const MAX_NODES: usize = 256;
/// IF_TYPE_SOFTWARE_LOOPBACK.
const IF_LOOPBACK: u32 = 24;

/// What the sampler measures besides CPU, GPU, RAM and network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Read the GPU temperature (NVAPI). Only in the game strip: on a hybrid laptop the query
    /// may wake the discrete GPU, which a game already uses anyway.
    pub gpu_temp: bool,
    /// An ETW session counts presents (platform/etw.rs).
    pub fps: bool,
    /// Read the interface counters. Only for the PC-stats widget, the one place the rates
    /// show: GetIfTable2 was the costliest read of a sample (2 to 10 M cycles, measured).
    pub net: bool,
    /// One sample every 2 s instead of every second (only the System stats widget shows).
    pub slow: bool,
    /// Each sample carries the PC's thread count, read on the reader thread (only while a
    /// phone shows Pilox Remote's System tab).
    pub threads: bool,
}

/// The child's argument: three digits, GPU temperature, network, slow ("100" in the strip).
/// Pure.
pub fn child_flags(o: &Options) -> &'static str {
    const FLAGS: [&str; 8] = ["000", "001", "010", "011", "100", "101", "110", "111"];
    FLAGS[(usize::from(o.gpu_temp) << 2) | (usize::from(o.net) << 1) | usize::from(o.slow)]
}

/// The inverse of `child_flags`: (gpu temperature, network, slow); None for anything else.
/// Pure.
pub fn parse_child_flags(s: &str) -> Option<(bool, bool, bool)> {
    let b = s.as_bytes();
    let d = |c: u8| match c {
        b'0' => Some(false),
        b'1' => Some(true),
        _ => None,
    };
    match b {
        [t, n, p] => Some((d(*t)?, d(*n)?, d(*p)?)),
        _ => None,
    }
}

pub struct Sampler {
    child: std::process::Child,
    thread: Option<JoinHandle<()>>,
}

impl Sampler {
    /// `sink` gets one sample a second (the first after one period, once counters have a
    /// baseline).
    pub fn start(opts: Options, sink: fn(Stats)) -> windows::core::Result<Self> {
        use std::process::{Command, Stdio};
        let exe = std::env::current_exe().map_err(|_| super::spawn_error())?;
        let mut child = Command::new(exe)
            .args(["--sampler", child_flags(&opts)])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| super::spawn_error())?;
        let Some(out) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(super::spawn_error());
        };
        let (fps, threads) = (opts.fps, opts.threads);
        let thread = std::thread::Builder::new()
            .name("pilox-sampler".into())
            .stack_size(64 * 1024)
            .spawn(move || read(out, fps, threads, sink))
            .map_err(|_| super::spawn_error());
        let thread = match thread {
            Ok(t) => t,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        crate::log!(
            "telemetry: sampler started (gpu_temp={} fps={} net={} slow={} threads={})",
            opts.gpu_temp,
            opts.fps,
            opts.net,
            opts.slow,
            opts.threads
        );
        Ok(Self {
            child,
            thread: Some(thread),
        })
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        // Ending the child closes its stdout, which ends the reader thread.
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Characters of one sample line read (they are far shorter): capped.
const MAX_LINE: usize = 256;

/// Reader thread: one line a second from the child, FPS from the ETW counter, the thread count.
fn read(out: std::process::ChildStdout, fps: bool, threads: bool, sink: fn(Stats)) {
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(out);
    let mut line = String::with_capacity(MAX_LINE);
    let mut last = std::time::Instant::now();
    if fps {
        super::etw::take_presents();
    }
    loop {
        line.clear();
        match std::io::Read::take(&mut reader, MAX_LINE as u64).read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Some(mut s) = parse_line(&line) else {
            continue;
        };
        let secs = last.elapsed().as_secs_f32().max(0.001);
        last = std::time::Instant::now();
        if fps {
            s.fps = Some(super::etw::take_presents() as f32 / secs);
        }
        if threads {
            s.threads = super::system::thread_count();
        }
        sink(s);
    }
}

/// One sample as a line: cpu gpu ram temp down up, "-" for a missing value. Pure.
pub fn format_line(s: &Stats) -> String {
    let f = |v: Option<f32>| v.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
    let (d, u) = s.net.map_or((None, None), |(d, u)| (Some(d), Some(u)));
    let g = |v: Option<f64>| v.map_or_else(|| "-".to_string(), |v| format!("{v:.0}"));
    format!(
        "{} {} {} {} {} {}\n",
        f(s.cpu),
        f(s.gpu),
        f(s.ram),
        f(s.gpu_temp),
        g(d),
        g(u)
    )
}

/// The inverse of `format_line`; None for a malformed line. Pure.
pub fn parse_line(line: &str) -> Option<Stats> {
    let mut it = line.split_whitespace();
    let mut next = || -> Option<Option<f64>> {
        let t = it.next()?;
        Some(if t == "-" {
            None
        } else {
            Some(t.parse::<f64>().ok().filter(|v| v.is_finite())?)
        })
    };
    let (cpu, gpu, ram, temp, down, up) = (next()?, next()?, next()?, next()?, next()?, next()?);
    let f = |v: Option<f64>| v.map(|v| v as f32);
    Some(Stats {
        cpu: f(cpu),
        gpu: f(gpu),
        ram: f(ram),
        gpu_temp: f(temp),
        fps: None,
        net: down.zip(up),
        threads: None,
    })
}

/// A PDH query with the CPU counter; closed on drop.
struct Pdh {
    query: PDH_HQUERY,
    cpu: PDH_HCOUNTER,
}

impl Pdh {
    fn open() -> Option<Pdh> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: out-pointer is a live local; the query is closed in Drop (or below).
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut cpu = PDH_HCOUNTER::default();
        let path = w!("\\Processor Information(_Total)\\% Processor Utility");
        // SAFETY: live query; the path is a static wide string; out-pointer is a local.
        if unsafe { PdhAddEnglishCounterW(query, path, 0, &mut cpu) } != 0 {
            // SAFETY: closes the query opened above, once.
            unsafe { PdhCloseQuery(query) };
            return None;
        }
        // SAFETY: live query; the first collection is the baseline of rate counters.
        unsafe { PdhCollectQueryData(query) };
        Some(Pdh { query, cpu })
    }

    fn sample(&self) -> Option<f32> {
        // SAFETY: live query owned by self.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: live counter; out-pointer is a local; doubleValue is the member PDH writes
        // for PDH_FMT_DOUBLE.
        let ok = unsafe { PdhGetFormattedCounterValue(self.cpu, PDH_FMT_DOUBLE, None, &mut v) };
        (ok == 0).then(|| (unsafe { v.Anonymous.doubleValue } as f32).clamp(0.0, 100.0))
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        // SAFETY: closes the query this value opened, with its counter, exactly once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// The three kernel-statistics entry points of gdi32.dll, resolved in the sampler child only:
/// importing them statically made every Pilox process load dxcore.dll and crypt32.dll at
/// start-up (+0.46 MB working set before the start-up trim, measured: 29.59 -> 30.05 MB).
struct Kmt {
    module: windows::Win32::Foundation::HMODULE,
    enum_adapters: EnumAdaptersFn,
    close_adapter: CloseAdapterFn,
    query_statistics: QueryStatisticsFn,
}

type EnumAdaptersFn = unsafe extern "system" fn(*mut D3DKMT_ENUMADAPTERS2) -> NTSTATUS;
type CloseAdapterFn = unsafe extern "system" fn(*const D3DKMT_CLOSEADAPTER) -> NTSTATUS;
type QueryStatisticsFn = unsafe extern "system" fn(*const D3DKMT_QUERYSTATISTICS) -> NTSTATUS;

impl Kmt {
    fn load() -> Option<Kmt> {
        // SAFETY: gdi32.dll from System32 by name; each export is checked for null and has the
        // documented signature it is transmuted to (the windows crate's declarations).
        unsafe {
            let module = LoadLibraryW(w!("gdi32.dll")).ok()?;
            let get = |name: &std::ffi::CStr| GetProcAddress(module, PCSTR(name.as_ptr().cast()));
            let (Some(e), Some(c), Some(q)) = (
                get(c"D3DKMTEnumAdapters2"),
                get(c"D3DKMTCloseAdapter"),
                get(c"D3DKMTQueryStatistics"),
            ) else {
                let _ = FreeLibrary(module);
                return None;
            };
            Some(Kmt {
                module,
                enum_adapters: std::mem::transmute::<RawProc, EnumAdaptersFn>(e),
                close_adapter: std::mem::transmute::<RawProc, CloseAdapterFn>(c),
                query_statistics: std::mem::transmute::<RawProc, QueryStatisticsFn>(q),
            })
        }
    }

    /// One D3DKMTQueryStatistics call; the kernel writes the result into `q`.
    fn query(&self, q: &mut D3DKMT_QUERYSTATISTICS) -> bool {
        // SAFETY: `q` is a live, initialised request; the pointer comes from a unique borrow,
        // so the kernel may write QueryResult through it.
        unsafe { (self.query_statistics)((q as *mut D3DKMT_QUERYSTATISTICS).cast_const()) }.0 >= 0
    }
}

impl Drop for Kmt {
    fn drop(&mut self) {
        // SAFETY: releases the reference `load` took, once.
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Every engine node of every display adapter. Holds no kernel handle: adapters are addressed
/// by LUID.
struct GpuNodes {
    kmt: Kmt,
    nodes: Vec<(LUID, u32)>,
    times: NodeTimes,
    start: std::time::Instant,
}

impl GpuNodes {
    fn open() -> Option<GpuNodes> {
        let kmt = Kmt::load()?;
        let mut e = D3DKMT_ENUMADAPTERS2::default();
        // SAFETY: a null array asks for the adapter count only.
        if unsafe { (kmt.enum_adapters)(&mut e) }.0 < 0 {
            return None;
        }
        let mut infos =
            vec![D3DKMT_ADAPTERINFO::default(); (e.NumAdapters as usize).min(MAX_ADAPTERS)];
        e.NumAdapters = infos.len() as u32;
        e.pAdapters = infos.as_mut_ptr();
        // SAFETY: the array holds NumAdapters entries for the kernel to fill.
        let ok = unsafe { (kmt.enum_adapters)(&mut e) }.0 >= 0;
        infos.truncate(if ok { e.NumAdapters as usize } else { 0 });
        let mut nodes = Vec::new();
        for a in &infos {
            let close = D3DKMT_CLOSEADAPTER {
                hAdapter: a.hAdapter,
            };
            // SAFETY: the enumeration opened this adapter handle; it is closed once, here.
            let _ = unsafe { (kmt.close_adapter)(&close) };
            let mut q = D3DKMT_QUERYSTATISTICS {
                Type: D3DKMT_QUERYSTATISTICS_ADAPTER,
                AdapterLuid: a.AdapterLuid,
                ..Default::default()
            };
            if !kmt.query(&mut q) {
                continue;
            }
            // SAFETY: an adapter query fills AdapterInformation.
            let count = unsafe { q.QueryResult.AdapterInformation.NodeCount };
            for id in 0..count {
                if nodes.len() < MAX_NODES {
                    nodes.push((a.AdapterLuid, id));
                }
            }
        }
        if nodes.is_empty() {
            return None;
        }
        let mut g = GpuNodes {
            kmt,
            times: NodeTimes::new(nodes.len()),
            nodes,
            start: std::time::Instant::now(),
        };
        // The baseline: every node once.
        g.sample();
        Some(g)
    }

    /// The busiest node's share since the last sample; reads only the nodes `NodeTimes` asks
    /// for. A node that cannot be read is skipped this time.
    fn sample(&mut self) -> Option<f32> {
        let mut busiest: Option<f32> = None;
        for (i, (luid, id)) in self.nodes.iter().enumerate() {
            if !self.times.due(i) {
                continue;
            }
            let mut q = D3DKMT_QUERYSTATISTICS {
                Type: D3DKMT_QUERYSTATISTICS_NODE,
                AdapterLuid: *luid,
                ..Default::default()
            };
            q.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: *id };
            if !self.kmt.query(&mut q) {
                continue;
            }
            // SAFETY: a node query fills NodeInformation.
            let running = unsafe { q.QueryResult.NodeInformation.GlobalInformation.RunningTime };
            let t = i64::try_from(self.start.elapsed().as_nanos() / 100).unwrap_or(i64::MAX);
            if let Some(v) = self.times.record(i, running, t) {
                busiest = Some(busiest.map_or(v, |b| b.max(v)));
            }
        }
        self.times.end_sample();
        busiest.or(Some(0.0))
    }
}

/// Every this many samples all nodes are read; in between only those that ran at their last
/// reading. Most of a GPU's 20 to 50 nodes (video, copy and compute engines) stay idle during
/// a game, and each node query costs a kernel call (48 nodes were 1.1-3.5 M cycles a sample on
/// the owner's PC, measured).
pub const RESCAN_EVERY: u32 = 10;

/// Per-node bookkeeping of the GPU reading. Pure: the caller does the kernel queries.
pub struct NodeTimes {
    /// Running time at the node's last reading and when that was, both in 100 ns units.
    last: Vec<Option<(i64, i64)>>,
    /// The node ran between its last two readings.
    busy: Vec<bool>,
    sample: u32,
}

impl NodeTimes {
    pub fn new(nodes: usize) -> Self {
        Self {
            last: vec![None; nodes],
            busy: vec![true; nodes],
            sample: 0,
        }
    }

    /// Whether node `i` is read in the current sample.
    pub fn due(&self, i: usize) -> bool {
        self.busy.get(i).copied().unwrap_or(false) || self.sample.is_multiple_of(RESCAN_EVERY)
    }

    /// Node `i` read `running` at `t`: its share of the time since its own last reading, in
    /// percent (None for its first reading).
    pub fn record(&mut self, i: usize, running: i64, t: i64) -> Option<f32> {
        let slot = self.last.get_mut(i)?;
        let share = slot.and_then(|(r0, t0)| {
            let ran = running.saturating_sub(r0).max(0);
            self.busy[i] = ran > 0;
            node_share(ran, t.saturating_sub(t0))
        });
        *slot = Some((running, t));
        share
    }

    pub fn end_sample(&mut self) {
        self.sample = self.sample.wrapping_add(1);
    }
}

/// A node that ran `ran` of a `period` (both 100 ns units), in percent, at most 100. Pure.
pub fn node_share(ran: i64, period: i64) -> Option<f32> {
    (period > 0).then(|| (ran.max(0) as f64 / period as f64 * 100.0).clamp(0.0, 100.0) as f32)
}

/// The GPU temperature is read every tenth sample: NVAPI's thermal query costs about 4 M
/// cycles a call (measured), more than the rest of a sample, and the temperature moves slowly.
/// Pure.
pub fn temperature_due(sample: u32) -> bool {
    sample.is_multiple_of(10)
}

/// Installed memory the OS can use, GiB (what Task Manager calls GB). One call, no I/O: read
/// once by the System Stats card to turn the sampled load into "11.4 GB".
pub fn total_ram_gib() -> Option<f32> {
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: out-pointer is a live local with dwLength set.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some((m.ullTotalPhys as f64 / f64::from(1u32 << 30)) as f32).filter(|g| *g > 0.0)
}

fn memory_load() -> Option<f32> {
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: out-pointer is a live local with dwLength set.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(m.dwMemoryLoad as f32)
}

/// Bytes received and sent over every connected hardware interface.
fn net_octets() -> Option<(u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: out-pointer is a local; the table is freed below exactly once.
    unsafe {
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return None;
        }
        let n = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), n);
        let mut sum = (0u64, 0u64);
        for r in rows {
            let hardware = r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
            if hardware && r.Type != IF_LOOPBACK && r.OperStatus == IF_OPER_STATUS(1) {
                sum.0 = sum.0.wrapping_add(r.InOctets);
                sum.1 = sum.1.wrapping_add(r.OutOctets);
            }
        }
        FreeMibTable(table as *const _);
        Some(sum)
    }
}

/// NVAPI loaded for the sampler's lifetime (GPU temperature); unloaded on drop.
struct Nvapi {
    module: windows::Win32::Foundation::HMODULE,
    gpu: *mut core::ffi::c_void,
    thermal: ThermalFn,
    unload: Option<Plain>,
}

/// NV_GPU_THERMAL_SETTINGS version 2.
#[repr(C)]
struct Thermal {
    version: u32,
    count: u32,
    sensors: [Sensor; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sensor {
    controller: i32,
    min: u32,
    max: u32,
    current: u32,
    target: i32,
}

type QueryInterface = unsafe extern "C" fn(u32) -> *mut core::ffi::c_void;
type Plain = unsafe extern "C" fn() -> i32;
type EnumGpus = unsafe extern "C" fn(*mut *mut core::ffi::c_void, *mut u32) -> i32;
type ThermalFn = unsafe extern "C" fn(*mut core::ffi::c_void, u32, *mut Thermal) -> i32;
type RawProc = unsafe extern "system" fn() -> isize;

impl Nvapi {
    fn load() -> Option<Nvapi> {
        // SAFETY: loads the vendor library by name (System32 only when the driver installed
        // it); every entry point is resolved through its documented query function and
        // checked for null before it is transmuted to its known signature.
        unsafe {
            let module = LoadLibraryW(w!("nvapi64.dll")).ok()?;
            let Some(q) = GetProcAddress(module, PCSTR(c"nvapi_QueryInterface".as_ptr().cast()))
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            let q = std::mem::transmute::<RawProc, QueryInterface>(q);
            let get = |id: u32| {
                let p = q(id);
                (!p.is_null()).then_some(p)
            };
            let (Some(init), Some(enum_gpus), Some(thermal)) =
                (get(0x0150_E828), get(0xE5AC_921F), get(0xE364_0A56))
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            let init = std::mem::transmute::<*mut core::ffi::c_void, Plain>(init);
            let enum_gpus = std::mem::transmute::<*mut core::ffi::c_void, EnumGpus>(enum_gpus);
            let unload =
                get(0xD22B_DD7E).map(|p| std::mem::transmute::<*mut core::ffi::c_void, Plain>(p));
            let mut gpus = [std::ptr::null_mut::<core::ffi::c_void>(); 64];
            let mut n = 0u32;
            if init() != 0 || enum_gpus(gpus.as_mut_ptr(), &mut n) != 0 || n == 0 {
                if let Some(u) = unload {
                    u();
                }
                let _ = FreeLibrary(module);
                return None;
            }
            Some(Nvapi {
                module,
                gpu: gpus[0],
                thermal: std::mem::transmute::<*mut core::ffi::c_void, ThermalFn>(thermal),
                unload,
            })
        }
    }

    fn temperature(&self) -> Option<f32> {
        let mut t = Thermal {
            version: std::mem::size_of::<Thermal>() as u32 | (2 << 16),
            count: 0,
            sensors: [Sensor::default(); 3],
        };
        // SAFETY: the GPU handle came from NvAPI_EnumPhysicalGPUs; `t` is a correctly sized and
        // versioned structure; sensor index 15 is NVAPI_THERMAL_TARGET_ALL.
        let r = unsafe { (self.thermal)(self.gpu, 15, &mut t) };
        (r == 0 && t.count > 0).then(|| t.sensors[0].current as f32)
    }
}

impl Drop for Nvapi {
    fn drop(&mut self) {
        // SAFETY: unloads what `load` initialised, then frees the library, once.
        unsafe {
            if let Some(u) = self.unload {
                u();
            }
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Network rate from two octet counts `secs` apart, bytes per second. Pure.
pub fn rate(prev: (u64, u64), now: (u64, u64), secs: f64) -> (f64, f64) {
    if secs <= 0.0 {
        return (0.0, 0.0);
    }
    (
        now.0.saturating_sub(prev.0) as f64 / secs,
        now.1.saturating_sub(prev.1) as f64 / secs,
    )
}

/// `pilox.exe --sampler <gpu temp 0|1><network 0|1><slow 0|1>`: the child half. Writes one line
/// a period until its stdout is closed (the parent killed it or went away). No log, no window.
pub fn child_main(gpu_temp: bool, read_net: bool, slow: bool) -> i32 {
    let period = if slow { SLOW_PERIOD_MS } else { PERIOD_MS };
    use std::io::Write;
    let pdh = Pdh::open();
    let mut gpu = GpuNodes::open();
    let nv = if gpu_temp { Nvapi::load() } else { None };
    let Ok(tick) = Event::new(true) else {
        return 1;
    };
    let octets = || if read_net { net_octets() } else { None };
    let mut net = octets();
    let mut last = std::time::Instant::now();
    let mut out = std::io::stdout().lock();
    let mut temp = None;
    let mut n: u32 = 0;
    loop {
        // Never signalled: a plain timed wait without polling anything else.
        if matches!(tick.wait(Some(period)), Wait::Failed) {
            return 1;
        }
        let secs = last.elapsed().as_secs_f64();
        last = std::time::Instant::now();
        let cpu = pdh.as_ref().and_then(Pdh::sample);
        let gpu = gpu.as_mut().and_then(GpuNodes::sample);
        let now = octets();
        let net_rate = match (net, now) {
            (Some(a), Some(b)) => Some(rate(a, b, secs)),
            _ => None,
        };
        net = now;
        if temperature_due(n) {
            temp = nv.as_ref().and_then(Nvapi::temperature);
        }
        n = n.wrapping_add(1);
        let s = Stats {
            cpu,
            gpu,
            ram: memory_load(),
            gpu_temp: temp,
            fps: None,
            net: net_rate,
            threads: None,
        };
        if out
            .write_all(format_line(&s).as_bytes())
            .and_then(|()| out.flush())
            .is_err()
        {
            return 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One second is 10 000 000 units of 100 ns.
    const S: i64 = 10_000_000;

    #[test]
    fn node_share_of_a_period() {
        assert_eq!(node_share(S / 4, S), Some(25.0));
        assert_eq!(node_share(6 * S / 10, 2 * S), Some(30.0));
        // Running time past the period (the reading lagged) is clamped to 100 %.
        assert_eq!(node_share(S + S / 10, S), Some(100.0));
        assert_eq!(node_share(i64::MAX, 1), Some(100.0));
        assert_eq!(node_share(-5, S), Some(0.0));
        assert_eq!(node_share(S, 0), None);
        assert_eq!(node_share(S, -1), None);
    }

    /// Reads the nodes `times` asks for at `t` from `running` and returns (the busiest share,
    /// which nodes were read), as GpuNodes::sample does with the kernel's numbers.
    fn sample(times: &mut NodeTimes, running: &[i64], t: i64) -> (Option<f32>, Vec<usize>) {
        let mut best: Option<f32> = None;
        let mut read = Vec::new();
        for (i, r) in running.iter().enumerate() {
            if times.due(i) {
                read.push(i);
                if let Some(v) = times.record(i, *r, t) {
                    best = Some(best.map_or(v, |b| b.max(v)));
                }
            }
        }
        times.end_sample();
        (best, read)
    }

    #[test]
    fn the_busiest_node_wins_and_quiet_nodes_are_read_on_rescans() {
        let mut n = NodeTimes::new(3);
        // Baseline: every node, no share yet.
        assert_eq!(sample(&mut n, &[0, 50 * S, 7], 0), (None, vec![0, 1, 2]));
        // Node 0 ran 0.25 s, node 1 (another adapter) 0.6 s, node 2 not at all.
        let (v, read) = sample(&mut n, &[S / 4, 50 * S + 6 * S / 10, 7], S);
        assert_eq!((v, read), (Some(60.0), vec![0, 1, 2]));
        // Node 2 is quiet now: samples 2..9 read nodes 0 and 1 only.
        let mut r = [S / 4, 50 * S + 6 * S / 10, 7];
        for k in 2..RESCAN_EVERY as i64 {
            r[0] += S / 10;
            r[1] += S / 5;
            let (v, read) = sample(&mut n, &r, k * S);
            assert_eq!((v, read), (Some(20.0), vec![0, 1]), "sample {k}");
        }
        // The rescan reads node 2 too: it ran 1 s of the 9 s since its last reading.
        r[0] += S / 10;
        r[1] += S / 5;
        r[2] += S;
        let (v, read) = sample(&mut n, &r, RESCAN_EVERY as i64 * S);
        assert_eq!(read, vec![0, 1, 2]);
        assert!((v.unwrap() - 20.0).abs() < 1e-4);
        assert!(n.due(2), "node 2 ran, so it is read every sample again");
        // A counter that went backwards (adapter reset) is idle, not negative.
        let (v, _) = sample(&mut n, &[0, 0, r[2]], 11 * S);
        assert_eq!(v, Some(0.0));
        assert!(!n.due(0) && !n.due(1) && !n.due(2) && !n.due(9));
    }

    #[test]
    fn temperature_every_tenth_sample() {
        let due: Vec<u32> = (0..25).filter(|s| temperature_due(*s)).collect();
        assert_eq!(due, vec![0, 10, 20]);
    }

    #[test]
    fn sample_lines_round_trip() {
        let s = Stats {
            cpu: Some(12.5),
            gpu: None,
            ram: Some(41.0),
            gpu_temp: Some(66.0),
            fps: None,
            net: Some((1500.0, 20.0)),
            threads: None,
        };
        let line = format_line(&s);
        assert_eq!(line, "12.5 - 41.0 66.0 1500 20\n");
        assert_eq!(parse_line(&line), Some(s));
        assert_eq!(parse_line("- - - - - -"), Some(Stats::default()));
        assert_eq!(parse_line("1 2 3"), None);
        assert_eq!(parse_line("1 2 3 4 x 6"), None);
        assert_eq!(parse_line("1 2 3 4 NaN 6"), None);
    }

    #[test]
    fn child_flags_round_trip() {
        for i in 0..8u8 {
            let (t, n, p) = (i & 4 != 0, i & 2 != 0, i & 1 != 0);
            let o = Options {
                gpu_temp: t,
                fps: true,
                net: n,
                slow: p,
                threads: true,
            };
            assert_eq!(parse_child_flags(child_flags(&o)), Some((t, n, p)));
        }
        for bad in ["", "1", "10", "102", "1x1", "ab", "111 ", "1111"] {
            assert_eq!(parse_child_flags(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn network_rate() {
        assert_eq!(rate((100, 50), (1100, 150), 2.0), (500.0, 50.0));
        assert_eq!(rate((100, 50), (90, 40), 1.0), (0.0, 0.0), "counter reset");
        assert_eq!(rate((0, 0), (10, 10), 0.0), (0.0, 0.0));
    }
}

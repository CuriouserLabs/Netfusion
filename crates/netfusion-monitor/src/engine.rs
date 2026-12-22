//! Turns raw socket counters + socket ownership into per-process rates and totals.

use crate::apps::friendly_app_name;
use crate::error::MonitorResult;
use crate::procfs::{read_proc_info, scan_socket_owners, OwnerScan, ProcInfo};
use crate::sockdiag::{dump_all_tcp, DiagSocket};
use netfusion_core::{counter_delta, AppUsage, ProcessMonitorStatus};
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Instant;

pub trait SocketSource: Send {
    fn sockets(&mut self) -> MonitorResult<Vec<DiagSocket>>;
}

pub trait OwnerSource: Send {
    fn scan(&mut self) -> OwnerScan;
    fn info(&mut self, pid: u32) -> Option<ProcInfo>;
}

/// Real kernel data (netlink sock_diag).
pub struct SystemSockets;
impl SocketSource for SystemSockets {
    fn sockets(&mut self) -> MonitorResult<Vec<DiagSocket>> {
        dump_all_tcp()
    }
}

/// Real `/proc` data.
pub struct SystemOwners {
    pub proc_root: PathBuf,
}
impl Default for SystemOwners {
    fn default() -> Self {
        Self { proc_root: "/proc".into() }
    }
}
impl OwnerSource for SystemOwners {
    fn scan(&mut self) -> OwnerScan {
        scan_socket_owners(&self.proc_root)
    }
    fn info(&mut self, pid: u32) -> Option<ProcInfo> {
        read_proc_info(&self.proc_root, pid)
    }
}

pub struct ProcessMonitor {
    sockets: Box<dyn SocketSource>,
    owners: Box<dyn OwnerSource>,
    /// socket inode → (bytes_sent, bytes_received) at the previous tick
    prev: HashMap<u32, (u64, u64)>,
    last: Option<Instant>,
    initialized: bool,
    /// pid → (rx_total, tx_total, last_seen_tick)
    totals: HashMap<u32, (u64, u64, u64)>,
    info_cache: HashMap<u32, Option<ProcInfo>>,
    tick_no: u64,
    /// Include connections to loopback addresses (local IPC). Off in production, on in tests.
    pub include_loopback: bool,
}

impl ProcessMonitor {
    pub fn new(sockets: Box<dyn SocketSource>, owners: Box<dyn OwnerSource>) -> Self {
        Self { sockets, owners, prev: HashMap::new(), last: None, initialized: false, totals: HashMap::new(), info_cache: HashMap::new(), tick_no: 0, include_loopback: false }
    }

    pub fn system() -> Self {
        Self::new(Box::new(SystemSockets), Box::new(SystemOwners::default()))
    }

    /// Sample once. `local_ifaces` maps local IP address → adapter name.
    ///
    /// The first call only records baselines (every rate and total is zero) so that pre-existing
    /// connection history is never attributed to "since NetFusion started".
    pub fn tick(&mut self, now: Instant, local_ifaces: &HashMap<IpAddr, String>) -> (Vec<AppUsage>, ProcessMonitorStatus) {
        self.tick_no += 1;
        let socks = match self.sockets.sockets() {
            Ok(s) => s,
            Err(e) => {
                return (Vec::new(), ProcessMonitorStatus { available: false, note: Some(format!("Per-application monitoring unavailable: {e}")), ..Default::default() });
            }
        };
        let scan = self.owners.scan();
        let elapsed = self.last.map(|l| now.saturating_duration_since(l).as_secs_f64()).unwrap_or(0.0).max(0.001);
        let first = !self.initialized;

        let mut per_pid: HashMap<u32, AppUsage> = HashMap::new();
        let mut ifaces: HashMap<u32, BTreeSet<String>> = HashMap::new();
        let mut remotes: HashMap<u32, Vec<String>> = HashMap::new();
        let mut new_prev = HashMap::with_capacity(socks.len());
        let mut status = ProcessMonitorStatus { available: true, ..Default::default() };
        let mut counters_missing = false;

        for s in &socks {
            if !self.include_loopback && (s.remote.is_loopback() || s.remote.is_unspecified()) {
                continue; // local IPC is not network traffic
            }
            if s.bytes_sent.is_none() || s.bytes_received.is_none() {
                counters_missing = true;
            }
            let cur = (s.bytes_sent.unwrap_or(0), s.bytes_received.unwrap_or(0));
            let (dtx, drx) = match self.prev.get(&s.inode) {
                Some(p) => (counter_delta(p.0, cur.0), counter_delta(p.1, cur.1)),
                None if first => (0, 0),
                None => cur, // connection opened since the last tick
            };
            new_prev.insert(s.inode, cur);

            match scan.owners.get(&s.inode) {
                Some(&pid) => {
                    let e = per_pid.entry(pid).or_default();
                    e.pid = pid;
                    e.rx_bytes_per_sec += drx as f64 / elapsed;
                    e.tx_bytes_per_sec += dtx as f64 / elapsed;
                    e.connections += 1;
                    let t = self.totals.entry(pid).or_insert((0, 0, 0));
                    t.0 += drx;
                    t.1 += dtx;
                    t.2 = self.tick_no;
                    ifaces.entry(pid).or_default().insert(local_ifaces.get(&s.local).cloned().unwrap_or_else(|| "?".into()));
                    let r = remotes.entry(pid).or_default();
                    if r.len() < 4 {
                        r.push(format_endpoint(s.remote, s.remote_port));
                    }
                }
                None => {
                    status.unattributed_sockets += 1;
                    status.unattributed_rx_bytes_per_sec += drx as f64 / elapsed;
                    status.unattributed_tx_bytes_per_sec += dtx as f64 / elapsed;
                }
            }
        }

        self.prev = new_prev;
        self.last = Some(now);
        self.initialized = true;
        let tick_no = self.tick_no;
        self.totals.retain(|_, t| tick_no - t.2 < 600);
        self.info_cache.retain(|pid, _| per_pid.contains_key(pid));

        let mut apps: Vec<AppUsage> = per_pid
            .into_iter()
            .map(|(pid, mut a)| {
                let info = self.info_cache.entry(pid).or_insert_with(|| self.owners.info(pid)).clone();
                a.process_name = info.as_ref().map(|i| i.comm.clone()).unwrap_or_else(|| format!("pid {pid}"));
                a.exe_path = info.as_ref().and_then(|i| i.exe.clone());
                a.app_name = friendly_app_name(&a.process_name, a.exe_path.as_deref());
                let (rx, tx, _) = self.totals.get(&pid).copied().unwrap_or_default();
                a.rx_total = rx;
                a.tx_total = tx;
                a.interfaces = ifaces.remove(&pid).map(|s| s.into_iter().collect()).unwrap_or_default();
                a.remotes = remotes.remove(&pid).unwrap_or_default();
                a
            })
            .collect();
        apps.sort_by(|a, b| (b.rx_bytes_per_sec + b.tx_bytes_per_sec).total_cmp(&(a.rx_bytes_per_sec + a.tx_bytes_per_sec)).then(a.pid.cmp(&b.pid)));

        let mut notes = vec!["TCP only: UDP/QUIC traffic is not counted.".to_string()];
        if scan.unreadable_processes > 0 {
            notes.push(format!("{} process(es) of other users cannot be inspected; their sockets are shown as unattributed.", scan.unreadable_processes));
        }
        if counters_missing {
            notes.push("This kernel does not report per-socket byte counters (needs Linux 4.1+).".into());
        }
        status.note = Some(notes.join(" "));
        (apps, status)
    }
}

pub fn format_endpoint(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[derive(Clone, Default)]
    struct FakeSockets(Arc<Mutex<Vec<DiagSocket>>>);
    impl SocketSource for FakeSockets {
        fn sockets(&mut self) -> MonitorResult<Vec<DiagSocket>> {
            Ok(self.0.lock().unwrap().clone())
        }
    }
    struct FakeOwners(HashMap<u32, u32>, u32);
    impl OwnerSource for FakeOwners {
        fn scan(&mut self) -> OwnerScan {
            OwnerScan { owners: self.0.clone(), unreadable_processes: self.1 }
        }
        fn info(&mut self, pid: u32) -> Option<ProcInfo> {
            Some(ProcInfo { pid, comm: if pid == 10 { "chrome".into() } else { "curl".into() }, exe: Some(format!("/usr/bin/p{pid}")) })
        }
    }

    fn sock(inode: u32, remote: &str, sent: u64, recv: u64) -> DiagSocket {
        DiagSocket {
            state: 1,
            local: "192.168.1.20".parse().unwrap(),
            local_port: 40000 + inode as u16,
            remote: remote.parse().unwrap(),
            remote_port: 443,
            uid: 1000,
            inode,
            bytes_sent: Some(sent),
            bytes_received: Some(recv),
        }
    }

    fn ifmap() -> HashMap<IpAddr, String> {
        HashMap::from([("192.168.1.20".parse().unwrap(), "wlan1".to_string())])
    }

    #[test]
    fn rates_totals_and_attribution() {
        let src = FakeSockets::default();
        let mut m = ProcessMonitor::new(Box::new(src.clone()), Box::new(FakeOwners(HashMap::from([(1, 10), (2, 10), (3, 20)]), 0)));
        let t0 = Instant::now();

        *src.0.lock().unwrap() = vec![sock(1, "1.2.3.4", 1_000, 5_000), sock(2, "5.6.7.8", 0, 0), sock(3, "9.9.9.9", 100, 100)];
        let (apps, _) = m.tick(t0, &ifmap());
        assert!(apps.iter().all(|a| a.rx_bytes_per_sec == 0.0 && a.rx_total == 0), "first tick only baselines");

        *src.0.lock().unwrap() = vec![sock(1, "1.2.3.4", 3_000, 205_000), sock(2, "5.6.7.8", 0, 100_000), sock(3, "9.9.9.9", 100, 100)];
        let (apps, st) = m.tick(t0 + Duration::from_secs(2), &ifmap());
        assert!(st.available);
        let chrome = apps.iter().find(|a| a.pid == 10).unwrap();
        assert_eq!(chrome.app_name, "Google Chrome");
        assert_eq!(chrome.rx_bytes_per_sec, 150_000.0); // (200_000 + 100_000) / 2s
        assert_eq!(chrome.tx_bytes_per_sec, 1_000.0);
        assert_eq!(chrome.rx_total, 300_000);
        assert_eq!(chrome.connections, 2);
        assert_eq!(chrome.interfaces, ["wlan1"]);
        assert_eq!(chrome.exe_path.as_deref(), Some("/usr/bin/p10"));
        assert!(chrome.remotes.contains(&"1.2.3.4:443".to_string()));
        assert_eq!(apps[0].pid, 10, "sorted by traffic");

        // new connection opened between ticks counts from zero; closed one disappears
        *src.0.lock().unwrap() = vec![sock(1, "1.2.3.4", 3_000, 205_000), sock(4, "7.7.7.7", 10, 4_000)];
        let (apps, _) = m.tick(t0 + Duration::from_secs(3), &ifmap());
        assert!(apps.iter().all(|a| a.pid != 20));
    }

    #[test]
    fn unattributed_traffic_is_reported_separately_and_not_invented() {
        let src = FakeSockets::default();
        let mut m = ProcessMonitor::new(Box::new(src.clone()), Box::new(FakeOwners(HashMap::new(), 7)));
        let t0 = Instant::now();
        *src.0.lock().unwrap() = vec![sock(9, "1.1.1.1", 0, 0)];
        m.tick(t0, &ifmap());
        *src.0.lock().unwrap() = vec![sock(9, "1.1.1.1", 1_000, 9_000)];
        let (apps, st) = m.tick(t0 + Duration::from_secs(1), &ifmap());
        assert!(apps.is_empty(), "no process may be blamed for unattributable traffic");
        assert_eq!(st.unattributed_sockets, 1);
        assert_eq!(st.unattributed_rx_bytes_per_sec, 9_000.0);
        assert!(st.note.unwrap().contains("7 process"));
    }

    #[test]
    fn loopback_traffic_is_ignored_by_default() {
        let src = FakeSockets::default();
        let mut m = ProcessMonitor::new(Box::new(src.clone()), Box::new(FakeOwners(HashMap::from([(1, 10)]), 0)));
        *src.0.lock().unwrap() = vec![sock(1, "127.0.0.1", 0, 0)];
        m.tick(Instant::now(), &ifmap());
        let (apps, _) = m.tick(Instant::now() + Duration::from_secs(1), &ifmap());
        assert!(apps.is_empty());
    }

    #[test]
    fn source_failure_degrades_gracefully() {
        struct Broken;
        impl SocketSource for Broken {
            fn sockets(&mut self) -> MonitorResult<Vec<DiagSocket>> {
                Err(crate::MonitorError::Netlink("operation not permitted".into()))
            }
        }
        let mut m = ProcessMonitor::new(Box::new(Broken), Box::new(FakeOwners(HashMap::new(), 0)));
        let (apps, st) = m.tick(Instant::now(), &HashMap::new());
        assert!(apps.is_empty());
        assert!(!st.available);
        assert!(st.note.unwrap().contains("unavailable"));
    }

    /// End-to-end against the real kernel: this very test process must be attributed with its own loopback traffic.
    #[test]
    fn real_kernel_attributes_this_process() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = vec![0u8; 64 * 1024];
            let mut n = 0;
            while n < 300_000 {
                let r = s.read(&mut b).unwrap();
                if r == 0 {
                    break;
                }
                n += r;
            }
            s.write_all(b"done").unwrap();
            std::thread::sleep(Duration::from_secs(2));
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut m = ProcessMonitor::system();
        m.include_loopback = true;
        let t0 = Instant::now();
        m.tick(t0, &HashMap::new()); // baseline
        c.write_all(&vec![1u8; 300_000]).unwrap();
        let mut d = [0u8; 4];
        c.read_exact(&mut d).unwrap();
        let (apps, st) = m.tick(t0 + Duration::from_secs(1), &HashMap::new());
        assert!(st.available, "{:?}", st.note);
        let me = apps.iter().find(|a| a.pid == std::process::id()).expect("this process is attributed");
        assert!(me.tx_total >= 300_000, "tx_total = {}", me.tx_total);
        assert!(me.rx_total >= 300_000, "server side of the same process receives it: {}", me.rx_total);
        assert!(me.exe_path.is_some());
        drop(c);
        srv.join().unwrap();
    }
}

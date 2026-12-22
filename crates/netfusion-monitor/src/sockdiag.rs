//! Minimal `NETLINK_SOCK_DIAG` client for TCP sockets (IPv4 + IPv6).

use crate::error::{MonitorError, MonitorResult};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

const NETLINK_SOCK_DIAG: libc::c_int = 4;
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_DUMP: u16 = 0x300;
const INET_DIAG_INFO: u16 = 2;
const NLMSG_HDRLEN: usize = 16;
const INET_DIAG_MSG_LEN: usize = 72;
const TCP_TIME_WAIT: u32 = 6;
const TCP_LISTEN: u32 = 10;

/// Offsets into `struct tcp_info` (include/uapi/linux/tcp.h).
const TCPI_BYTES_ACKED: usize = 120;
const TCPI_BYTES_RECEIVED: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagSocket {
    pub state: u8,
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: IpAddr,
    pub remote_port: u16,
    pub uid: u32,
    pub inode: u32,
    /// Bytes of payload sent *and acknowledged* by the peer.
    pub bytes_sent: Option<u64>,
    pub bytes_received: Option<u64>,
}

fn u16_ne(b: &[u8], o: usize) -> u16 {
    u16::from_ne_bytes([b[o], b[o + 1]])
}
fn u32_ne(b: &[u8], o: usize) -> u32 {
    u32::from_ne_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn u64_ne(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_ne_bytes(a)
}

fn parse_addr(family: u8, raw: &[u8]) -> IpAddr {
    if family == libc::AF_INET as u8 {
        IpAddr::V4(Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3]))
    } else {
        let mut o = [0u8; 16];
        o.copy_from_slice(&raw[..16]);
        IpAddr::V6(Ipv6Addr::from(o))
    }
}

/// Parse one `inet_diag_msg` payload (+ its attributes). `None` if truncated.
pub fn parse_diag_msg(payload: &[u8]) -> Option<DiagSocket> {
    if payload.len() < INET_DIAG_MSG_LEN {
        return None;
    }
    let family = payload[0];
    let state = payload[1];
    // inet_diag_sockid starts at offset 4: sport(2,be) dport(2,be) src[16] dst[16] if(4) cookie(8)
    let sport = u16::from_be_bytes([payload[4], payload[5]]);
    let dport = u16::from_be_bytes([payload[6], payload[7]]);
    let local = parse_addr(family, &payload[8..24]);
    let remote = parse_addr(family, &payload[24..40]);
    // after the 48-byte sockid: expires(52) rqueue(56) wqueue(60) uid(64) inode(68)
    let uid = u32_ne(payload, 64);
    let inode = u32_ne(payload, 68);

    let (mut sent, mut recv) = (None, None);
    let mut off = INET_DIAG_MSG_LEN;
    while off + 4 <= payload.len() {
        let alen = u16_ne(payload, off) as usize;
        let atype = u16_ne(payload, off + 2);
        if alen < 4 || off + alen > payload.len() {
            break;
        }
        if atype == INET_DIAG_INFO {
            let data = &payload[off + 4..off + alen];
            if data.len() >= TCPI_BYTES_RECEIVED + 8 {
                sent = Some(u64_ne(data, TCPI_BYTES_ACKED));
                recv = Some(u64_ne(data, TCPI_BYTES_RECEIVED));
            }
        }
        off += (alen + 3) & !3; // NLA_ALIGN
    }
    Some(DiagSocket { state, local, local_port: sport, remote, remote_port: dport, uid, inode, bytes_sent: sent, bytes_received: recv })
}

/// Parse a buffer received from the netlink socket. Returns `(sockets, done)`.
pub fn parse_netlink_buffer(buf: &[u8]) -> MonitorResult<(Vec<DiagSocket>, bool)> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + NLMSG_HDRLEN <= buf.len() {
        let len = u32_ne(buf, off) as usize;
        let typ = u16_ne(buf, off + 4);
        if len < NLMSG_HDRLEN || off + len > buf.len() {
            break;
        }
        let payload = &buf[off + NLMSG_HDRLEN..off + len];
        match typ {
            NLMSG_DONE => return Ok((out, true)),
            NLMSG_ERROR => {
                let errno = if payload.len() >= 4 { -(u32_ne(payload, 0) as i32) } else { 0 };
                return Err(MonitorError::Netlink(io::Error::from_raw_os_error(errno).to_string()));
            }
            SOCK_DIAG_BY_FAMILY => {
                if let Some(s) = parse_diag_msg(payload) {
                    out.push(s);
                }
            }
            _ => {}
        }
        off += (len + 3) & !3;
    }
    Ok((out, false))
}

fn build_request(family: u8) -> Vec<u8> {
    let total = NLMSG_HDRLEN + 56;
    let mut r = Vec::with_capacity(total);
    r.extend_from_slice(&(total as u32).to_ne_bytes());
    r.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    r.extend_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_ne_bytes());
    r.extend_from_slice(&1u32.to_ne_bytes()); // seq
    r.extend_from_slice(&0u32.to_ne_bytes()); // pid
                                              // inet_diag_req_v2
    r.push(family);
    r.push(libc::IPPROTO_TCP as u8);
    r.push(1 << (INET_DIAG_INFO - 1)); // idiag_ext: request tcp_info
    r.push(0);
    let states: u32 = !(1 << TCP_LISTEN) & !(1 << TCP_TIME_WAIT);
    r.extend_from_slice(&states.to_ne_bytes());
    r.extend_from_slice(&[0u8; 48]); // inet_diag_sockid: wildcard
    r
}

/// Dump all non-listening TCP sockets of one address family (`libc::AF_INET` / `libc::AF_INET6`).
pub fn dump_tcp(family: u8) -> MonitorResult<Vec<DiagSocket>> {
    let raw = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, NETLINK_SOCK_DIAG) };
    if raw < 0 {
        return Err(MonitorError::Netlink(io::Error::last_os_error().to_string()));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let tv = libc::timeval { tv_sec: 2, tv_usec: 0 };
    unsafe {
        libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as *const libc::c_void, std::mem::size_of::<libc::timeval>() as libc::socklen_t);
    }
    let req = build_request(family);
    let n = unsafe { libc::send(fd.as_raw_fd(), req.as_ptr() as *const libc::c_void, req.len(), 0) };
    if n < 0 {
        return Err(MonitorError::Netlink(io::Error::last_os_error().to_string()));
    }
    let mut all = Vec::new();
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        let n = unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
        if n < 0 {
            return Err(MonitorError::Netlink(io::Error::last_os_error().to_string()));
        }
        if n == 0 {
            break;
        }
        let (mut part, done) = parse_netlink_buffer(&buf[..n as usize])?;
        all.append(&mut part);
        if done {
            break;
        }
    }
    Ok(all)
}

/// IPv4 + IPv6 together. IPv6 failure is tolerated (kernel built without IPv6).
pub fn dump_all_tcp() -> MonitorResult<Vec<DiagSocket>> {
    let mut v = dump_tcp(libc::AF_INET as u8)?;
    if let Ok(v6) = dump_tcp(libc::AF_INET6 as u8) {
        v.extend(v6);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::MetadataExt;

    #[allow(clippy::too_many_arguments)]
    fn fake_msg(family: u8, src: [u8; 4], sport: u16, dst: [u8; 4], dport: u16, inode: u32, acked: u64, recv: u64) -> Vec<u8> {
        let mut p = vec![0u8; INET_DIAG_MSG_LEN];
        p[0] = family;
        p[1] = 1; // established
        p[4..6].copy_from_slice(&sport.to_be_bytes());
        p[6..8].copy_from_slice(&dport.to_be_bytes());
        p[8..12].copy_from_slice(&src);
        p[24..28].copy_from_slice(&dst);
        p[64..68].copy_from_slice(&1000u32.to_ne_bytes());
        p[68..72].copy_from_slice(&inode.to_ne_bytes());
        // INET_DIAG_INFO attribute with a 136-byte tcp_info
        let mut info = vec![0u8; 136];
        info[TCPI_BYTES_ACKED..TCPI_BYTES_ACKED + 8].copy_from_slice(&acked.to_ne_bytes());
        info[TCPI_BYTES_RECEIVED..TCPI_BYTES_RECEIVED + 8].copy_from_slice(&recv.to_ne_bytes());
        let alen = (4 + info.len()) as u16;
        p.extend_from_slice(&alen.to_ne_bytes());
        p.extend_from_slice(&INET_DIAG_INFO.to_ne_bytes());
        p.extend_from_slice(&info);
        p
    }

    fn wrap(typ: u16, payload: &[u8]) -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(&((NLMSG_HDRLEN + payload.len()) as u32).to_ne_bytes());
        m.extend_from_slice(&typ.to_ne_bytes());
        m.extend_from_slice(&[0u8; 10]);
        m.extend_from_slice(payload);
        while m.len() % 4 != 0 {
            m.push(0);
        }
        m
    }

    #[test]
    fn parses_crafted_messages() {
        let mut buf = wrap(SOCK_DIAG_BY_FAMILY, &fake_msg(libc::AF_INET as u8, [192, 168, 1, 20], 44444, [93, 184, 216, 34], 443, 777, 1234, 98765));
        buf.extend(wrap(NLMSG_DONE, &[0, 0, 0, 0]));
        let (v, done) = parse_netlink_buffer(&buf).unwrap();
        assert!(done);
        assert_eq!(v.len(), 1);
        let s = &v[0];
        assert_eq!(s.local, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)));
        assert_eq!(s.local_port, 44444);
        assert_eq!(s.remote_port, 443);
        assert_eq!(s.inode, 777);
        assert_eq!(s.uid, 1000);
        assert_eq!(s.bytes_sent, Some(1234));
        assert_eq!(s.bytes_received, Some(98765));
    }

    #[test]
    fn short_tcp_info_means_no_counters() {
        let mut p = fake_msg(libc::AF_INET as u8, [1, 1, 1, 1], 1, [2, 2, 2, 2], 2, 1, 5, 6);
        p.truncate(INET_DIAG_MSG_LEN); // drop attributes
        let s = parse_diag_msg(&p).unwrap();
        assert_eq!(s.bytes_received, None);
    }

    #[test]
    fn truncated_and_error_buffers() {
        assert!(parse_diag_msg(&[0u8; 10]).is_none());
        let err = wrap(NLMSG_ERROR, &(-libc::EPERM).to_ne_bytes());
        assert!(parse_netlink_buffer(&err).is_err());
        // garbage length does not loop forever or panic
        let (v, done) = parse_netlink_buffer(&[0xff; 40]).unwrap();
        assert!(v.is_empty() && !done);
    }

    /// Real kernel test: open a loopback TCP connection, push bytes, and see them in sock_diag.
    #[test]
    fn real_kernel_reports_bytes_for_loopback_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 100_000];
            let mut got = 0;
            while got < 100_000 {
                let n = s.read(&mut buf[got..]).unwrap();
                if n == 0 {
                    break;
                }
                got += n;
            }
            s.write_all(b"ok").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(700));
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(&vec![7u8; 100_000]).unwrap();
        let mut ack = [0u8; 2];
        c.read_exact(&mut ack).unwrap();

        let client_inode = {
            // our own socket inode, via fstat on the fd
            std::fs::metadata(format!("/proc/self/fd/{}", c.as_raw_fd())).unwrap().ino() as u32
        };
        let socks = dump_all_tcp().expect("sock_diag must work for an unprivileged process");
        let mine = socks.iter().find(|s| s.inode == client_inode).expect("our client socket is listed");
        assert_eq!(mine.remote_port, port);
        assert!(mine.bytes_sent.unwrap() >= 100_000, "sent {:?}", mine.bytes_sent);
        assert!(mine.bytes_received.unwrap() >= 2);
        drop(c);
        server.join().unwrap();
    }
}

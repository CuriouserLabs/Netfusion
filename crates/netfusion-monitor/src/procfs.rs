//! Socket-inode → process attribution through `/proc/<pid>/fd`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct OwnerScan {
    /// socket inode → owning pid (lowest pid wins when a socket is shared after `fork`).
    pub owners: HashMap<u32, u32>,
    /// Processes whose fd table we were not allowed to read (other users' processes).
    pub unreadable_processes: u32,
}

/// Parse a `/proc/<pid>/fd/<n>` link target such as `socket:[123456]`.
pub fn parse_socket_link(target: &str) -> Option<u32> {
    target.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

pub fn scan_socket_owners(proc_root: &Path) -> OwnerScan {
    let mut scan = OwnerScan::default();
    let Ok(rd) = fs::read_dir(proc_root) else { return scan };
    let mut pids: Vec<u32> = rd.filter_map(|e| e.ok()).filter_map(|e| e.file_name().to_string_lossy().parse::<u32>().ok()).collect();
    pids.sort_unstable();
    for pid in pids {
        match fs::read_dir(proc_root.join(pid.to_string()).join("fd")) {
            Ok(fds) => {
                for fd in fds.filter_map(|e| e.ok()) {
                    if let Ok(t) = fs::read_link(fd.path()) {
                        if let Some(inode) = parse_socket_link(&t.to_string_lossy()) {
                            scan.owners.entry(inode).or_insert(pid);
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => scan.unreadable_processes += 1,
            Err(_) => {} // process exited while scanning
        }
    }
    scan
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    pub comm: String,
    pub exe: Option<String>,
}

pub fn read_proc_info(proc_root: &Path, pid: u32) -> Option<ProcInfo> {
    let d = proc_root.join(pid.to_string());
    let comm = fs::read_to_string(d.join("comm")).ok()?.trim().to_string();
    let exe = fs::read_link(d.join("exe")).ok().map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string());
    Some(ProcInfo { pid, comm, exe })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_link_parsing() {
        assert_eq!(parse_socket_link("socket:[12345]"), Some(12345));
        assert_eq!(parse_socket_link("pipe:[12345]"), None);
        assert_eq!(parse_socket_link("socket:[abc]"), None);
        assert_eq!(parse_socket_link("/dev/null"), None);
    }

    #[test]
    fn scans_fake_proc_tree() {
        use std::os::unix::fs::symlink;
        let t = tempfile_dir();
        let fd = t.join("4242/fd");
        fs::create_dir_all(&fd).unwrap();
        symlink("socket:[111]", fd.join("3")).unwrap();
        symlink("pipe:[5]", fd.join("4")).unwrap();
        let fd2 = t.join("100/fd");
        fs::create_dir_all(&fd2).unwrap();
        symlink("socket:[111]", fd2.join("7")).unwrap(); // shared socket: lowest pid wins
        symlink("socket:[222]", fd2.join("8")).unwrap();
        fs::create_dir_all(t.join("self")).unwrap(); // non-numeric ignored
        let s = scan_socket_owners(&t);
        assert_eq!(s.owners[&111], 100);
        assert_eq!(s.owners[&222], 100);
        assert_eq!(s.owners.len(), 2);
        fs::remove_dir_all(&t).unwrap();
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("nf-proc-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')', ' '], ""));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn reads_self_info() {
        let me = std::process::id();
        let i = read_proc_info(Path::new("/proc"), me).unwrap();
        assert!(!i.comm.is_empty());
        assert!(i.exe.is_some());
    }
}

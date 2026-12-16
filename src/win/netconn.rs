//! Active TCP/UDP endpoints with their owning process (like `netstat -ano`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use windows::Win32::NetworkManagement::IpHelper::*;

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Clone, Debug)]
pub struct Conn {
    pub proto: Proto,
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: Option<IpAddr>,
    pub remote_port: u16,
    pub state: &'static str,
    pub pid: u32,
}

impl Conn {
    pub fn is_listening(&self) -> bool {
        self.state == "LISTEN" || (self.proto == Proto::Udp)
    }
    pub fn is_v6(&self) -> bool {
        self.local.is_ipv6()
    }
}

fn tcp_state(s: u32) -> &'static str {
    match s {
        1 => "CLOSED",
        2 => "LISTEN",
        3 => "SYN_SENT",
        4 => "SYN_RCVD",
        5 => "ESTABLISHED",
        6 => "FIN_WAIT1",
        7 => "FIN_WAIT2",
        8 => "CLOSE_WAIT",
        9 => "CLOSING",
        10 => "LAST_ACK",
        11 => "TIME_WAIT",
        12 => "DELETE_TCB",
        _ => "?",
    }
}

fn port(p: u32) -> u16 {
    u16::from_be(p as u16)
}

fn v4(a: u32) -> IpAddr {
    IpAddr::V4(Ipv4Addr::from(a.to_ne_bytes()))
}

/// Call a GetExtended*Table function with a growing, 8-byte aligned buffer.
fn fetch(f: impl Fn(*mut core::ffi::c_void, &mut u32) -> u32) -> Option<Vec<u64>> {
    let mut size = 0u32;
    f(std::ptr::null_mut(), &mut size);
    for _ in 0..4 {
        let mut buf = vec![0u64; (size as usize).div_ceil(8) + 16];
        size = (buf.len() * 8) as u32;
        let r = f(buf.as_mut_ptr().cast(), &mut size);
        if r == 0 {
            return Some(buf);
        }
        if r != 122 {
            // anything other than ERROR_INSUFFICIENT_BUFFER is fatal
            return None;
        }
    }
    None
}

pub fn list() -> Vec<Conn> {
    let mut out = Vec::new();
    unsafe {
        if let Some(buf) = fetch(|p, s| GetExtendedTcpTable(Some(p), s, true, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0)) {
            let t = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                let state = tcp_state(r.dwState);
                out.push(Conn {
                    proto: Proto::Tcp,
                    local: v4(r.dwLocalAddr),
                    local_port: port(r.dwLocalPort),
                    remote: (state != "LISTEN").then(|| v4(r.dwRemoteAddr)),
                    remote_port: port(r.dwRemotePort),
                    state,
                    pid: r.dwOwningPid,
                });
            }
        }
        if let Some(buf) = fetch(|p, s| GetExtendedTcpTable(Some(p), s, true, AF_INET6, TCP_TABLE_OWNER_PID_ALL, 0)) {
            let t = &*(buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
            for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                let state = tcp_state(r.dwState);
                out.push(Conn {
                    proto: Proto::Tcp,
                    local: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
                    local_port: port(r.dwLocalPort),
                    remote: (state != "LISTEN").then(|| IpAddr::V6(Ipv6Addr::from(r.ucRemoteAddr))),
                    remote_port: port(r.dwRemotePort),
                    state,
                    pid: r.dwOwningPid,
                });
            }
        }
        if let Some(buf) = fetch(|p, s| GetExtendedUdpTable(Some(p), s, true, AF_INET, UDP_TABLE_OWNER_PID, 0)) {
            let t = &*(buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID);
            for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                out.push(Conn {
                    proto: Proto::Udp,
                    local: v4(r.dwLocalAddr),
                    local_port: port(r.dwLocalPort),
                    remote: None,
                    remote_port: 0,
                    state: "",
                    pid: r.dwOwningPid,
                });
            }
        }
        if let Some(buf) = fetch(|p, s| GetExtendedUdpTable(Some(p), s, true, AF_INET6, UDP_TABLE_OWNER_PID, 0)) {
            let t = &*(buf.as_ptr() as *const MIB_UDP6TABLE_OWNER_PID);
            for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                out.push(Conn {
                    proto: Proto::Udp,
                    local: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
                    local_port: port(r.dwLocalPort),
                    remote: None,
                    remote_port: 0,
                    state: "",
                    pid: r.dwOwningPid,
                });
            }
        }
    }
    out
}

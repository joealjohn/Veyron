//! TCP and UDP endpoints with their owning processes, from the IP Helper
//! owner-PID tables (`GetExtendedTcpTable` / `GetExtendedUdpTable`), the
//! same source `netstat -ano` and Argus use. Standard users can read them;
//! closing a connection needs administrator rights and works for IPv4 TCP only.

use std::net::{Ipv4Addr, Ipv6Addr};

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, NO_ERROR, WIN32_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_DELETE_TCB, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_LH, MIB_TCPROW_LH_0,
    MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, SetTcpEntry, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Protocol {
    Tcp,
    Tcp6,
    Udp,
    Udp6,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tcp => "TCP",
            Self::Tcp6 => "TCPv6",
            Self::Udp => "UDP",
            Self::Udp6 => "UDPv6",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TcpState {
    Listen,
    Established,
    SynSent,
    SynReceived,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    Closed,
}

impl TcpState {
    fn from_raw(v: u32) -> Self {
        match v {
            2 => Self::Listen,
            3 => Self::SynSent,
            4 => Self::SynReceived,
            5 => Self::Established,
            6 => Self::FinWait1,
            7 => Self::FinWait2,
            8 => Self::CloseWait,
            9 => Self::Closing,
            10 => Self::LastAck,
            11 => Self::TimeWait,
            _ => Self::Closed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Listen => "Listening",
            Self::Established => "Established",
            Self::SynSent => "SYN sent",
            Self::SynReceived => "SYN received",
            Self::FinWait1 => "FIN wait 1",
            Self::FinWait2 => "FIN wait 2",
            Self::CloseWait => "Close wait",
            Self::Closing => "Closing",
            Self::LastAck => "Last ACK",
            Self::TimeWait => "Time wait",
            Self::Closed => "Closed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Connection {
    pub protocol: Protocol,
    pub local: String,
    pub local_port: u16,
    /// Empty for listening sockets and UDP endpoints.
    pub remote: String,
    pub remote_port: u16,
    /// None for UDP, which has no connection state.
    pub state: Option<TcpState>,
    pub pid: u32,
}

impl Connection {
    /// Listening TCP sockets and UDP endpoints, as opposed to connections.
    pub fn listening(&self) -> bool {
        matches!(self.state, None | Some(TcpState::Listen))
    }

    pub fn can_close(&self) -> bool {
        self.protocol == Protocol::Tcp && !self.listening()
    }
}

/// Ports sit in network byte order in the low 16 bits.
fn port(raw: u32) -> u16 {
    u16::from_be(raw as u16)
}

/// Reads a table into an 8-byte aligned buffer, growing it while the table
/// grows between calls.
fn table(fill: impl Fn(*mut core::ffi::c_void, &mut u32) -> u32) -> Option<Vec<u64>> {
    let mut buf = vec![0u64; 64 * 1024 / 8];
    for _ in 0..6 {
        let mut size = (buf.len() * 8) as u32;
        match fill(buf.as_mut_ptr().cast(), &mut size) {
            r if r == NO_ERROR.0 => return Some(buf),
            r if r == ERROR_INSUFFICIENT_BUFFER.0 && (size as usize) < 64 * 1024 * 1024 => {
                buf = vec![0u64; (size as usize + size as usize / 4).div_ceil(8) + 2048];
            }
            _ => return None,
        }
    }
    None
}

/// The rows of a `MIB_*TABLE_OWNER_PID`: a u32 count, then the rows (all
/// of these row types are 4-byte aligned, so they start at offset 4).
fn rows<T>(buf: &[u64]) -> &[T] {
    let bytes = buf.len() * 8;
    let count = unsafe { *(buf.as_ptr() as *const u32) } as usize;
    let max = (bytes - 4) / size_of::<T>();
    unsafe { std::slice::from_raw_parts((buf.as_ptr() as *const u8).add(4) as *const T, count.min(max)) }
}

/// An IPv6 address with its zone (`%3`) when it has one, as netstat shows it.
fn v6(addr: [u8; 16], scope: u32) -> String {
    let a = Ipv6Addr::from(addr);
    if scope != 0 { format!("{a}%{scope}") } else { a.to_string() }
}

pub fn list() -> Vec<Connection> {
    let mut out = Vec::new();
    if let Some(buf) = table(|p, s| unsafe { GetExtendedTcpTable(Some(p), s, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0) }) {
        for r in rows::<MIB_TCPROW_OWNER_PID>(&buf) {
            let listen = r.dwState == 2;
            out.push(Connection {
                protocol: Protocol::Tcp,
                local: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
                local_port: port(r.dwLocalPort),
                remote: if listen { String::new() } else { Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes()).to_string() },
                remote_port: if listen { 0 } else { port(r.dwRemotePort) },
                state: Some(TcpState::from_raw(r.dwState)),
                pid: r.dwOwningPid,
            });
        }
    }
    if let Some(buf) = table(|p, s| unsafe { GetExtendedTcpTable(Some(p), s, false, AF_INET6.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0) }) {
        for r in rows::<MIB_TCP6ROW_OWNER_PID>(&buf) {
            let listen = r.dwState == 2;
            out.push(Connection {
                protocol: Protocol::Tcp6,
                local: v6(r.ucLocalAddr, r.dwLocalScopeId),
                local_port: port(r.dwLocalPort),
                remote: if listen { String::new() } else { v6(r.ucRemoteAddr, r.dwRemoteScopeId) },
                remote_port: if listen { 0 } else { port(r.dwRemotePort) },
                state: Some(TcpState::from_raw(r.dwState)),
                pid: r.dwOwningPid,
            });
        }
    }
    if let Some(buf) = table(|p, s| unsafe { GetExtendedUdpTable(Some(p), s, false, AF_INET.0 as u32, UDP_TABLE_OWNER_PID, 0) }) {
        for r in rows::<MIB_UDPROW_OWNER_PID>(&buf) {
            out.push(Connection {
                protocol: Protocol::Udp,
                local: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
                local_port: port(r.dwLocalPort),
                remote: String::new(),
                remote_port: 0,
                state: None,
                pid: r.dwOwningPid,
            });
        }
    }
    if let Some(buf) = table(|p, s| unsafe { GetExtendedUdpTable(Some(p), s, false, AF_INET6.0 as u32, UDP_TABLE_OWNER_PID, 0) }) {
        for r in rows::<MIB_UDP6ROW_OWNER_PID>(&buf) {
            out.push(Connection {
                protocol: Protocol::Udp6,
                local: v6(r.ucLocalAddr, r.dwLocalScopeId),
                local_port: port(r.dwLocalPort),
                remote: String::new(),
                remote_port: 0,
                state: None,
                pid: r.dwOwningPid,
            });
        }
    }
    out
}

/// Resets an IPv4 TCP connection. Needs administrator rights; Windows has
/// no equivalent for IPv6.
pub fn close(c: &Connection) -> windows::core::Result<()> {
    let parse = |s: &str| s.parse::<Ipv4Addr>().ok();
    let (Some(local), Some(remote), true) = (parse(&c.local), parse(&c.remote), c.can_close()) else {
        return Err(windows::core::Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "Only established IPv4 TCP connections can be closed",
        ));
    };
    let row = MIB_TCPROW_LH {
        Anonymous: MIB_TCPROW_LH_0 { State: MIB_TCP_STATE_DELETE_TCB },
        dwLocalAddr: u32::from_ne_bytes(local.octets()),
        dwLocalPort: c.local_port.to_be() as u32,
        dwRemoteAddr: u32::from_ne_bytes(remote.octets()),
        dwRemotePort: c.remote_port.to_be() as u32,
    };
    match unsafe { SetTcpEntry(&row) } {
        0 => Ok(()),
        // 317 is what SetTcpEntry returns without elevation.
        5 | 317 => Err(ERROR_ACCESS_DENIED.into()),
        code => Err(WIN32_ERROR(code).into()),
    }
}

use std::net::{SocketAddr, SocketAddrV4};

#[cfg(any(windows, test))]
use std::net::Ipv4Addr;

use crate::{PlatformError, PlatformResult};

#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows_impl;

const DYNAMIC_PORT_START: u16 = 49_152;
#[cfg(any(windows, test))]
const TCP_STATE_ESTABLISHED: u32 = 5;

/// The two IPv4 loopback endpoints observed from an accepted bridge socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AcceptedLoopbackTcpConnection {
    listener: SocketAddrV4,
    peer: SocketAddrV4,
}

impl AcceptedLoopbackTcpConnection {
    /// Validates endpoints reported by `TcpStream::local_addr` and
    /// `TcpStream::peer_addr` on the accepted server-side socket.
    ///
    /// # Errors
    ///
    /// Rejects IPv6, non-loopback addresses, listener ports outside the IANA
    /// dynamic range, and a zero peer port.
    fn new(listener: SocketAddr, peer: SocketAddr) -> PlatformResult<Self> {
        let (SocketAddr::V4(listener), SocketAddr::V4(peer)) = (listener, peer) else {
            return Err(PlatformError::InvalidInput(
                "accepted bridge endpoints must both be IPv4".to_owned(),
            ));
        };
        if !listener.ip().is_loopback() || !peer.ip().is_loopback() {
            return Err(PlatformError::InvalidInput(
                "accepted bridge endpoints must both be IPv4 loopback addresses".to_owned(),
            ));
        }
        if listener.port() < DYNAMIC_PORT_START {
            return Err(PlatformError::InvalidInput(format!(
                "accepted bridge listener port must be in {DYNAMIC_PORT_START}..=65535"
            )));
        }
        if peer.port() == 0 {
            return Err(PlatformError::InvalidInput(
                "accepted bridge peer port must be non-zero".to_owned(),
            ));
        }
        Ok(Self { listener, peer })
    }
}

/// Resolves the process that initiated an already accepted IPv4 loopback TCP
/// connection.
///
/// The lookup deliberately matches the reverse table row (`peer -> listener`),
/// because the forward row belongs to the process that called `accept`. The
/// caller must keep the accepted socket open until this function returns.
///
/// # Errors
///
/// Rejects endpoints outside the managed loopback contract, returns
/// [`PlatformError::Unsupported`] away from Windows, and fails closed unless
/// exactly one established owner row matches the full four-tuple.
pub fn connecting_process_id_for_accepted_loopback_tcp(
    listener: SocketAddr,
    peer: SocketAddr,
) -> PlatformResult<u32> {
    let connection = AcceptedLoopbackTcpConnection::new(listener, peer)?;
    #[cfg(windows)]
    {
        windows_impl::connecting_process_id(connection)
    }
    #[cfg(not(windows))]
    {
        let _ = connection;
        Err(PlatformError::Unsupported)
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TcpOwnerRow {
    state: u32,
    local_address: Ipv4Addr,
    local_port: u16,
    remote_address: Ipv4Addr,
    remote_port: u16,
    owning_process_id: u32,
}

#[cfg(any(windows, test))]
fn connecting_process_id_from_rows(
    connection: AcceptedLoopbackTcpConnection,
    rows: impl IntoIterator<Item = TcpOwnerRow>,
) -> PlatformResult<u32> {
    let listener = connection.listener;
    let peer = connection.peer;
    let mut matches = rows.into_iter().filter(|row| {
        row.state == TCP_STATE_ESTABLISHED
            && row.local_address == *peer.ip()
            && row.local_port == peer.port()
            && row.remote_address == *listener.ip()
            && row.remote_port == listener.port()
    });
    let Some(row) = matches.next() else {
        return Err(PlatformError::ProcessNotFound(
            "connecting loopback TCP endpoint".to_owned(),
        ));
    };
    if matches.next().is_some() {
        return Err(PlatformError::Windows(
            "ambiguous loopback TCP owner: multiple established rows matched the exact connection"
                .to_owned(),
        ));
    }
    if row.owning_process_id == 0 {
        return Err(PlatformError::Windows(
            "exact loopback TCP owner row reported a zero process identifier".to_owned(),
        ));
    }
    Ok(row.owning_process_id)
}

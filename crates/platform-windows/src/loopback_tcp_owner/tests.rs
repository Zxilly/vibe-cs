use super::*;

fn endpoint(ip: [u8; 4], port: u16) -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), port))
}

#[test]
fn identifies_the_connecting_side_of_an_accepted_socket() {
    let connection = AcceptedLoopbackTcpConnection::new(
        endpoint([127, 0, 0, 1], 55_321),
        endpoint([127, 0, 0, 2], 41_000),
    )
    .expect("valid accepted connection");
    let client_row = TcpOwnerRow {
        state: TCP_STATE_ESTABLISHED,
        local_address: Ipv4Addr::new(127, 0, 0, 2),
        local_port: 41_000,
        remote_address: Ipv4Addr::LOCALHOST,
        remote_port: 55_321,
        owning_process_id: 7_654,
    };

    assert_eq!(
        connecting_process_id_from_rows(connection, [client_row]).expect("client row must match"),
        7_654
    );
}

#[test]
fn does_not_mistake_the_accepted_server_row_for_the_connecting_process() {
    let connection = AcceptedLoopbackTcpConnection::new(
        endpoint([127, 0, 0, 1], 55_321),
        endpoint([127, 0, 0, 2], 41_000),
    )
    .expect("valid accepted connection");
    let accepted_server_row = TcpOwnerRow {
        state: TCP_STATE_ESTABLISHED,
        local_address: Ipv4Addr::LOCALHOST,
        local_port: 55_321,
        remote_address: Ipv4Addr::new(127, 0, 0, 2),
        remote_port: 41_000,
        owning_process_id: 1_234,
    };

    assert!(matches!(
        connecting_process_id_from_rows(connection, [accepted_server_row]),
        Err(PlatformError::ProcessNotFound(_))
    ));
}

#[test]
fn rejects_rows_with_either_wrong_port() {
    let connection = AcceptedLoopbackTcpConnection::new(
        endpoint([127, 0, 0, 1], 55_321),
        endpoint([127, 0, 0, 1], 41_000),
    )
    .expect("valid accepted connection");
    let row = |local_port, remote_port| TcpOwnerRow {
        state: TCP_STATE_ESTABLISHED,
        local_address: Ipv4Addr::LOCALHOST,
        local_port,
        remote_address: Ipv4Addr::LOCALHOST,
        remote_port,
        owning_process_id: 7_654,
    };

    assert!(matches!(
        connecting_process_id_from_rows(connection, [row(40_999, 55_321), row(41_000, 55_322)]),
        Err(PlatformError::ProcessNotFound(_))
    ));
}

#[test]
fn rejects_an_exact_four_tuple_that_is_not_established() {
    let connection = AcceptedLoopbackTcpConnection::new(
        endpoint([127, 0, 0, 1], 55_321),
        endpoint([127, 0, 0, 1], 41_000),
    )
    .expect("valid accepted connection");
    let row = TcpOwnerRow {
        state: 4,
        local_address: Ipv4Addr::LOCALHOST,
        local_port: 41_000,
        remote_address: Ipv4Addr::LOCALHOST,
        remote_port: 55_321,
        owning_process_id: 7_654,
    };

    assert!(matches!(
        connecting_process_id_from_rows(connection, [row]),
        Err(PlatformError::ProcessNotFound(_))
    ));
}

#[test]
fn rejects_non_loopback_endpoints_before_any_owner_lookup() {
    assert!(matches!(
        AcceptedLoopbackTcpConnection::new(
            endpoint([192, 0, 2, 1], 55_321),
            endpoint([127, 0, 0, 1], 41_000)
        ),
        Err(PlatformError::InvalidInput(_))
    ));
    assert!(matches!(
        AcceptedLoopbackTcpConnection::new(
            endpoint([127, 0, 0, 1], 55_321),
            endpoint([192, 0, 2, 2], 41_000)
        ),
        Err(PlatformError::InvalidInput(_))
    ));
}

#[test]
fn enforces_the_listener_dynamic_range_and_nonzero_peer_port() {
    assert!(matches!(
        AcceptedLoopbackTcpConnection::new(
            endpoint([127, 0, 0, 1], DYNAMIC_PORT_START - 1),
            endpoint([127, 0, 0, 1], 41_000)
        ),
        Err(PlatformError::InvalidInput(_))
    ));
    assert!(matches!(
        AcceptedLoopbackTcpConnection::new(
            endpoint([127, 0, 0, 1], DYNAMIC_PORT_START),
            endpoint([127, 0, 0, 1], 0)
        ),
        Err(PlatformError::InvalidInput(_))
    ));
}

#[test]
fn rejects_ipv6_loopback_endpoints() {
    let ipv6 = SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), 55_321);
    assert!(matches!(
        AcceptedLoopbackTcpConnection::new(ipv6, endpoint([127, 0, 0, 1], 41_000)),
        Err(PlatformError::InvalidInput(_))
    ));
}

#[test]
fn does_not_match_non_loopback_owner_rows() {
    let connection = AcceptedLoopbackTcpConnection::new(
        endpoint([127, 0, 0, 1], 55_321),
        endpoint([127, 0, 0, 2], 41_000),
    )
    .expect("valid accepted connection");
    let row = TcpOwnerRow {
        state: TCP_STATE_ESTABLISHED,
        local_address: Ipv4Addr::new(192, 0, 2, 2),
        local_port: 41_000,
        remote_address: Ipv4Addr::LOCALHOST,
        remote_port: 55_321,
        owning_process_id: 7_654,
    };

    assert!(matches!(
        connecting_process_id_from_rows(connection, [row]),
        Err(PlatformError::ProcessNotFound(_))
    ));
}

#[test]
fn rejects_an_ambiguous_exact_connection_match() {
    let connection = AcceptedLoopbackTcpConnection::new(
        endpoint([127, 0, 0, 1], 55_321),
        endpoint([127, 0, 0, 1], 41_000),
    )
    .expect("valid accepted connection");
    let row = |owning_process_id| TcpOwnerRow {
        state: TCP_STATE_ESTABLISHED,
        local_address: Ipv4Addr::LOCALHOST,
        local_port: 41_000,
        remote_address: Ipv4Addr::LOCALHOST,
        remote_port: 55_321,
        owning_process_id,
    };

    assert!(matches!(
        connecting_process_id_from_rows(connection, [row(7_654), row(8_765)]),
        Err(PlatformError::Windows(message)) if message.contains("ambiguous")
    ));
}

#[test]
fn rejects_a_zero_owner_pid_in_an_otherwise_exact_row() {
    let connection = AcceptedLoopbackTcpConnection::new(
        endpoint([127, 0, 0, 1], 55_321),
        endpoint([127, 0, 0, 1], 41_000),
    )
    .expect("valid accepted connection");
    let row = TcpOwnerRow {
        state: TCP_STATE_ESTABLISHED,
        local_address: Ipv4Addr::LOCALHOST,
        local_port: 41_000,
        remote_address: Ipv4Addr::LOCALHOST,
        remote_port: 55_321,
        owning_process_id: 0,
    };

    assert!(matches!(
        connecting_process_id_from_rows(connection, [row]),
        Err(PlatformError::Windows(message)) if message.contains("zero")
    ));
}

#[cfg(not(windows))]
#[test]
fn live_owner_lookup_is_explicitly_unsupported_away_from_windows() {
    assert!(matches!(
        connecting_process_id_for_accepted_loopback_tcp(
            endpoint([127, 0, 0, 1], 55_321),
            endpoint([127, 0, 0, 1], 41_000)
        ),
        Err(PlatformError::Unsupported)
    ));
}

#[cfg(windows)]
#[test]
#[ignore = "exercises the live Windows TCP owner table"]
fn live_lookup_identifies_the_process_that_connected_to_the_listener() {
    use std::net::{TcpListener, TcpStream};

    let listener = (DYNAMIC_PORT_START..=u16::MAX)
        .find_map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok())
        .expect("one dynamic loopback listener port must be available");
    let client = TcpStream::connect(listener.local_addr().expect("listener endpoint"))
        .expect("connect loopback client");
    let (accepted, _) = listener.accept().expect("accept loopback client");

    let process_id = connecting_process_id_for_accepted_loopback_tcp(
        accepted.local_addr().expect("accepted local endpoint"),
        accepted.peer_addr().expect("accepted peer endpoint"),
    )
    .expect("resolve connecting process");

    assert_eq!(process_id, std::process::id());
    drop((accepted, client));
}

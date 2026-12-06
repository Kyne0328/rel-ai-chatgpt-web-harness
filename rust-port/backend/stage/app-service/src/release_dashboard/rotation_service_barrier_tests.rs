use super::*;
fn v(doc: u64, modal: u64) -> View {
    View {
        document: NonZeroU64::new(doc).unwrap(),
        modal: NonZeroU64::new(modal).unwrap(),
    }
}
fn wire(op: u8, view: View, seq: u64, data: &[u8]) -> Vec<u8> {
    let mut bytes = b"RFB1".to_vec();
    bytes.push(op);
    for i in [view.document.get(), view.modal.get(), seq] {
        bytes.extend_from_slice(&i.to_le_bytes());
    }
    bytes.extend_from_slice(&(data.len() as u16).to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}
fn peers() -> (ServiceLink, UnixStream) {
    let (a, b) = UnixStream::pair().unwrap();
    b.set_nonblocking(true).unwrap();
    (ServiceLink::new(a).unwrap(), b)
}
#[test]
fn no_ack_until_explicit_current_owner_drain_then_exact_wire_and_fresh_register() {
    let old = v(5, 9);
    let new = v(5, 10);
    let (mut service, mut host) = peers();
    let request = wire(RETIRE, old, 0, &[]);
    host.write_all(&request[..14]).unwrap();
    assert!(!service.poll_exact_rotation_retire(old).unwrap());
    host.write_all(&request[14..]).unwrap();
    assert!(service.poll_exact_rotation_retire(old).unwrap());
    let mut buf = [0; 31];
    for _ in 0..4 {
        assert!(
            !service
                .poll_rotation_ack_after_drain(old, || false)
                .unwrap()
        );
        assert_eq!(
            host.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    assert!(service.poll_rotation_ack_after_drain(old, || true).unwrap());
    host.read_exact(&mut buf).unwrap();
    assert_eq!(buf.as_slice(), wire(RETIRED, old, 0, &[]));
    assert!(!service.poll_rotated_register(new).unwrap());
    host.write_all(&wire(REGISTER, new, 0, &[])).unwrap();
    assert!(service.poll_rotated_register(new).unwrap());
    assert!(service.poll_rotated_register(new).is_err());
    assert!(service.socket.socket.is_none());
}
#[test]
fn early_register_even_fragments_close_and_never_invoke_drain_callback() {
    for n in [1, 14, 31] {
        let old = v(5, 3);
        let (mut s, mut host) = peers();
        host.write_all(&wire(RETIRE, old, 0, &[])).unwrap();
        assert!(s.poll_exact_rotation_retire(old).unwrap());
        host.write_all(&wire(REGISTER, v(5, 4), 0, &[])[..n])
            .unwrap();
        assert!(
            s.poll_rotation_ack_after_drain(old, || panic!("too early"))
                .is_err()
        );
        assert!(s.socket.socket.is_none());
    }
}
#[test]
fn wrong_view_or_sequence_or_nonempty_retire_is_not_a_drain() {
    for case in 0..6 {
        let exact = v(6, 2);
        let (mut s, mut host) = peers();
        let packet = match case {
            0 => wire(RETIRE, v(7, 2), 0, &[]),
            1 => wire(RETIRE, v(6, 4), 0, &[]),
            2 => wire(RETIRE, exact, 1, &[]),
            3 => wire(RETIRE, exact, 0, b"x"),
            4 => wire(SAVE, exact, 20, b"A"),
            5 => wire(RETIRED, exact, 0, &[]),
            _ => unreachable!(),
        };
        host.write_all(&packet).unwrap();
        assert!(s.poll_exact_rotation_retire(exact).is_err(), "{case}");
        assert!(s.socket.socket.is_none(), "{case}");
    }
}

#[test]
fn real_dispatch_retires_its_arm_and_pipes_before_any_barrier_receipt() {
    use crate::{arm::Arm, picker_owner::Picker};
    use std::{io::pipe, os::fd::AsRawFd};
    let old = v(4, 9);
    let (mut s, mut host) = peers();
    let (p, arm) = UnixStream::pair().unwrap();
    p.set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    let (mut ask, rq) = pipe().unwrap();
    let (rp, respond) = pipe().unwrap();
    for fd in [
        ask.as_raw_fd(),
        rq.as_raw_fd(),
        rp.as_raw_fd(),
        respond.as_raw_fd(),
    ] {
        // SAFETY: fixed Linux fcntl integers and each protected live test FD.
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) },
            0
        );
    }
    let verified = VerifiedDashboardSession::from_verified_digest([2; 32]);
    let mut dispatch = Some(NativeBrowse::bind(
        Picker::new(Arm::new(arm, false).unwrap(), rp, rq, [3; 16]),
        verified,
        old,
    ));
    host.write_all(&wire(RETIRE, old, 0, &[])).unwrap();
    assert!(
        matches!(s.tick_rotating(&mut dispatch,old,Some(verified),Instant::now(),None).unwrap(),Some(RotatingAction::Retiring(view)) if view==old)
    );
    assert!(dispatch.is_none());
    let mut byte = [0; 1];
    assert_eq!((&p).read(&mut byte).unwrap(), 0);
    assert_eq!(ask.read(&mut byte).unwrap(), 0);
    // Can't attempt a write to the response pipe (SIGPIPE); observe its
    // reader closure directly with nonblocking zero-wait poll.
    let mut status = libc::pollfd {
        fd: respond.as_raw_fd(),
        events: 0,
        revents: 0,
    };
    // SAFETY: valid retained pollfd and no blocking.
    assert_eq!(unsafe { libc::poll(&mut status, 1, 0) }, 1);
    assert_ne!(status.revents & libc::POLLERR, 0);
    assert_eq!(
        host.read(&mut byte).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(s.poll_rotation_ack_after_drain(old, || true).unwrap());
}

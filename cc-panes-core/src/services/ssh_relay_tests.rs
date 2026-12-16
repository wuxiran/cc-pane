use super::*;

struct WindowedPeer {
    incoming: std::io::Cursor<Vec<u8>>,
    outgoing: Vec<u8>,
    read_serviced: bool,
    blocked_writes: usize,
}
impl Read for WindowedPeer {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.read_serviced = true;
        self.incoming.read(bytes)
    }
}
impl Write for WindowedPeer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.read_serviced {
            self.blocked_writes += 1;
            if self.blocked_writes > 1 {
                return Err(io::Error::other("reverse read starved"));
            }
            return Err(ErrorKind::WouldBlock.into());
        }
        let count = bytes.len().min(2);
        self.outgoing.extend_from_slice(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn reverse_reads_progress_during_backpressure_and_partial_writes_preserve_bytes() {
    let peer = |bytes: &[u8]| WindowedPeer {
        incoming: std::io::Cursor::new(bytes.to_vec()),
        outgoing: Vec::new(),
        read_serviced: false,
        blocked_writes: 0,
    };
    let mut local = peer(b"client handshake");
    let mut remote = peer(b"server handshake");
    pump_bidirectional(&mut local, &mut remote).unwrap();
    assert_eq!(local.outgoing, b"server handshake");
    assert_eq!(remote.outgoing, b"client handshake");
}

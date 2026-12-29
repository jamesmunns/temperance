//! A client link that serves each request in memory, through a server's
//! `serve_one`

#![allow(dead_code)]

use temperance::{
    Served, ServerIoError,
    io::{Storage, client, server},
};

/// What a server served and the frame it sent back, if any
pub type Reply = (Served, Option<Vec<u8>>);

/// Server I/O that receives one frame, and keeps the frame sent back
pub struct OneFrame {
    incoming: Option<Vec<u8>>,
    outgoing: Option<Vec<u8>>,
}

impl server::Io for OneFrame {
    type Meta = ();
    type Error = ();

    fn recv_one_frame_raw(
        &mut self,
        incoming: &mut [u8],
    ) -> Result<Option<server::ReceivedFrame<()>>, ServerIoError<()>> {
        let Some(frame) = self.incoming.take() else {
            return Ok(None);
        };
        incoming[..frame.len()].copy_from_slice(&frame);
        Ok(Some(server::ReceivedFrame {
            meta: (),
            len: frame.len(),
        }))
    }

    fn send_one_frame_raw(&mut self, _meta: (), frame: &[u8]) -> Result<(), ServerIoError<()>> {
        self.outgoing = Some(frame.to_vec());
        Ok(())
    }
}

/// The server's side of an exchange: its buffers, and the frame
pub struct ServerSide<S> {
    bufs: S,
    io: OneFrame,
}

impl<S: Storage> server::Backend for ServerSide<S> {
    type Storage = S;
    type Io = OneFrame;

    fn parts(&mut self) -> (&mut S, &mut OneFrame) {
        (&mut self.bufs, &mut self.io)
    }
}

/// Serves `frame` with `serve_one` and the buffers `bufs`. Gives back what was
/// served and the frame sent back, if any.
pub fn serve_frame<S: Storage>(
    bufs: S,
    frame: &[u8],
    serve_one: impl FnOnce(&mut ServerSide<S>) -> Served,
) -> Reply {
    let mut side = ServerSide {
        bufs,
        io: OneFrame {
            incoming: Some(frame.to_vec()),
            outgoing: None,
        },
    };
    let served = serve_one(&mut side);
    (served, side.io.outgoing)
}

/// A client link that serves each request with `serve` (see [`serve_frame`])
/// and records what was served
pub struct Loopback<F> {
    serve: F,
    pub served: Vec<Served>,
}

impl<F: FnMut(&[u8]) -> Reply> client::Io for Loopback<F> {
    type Error = ();

    fn send_then_receive_raw_frames(
        &mut self,
        outgoing: &[u8],
        incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<usize, ()> {
        let (served, reply) = (self.serve)(outgoing);
        self.served.push(served);
        let reply = reply.ok_or(())?;
        incoming[..reply.len()].copy_from_slice(&reply);
        Ok(reply.len())
    }

    fn receive_raw_frame(
        &mut self,
        _incoming: &mut [u8],
        _max_resp_frame: Option<usize>,
    ) -> Result<Option<usize>, ()> {
        Ok(None)
    }
}

/// A client with its own buffers, using sequence numbers from 1
pub struct Client<S, F> {
    bufs: S,
    pub io: Loopback<F>,
    seqno: u16,
}

impl<S, F> Client<S, F> {
    pub fn new(bufs: S, serve: F) -> Self {
        Self {
            bufs,
            io: Loopback {
                serve,
                served: Vec::new(),
            },
            seqno: 0,
        }
    }
}

impl<S: Storage, F: FnMut(&[u8]) -> Reply> client::Backend for Client<S, F> {
    type Storage = S;
    type Io = Loopback<F>;
    type Policy = temperance::io::client::StandardPolicy;

    fn next_sequence_number(&mut self) -> u16 {
        self.seqno = self.seqno.wrapping_add(1);
        self.seqno
    }

    fn parts(&mut self) -> (&mut S, &mut Loopback<F>) {
        (&mut self.bufs, &mut self.io)
    }
}

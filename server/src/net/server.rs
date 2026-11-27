use std::io;
use std::net::{SocketAddr, UdpSocket};

use super::crypto::{derive_session_key, generate_keypair, random_nonce, sign, verify_hmac};
use super::packet::{
    ClientHello, DataPacket, IncomingPacket, PacketDecodeError, ServerHello, decode_packet,
};
use super::session::SessionStore;

pub struct Server {
    socket: UdpSocket,
    sessions: SessionStore,
}

impl Server {
    pub fn bind(addr: &str) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr)?;
        socket.set_read_timeout(None)?;

        Ok(Self {
            socket,
            sessions: SessionStore::default(),
        })
    }

    pub fn run(&mut self) -> io::Result<()> {
        let mut buffer = [0; 2048];

        loop {
            let (len, source) = self.socket.recv_from(&mut buffer)?;
            let packet = &buffer[..len];

            match decode_packet(packet) {
                Ok(IncomingPacket::ClientHello(hello)) => {
                    self.handle_client_hello(source, hello)?
                }
                Ok(IncomingPacket::Data(packet)) => self.handle_data(source, packet),
                Err(error) => eprintln!(
                    "dropping invalid packet from {source}: {}",
                    describe_decode_error(error)
                ),
            }
        }
    }

    fn handle_client_hello(&mut self, source: SocketAddr, hello: ClientHello) -> io::Result<()> {
        let (server_private_key, server_public_key) = generate_keypair();
        let server_nonce = random_nonce();

        let session_key = derive_session_key(
            &server_private_key,
            hello.client_public_key,
            hello.client_nonce,
            server_nonce,
        );

        let session = self.sessions.create(source, session_key);
        let response = ServerHello {
            session_id: session.id,
            server_public_key,
            server_nonce,
        };

        self.socket.send_to(&response.encode(), source)?;
        println!("established session {} for {source}", session.id);
        Ok(())
    }

    fn handle_data(&mut self, source: SocketAddr, packet: DataPacket) {
        let Some(session) = self.sessions.get_mut(packet.session_id) else {
            eprintln!(
                "dropping packet from {source}: unknown session {}",
                packet.session_id
            );
            return;
        };

        if session.peer != source {
            eprintln!(
                "dropping packet from {source}: session {} is currently bound to {}",
                session.id, session.peer
            );
            return;
        }

        if !session.accepts_packet_number(packet.packet_number) {
            eprintln!(
                "dropping replayed/out-of-order packet {} for session {}",
                packet.packet_number, session.id
            );
            return;
        }

        let signed_portion = packet.signed_portion();
        if !verify_hmac(&signed_portion, &session.key, &packet.hmac) {
            eprintln!(
                "dropping packet for session {}: HMAC verification failed",
                session.id
            );
            return;
        }

        session.last_packet_number = packet.packet_number;
        println!(
            "accepted packet {} for session {}: {} bytes",
            packet.packet_number,
            session.id,
            packet.payload.len()
        );
    }

    #[allow(dead_code)]
    pub fn build_signed_data_packet(
        &self,
        session_id: u64,
        packet_number: u64,
        payload: Vec<u8>,
    ) -> Option<DataPacket> {
        let session = self.sessions.get(session_id)?;
        let unsigned = DataPacket {
            session_id,
            packet_number,
            payload,
            hmac: [0; 32],
        };
        let hmac = sign(&unsigned.signed_portion(), &session.key);

        Some(DataPacket { hmac, ..unsigned })
    }
}

fn describe_decode_error(error: PacketDecodeError) -> &'static str {
    match error {
        PacketDecodeError::PacketTooShort => "packet too short",
        PacketDecodeError::InvalidTag => "invalid packet tag",
        PacketDecodeError::InvalidLength => "packet length mismatch",
    }
}

#[cfg(test)]
mod tests {
    use crate::net::crypto::{derive_session_key, generate_keypair};

    #[test]
    fn both_sides_derive_the_same_session_key() {
        let (client_private, client_public) = generate_keypair();
        let (server_private, server_public) = generate_keypair();
        let client_nonce = [1; 32];
        let server_nonce = [2; 32];

        let client_key =
            derive_session_key(&client_private, server_public, client_nonce, server_nonce);
        let server_key =
            derive_session_key(&server_private, client_public, client_nonce, server_nonce);

        assert_eq!(client_key, server_key);
    }
}

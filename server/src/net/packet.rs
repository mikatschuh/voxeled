use super::crypto::{HMAC_LEN, NONCE_LEN};

const CLIENT_HELLO_TAG: u8 = 1;
const SERVER_HELLO_TAG: u8 = 2;
const DATA_TAG: u8 = 3;

#[derive(Debug, Clone, Copy)]
pub struct ClientHello {
    pub client_public_key: [u8; 32],
    pub client_nonce: [u8; NONCE_LEN],
}

#[derive(Debug, Clone, Copy)]
pub struct ServerHello {
    pub session_id: u64,
    pub server_public_key: [u8; 32],
    pub server_nonce: [u8; NONCE_LEN],
}

#[derive(Debug, Clone)]
pub struct DataPacket {
    pub session_id: u64,
    pub packet_number: u64,
    pub payload: Vec<u8>,
    pub hmac: [u8; HMAC_LEN],
}

#[derive(Debug, Clone)]
pub enum IncomingPacket {
    ClientHello(ClientHello),
    Data(DataPacket),
}

#[derive(Debug, Clone, Copy)]
pub enum PacketDecodeError {
    PacketTooShort,
    InvalidTag,
    InvalidLength,
}

impl ClientHello {
    pub fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(1 + 32 + NONCE_LEN);
        bytes.push(CLIENT_HELLO_TAG);
        bytes.extend_from_slice(&self.client_public_key);
        bytes.extend_from_slice(&self.client_nonce);
        bytes
    }
}

impl ServerHello {
    pub fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(1 + 8 + 32 + NONCE_LEN);
        bytes.push(SERVER_HELLO_TAG);
        bytes.extend_from_slice(&self.session_id.to_be_bytes());
        bytes.extend_from_slice(&self.server_public_key);
        bytes.extend_from_slice(&self.server_nonce);
        bytes
    }
}

impl DataPacket {
    pub fn signed_portion(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(1 + 8 + 8 + 2 + self.payload.len());
        bytes.push(DATA_TAG);
        bytes.extend_from_slice(&self.session_id.to_be_bytes());
        bytes.extend_from_slice(&self.packet_number.to_be_bytes());
        bytes.extend_from_slice(&(self.payload.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        bytes
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = self.signed_portion();
        bytes.extend_from_slice(&self.hmac);
        bytes
    }
}

pub fn decode_packet(bytes: &[u8]) -> Result<IncomingPacket, PacketDecodeError> {
    let tag = *bytes.first().ok_or(PacketDecodeError::PacketTooShort)?;

    match tag {
        CLIENT_HELLO_TAG => decode_client_hello(bytes),
        DATA_TAG => decode_data(bytes),
        _ => Err(PacketDecodeError::InvalidTag),
    }
}

fn decode_client_hello(bytes: &[u8]) -> Result<IncomingPacket, PacketDecodeError> {
    let expected_len = 1 + 32 + NONCE_LEN;
    if bytes.len() != expected_len {
        return Err(PacketDecodeError::InvalidLength);
    }

    let mut client_public_key = [0; 32];
    client_public_key.copy_from_slice(&bytes[1..33]);

    let mut client_nonce = [0; NONCE_LEN];
    client_nonce.copy_from_slice(&bytes[33..]);

    Ok(IncomingPacket::ClientHello(ClientHello {
        client_public_key,
        client_nonce,
    }))
}

fn decode_data(bytes: &[u8]) -> Result<IncomingPacket, PacketDecodeError> {
    let min_len = 1 + 8 + 8 + 2 + HMAC_LEN;
    if bytes.len() < min_len {
        return Err(PacketDecodeError::PacketTooShort);
    }

    let mut session_id_bytes = [0; 8];
    session_id_bytes.copy_from_slice(&bytes[1..9]);
    let session_id = u64::from_be_bytes(session_id_bytes);

    let mut packet_number_bytes = [0; 8];
    packet_number_bytes.copy_from_slice(&bytes[9..17]);
    let packet_number = u64::from_be_bytes(packet_number_bytes);

    let mut payload_len_bytes = [0; 2];
    payload_len_bytes.copy_from_slice(&bytes[17..19]);
    let payload_len = u16::from_be_bytes(payload_len_bytes) as usize;

    let expected_len = 1 + 8 + 8 + 2 + payload_len + HMAC_LEN;
    if bytes.len() != expected_len {
        return Err(PacketDecodeError::InvalidLength);
    }

    let payload_start = 19;
    let payload_end = payload_start + payload_len;
    let payload = bytes[payload_start..payload_end].to_vec();

    let mut hmac = [0; HMAC_LEN];
    hmac.copy_from_slice(&bytes[payload_end..]);

    Ok(IncomingPacket::Data(DataPacket {
        session_id,
        packet_number,
        payload,
        hmac,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_packet_roundtrip_preserves_fields() {
        let packet = DataPacket {
            session_id: 7,
            packet_number: 11,
            payload: b"hello".to_vec(),
            hmac: [9; HMAC_LEN],
        };

        let decoded = decode_packet(&packet.encode()).expect("packet decodes");

        match decoded {
            IncomingPacket::Data(decoded) => {
                assert_eq!(decoded.session_id, 7);
                assert_eq!(decoded.packet_number, 11);
                assert_eq!(decoded.payload, b"hello");
                assert_eq!(decoded.hmac, [9; HMAC_LEN]);
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }
}

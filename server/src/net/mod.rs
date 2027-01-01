use std::net::SocketAddr;

use quinn::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use quinn::{Connection, ConnectionError, Endpoint, ServerConfig, TransportConfig};
use tokio::task::JoinSet;

const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_PENDING_STREAMS: usize = 32;

pub fn bind(
    addr: SocketAddr,
) -> Result<(Endpoint, CertificateDer<'static>), Box<dyn std::error::Error>> {
    let identity = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let certificate = identity.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(identity.signing_key.serialize_der());
    let mut config = ServerConfig::with_single_cert(vec![certificate.clone()], key.into())?;
    config.migration(true);
    let mut transport = TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams((MAX_PENDING_STREAMS as u32).into());
    config.transport_config(transport.into());
    Ok((Endpoint::server(config, addr)?, certificate))
}

// Each datagram or complete unidirectional stream carries one opaque message.
// Read streams concurrently so an unfinished message cannot stall later ones.
pub async fn receive(
    connection: &Connection,
    mut on_message: impl FnMut(&[u8]),
) -> ConnectionError {
    let mut reads = JoinSet::new();
    loop {
        tokio::select! {
            result = connection.read_datagram() => match result {
                Ok(bytes) => on_message(&bytes),
                Err(reason) => return reason,
            },
            result = connection.accept_uni(), if reads.len() < MAX_PENDING_STREAMS => match result {
                Ok(mut stream) => {
                    reads.spawn(async move { stream.read_to_end(MAX_MESSAGE_BYTES).await });
                }
                Err(reason) => return reason,
            },
            Some(result) = reads.join_next(), if !reads.is_empty() => match result {
                Ok(Ok(bytes)) => on_message(&bytes),
                Ok(Err(error)) => eprintln!("discarding stream: {error}"),
                Err(error) => eprintln!("stream task failed: {error}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn unfinished_stream_does_not_block_other_messages() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let (server, cert) = bind("127.0.0.1:0".parse().unwrap()).unwrap();
            let mut roots = quinn::rustls::RootCertStore::empty();
            roots.add(cert).unwrap();
            let mut client = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
            client.set_default_client_config(
                quinn::ClientConfig::with_root_certificates(roots.into()).unwrap(),
            );
            let connecting = client
                .connect(server.local_addr().unwrap(), "localhost")
                .unwrap();
            let (sender, receiver) =
                tokio::join!(connecting, async { server.accept().await.unwrap().await });
            let sender = sender.unwrap();
            let receiver = receiver.unwrap();
            let mut first = sender.open_uni().await.unwrap();
            first.write_all(b"first").await.unwrap();
            let mut second = sender.open_uni().await.unwrap();
            second.write_all(b"second").await.unwrap();
            second.finish().unwrap();
            sender.send_datagram(b"update".as_slice().into()).unwrap();

            let mut messages = Vec::new();
            receive(&receiver, |bytes| {
                messages.push(bytes.to_vec());
                match messages.len() {
                    2 => first.finish().unwrap(),
                    3 => receiver.close(0u32.into(), b"done"),
                    _ => {}
                }
            })
            .await;
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[2], b"first");
            messages[..2].sort();
            assert_eq!(messages[0], b"second");
            assert_eq!(messages[1], b"update");
        })
        .await
        .unwrap();
    }
}

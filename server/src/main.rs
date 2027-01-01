mod net;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (endpoint, certificate) = net::bind("127.0.0.1:5000".parse()?)?;
    std::fs::write("voxeled-server.der", certificate)?;
    println!(
        "QUIC listening on {} (localhost certificate in voxeled-server.der)",
        endpoint.local_addr()?
    );

    while let Some(incoming) = endpoint.accept().await {
        tokio::spawn(async move {
            let connection = match incoming.await {
                Ok(connection) => connection,
                Err(error) => {
                    eprintln!("handshake failed: {error}");
                    return;
                }
            };
            let id = connection.stable_id();
            println!("connected {id} from {}", connection.remote_address());
            let reason = net::receive(&connection, |payload| {
                println!("received {} bytes from {id}", payload.len());
            })
            .await;
            println!("disconnected {id}: {reason}");
        });
    }
    Ok(())
}

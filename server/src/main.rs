mod net;

fn main() -> std::io::Result<()> {
    let mut server = net::Server::bind("127.0.0.1:5000")?;
    println!("voxeled server listening on 127.0.0.1:5000");
    server.run()
}

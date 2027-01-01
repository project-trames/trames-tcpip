use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use trames_tcpip_tokio::{MemoryDevice, Stack};

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let (left, right) = MemoryDevice::pair();
    let server = Stack::new(left, "192.0.2.1/24")?;
    let client = Stack::new(right, "192.0.2.2/24")?;
    let listener = server.listen("0.0.0.0:8080").await?;
    let echo = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let (mut reader, mut writer) = stream.split();
        tokio::io::copy(&mut reader, &mut writer).await?;
        writer.shutdown().await
    });
    let mut stream = client.connect("192.0.2.1:8080").await?;
    stream.write_all(b"hello from Trames").await?;
    stream.shutdown().await?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await?;
    echo.await??;
    assert_eq!(reply, "hello from Trames");
    println!("{reply}");
    Ok(())
}

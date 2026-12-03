//! The stub model endpoint of AG-1 (SPEC 19.4): it answers every request on
//! the loopback interface with `403` and an error of the Messages API's form,
//! and stops when it is told to.

#![expect(
    clippy::expect_used,
    reason = "the helper of the test, which clippy does not see as test code (19.3)"
)]

use factory_net::stub::{ANSWER, Stub};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

/// Sends `request` to the stub at `url` and gives what it answered.
async fn send(url: &str, request: &str) -> String {
    let address = url.strip_prefix("http://").expect("the url is of http");
    let mut stream = TcpStream::connect(address).await.expect("the stub accepts");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("the request is sent");
    let mut answer = String::new();
    stream
        .read_to_string(&mut answer)
        .await
        .expect("the answer is read");
    answer
}

#[tokio::test]
async fn every_request_is_answered_with_403() {
    let stub = Stub::bind().await.expect("the stub binds");
    let url = stub.url();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let stop = CancellationToken::new();
    let requests = async {
        let body = "{\"model\":\"m\",\"max_tokens\":1,\"messages\":[]}";
        let post = format!(
            "POST /v1/messages HTTP/1.1\r\nhost: api.anthropic.com\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let answer = send(&url, &post).await;
        let get = send(&url, "GET /anything HTTP/1.1\r\nhost: x\r\n\r\n").await;
        stop.cancel();
        (answer, get)
    };
    let ((), (answer, get)) = tokio::join!(stub.serve(stop.clone()), requests);

    assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
    assert!(answer.contains("application/json"), "{answer}");
    assert!(answer.ends_with(ANSWER), "{answer}");
    assert!(get.starts_with("HTTP/1.1 403 "), "{get}");
    // Once it has stopped, it accepts no connection.
    let address = url.strip_prefix("http://").expect("the url is of http");
    assert!(TcpStream::connect(address).await.is_err());
}

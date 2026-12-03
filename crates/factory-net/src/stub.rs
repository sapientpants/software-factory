//! The stub model endpoint of AG-1: a listener on the loopback interface
//! that answers for the model host, so that `sf doctor` can start the agent
//! CLI with each flag of the driver and no session reaches the model, and
//! nothing is spent (CLI-1).
//!
//! It answers every request with `403` and an error of the Messages API's
//! form, `permission_error`, after which Claude Code ends; after a `401`, a
//! `400` or a `404` it sent the request again (AG-1, P-49). It reads no
//! request body and keeps nothing of a request.

use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use hyper::body::Incoming;
use hyper::header::{CONNECTION, CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// What the stub answers every request with: an error of the Messages API's
/// form.
pub const ANSWER: &str = r#"{"type":"error","error":{"type":"permission_error","message":"the stub model endpoint of sf doctor answers no request (AG-1)"}}"#;

/// How long a connection has to send its request head *(tunable)*.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the stub waits after an accept that failed *(tunable)*.
const ACCEPT_PAUSE: Duration = Duration::from_millis(50);

/// The stub, bound and not yet serving.
#[derive(Debug)]
pub struct Stub {
    listener: TcpListener,
    address: SocketAddr,
}

impl Stub {
    /// Binds the stub to a free port of `127.0.0.1`.
    ///
    /// # Errors
    ///
    /// Where no port can be bound.
    pub async fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        Ok(Self { listener, address })
    }

    /// The URL that the CLI is given for the model host,
    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Answers connections until `stop` is cancelled, and then closes the
    /// listener and every connection that is still open.
    pub async fn serve(self, stop: CancellationToken) {
        let Self { listener, .. } = self;
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        connections.spawn(connection(stream));
                    }
                    Err(_) => tokio::time::sleep(ACCEPT_PAUSE).await,
                },
                Some(_) = connections.join_next() => {}
            }
        }
        drop(listener);
        connections.shutdown().await;
    }
}

/// Answers the requests of one connection.
async fn connection(stream: tokio::net::TcpStream) {
    let service = service_fn(|_: Request<Incoming>| async { Ok::<_, Infallible>(answer()) });
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD_TIMEOUT)
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

/// The one answer, [`ANSWER`] with `403`.
fn answer() -> Response<String> {
    let mut response = Response::new(ANSWER.to_owned());
    *response.status_mut() = StatusCode::FORBIDDEN;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CONNECTION, HeaderValue::from_static("close"));
    response
}

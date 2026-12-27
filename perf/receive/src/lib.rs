//! The parts that the programs of this measurement share.
pub mod adapters;
pub mod client;
pub mod tally;
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{
    body::Incoming,
    client::conn::{http1, http2},
    header::HOST,
    rt::{bounds::Http2ClientConnExec, Executor, Read, Write},
    Request, Response,
};
use std::{future::Future, pin::Pin};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
pub type Task = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Both versions of HTTP, with and without TLS.
#[derive(Clone, Copy, Debug)]
pub struct Protocol {
    pub http2: bool,
    pub tls: bool,
}
impl Protocol {
    /// Such as h1 or h2-tls.
    pub fn parse(name: &str) -> Self {
        let (version, tls) = match name.strip_suffix("-tls") {
            Some(version) => (version, true),
            None => (name, false),
        };
        assert!(["h1", "h2"].contains(&version), "unknown protocol {name}");
        Self {
            http2: version == "h2",
            tls,
        }
    }
    pub fn alpn(self) -> Vec<Vec<u8>> {
        vec![if self.http2 { "h2" } else { "http/1.1" }.into()]
    }
}

/// Settings of hyper's client. Nothing set means its defaults.
#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    /// Flow control windows of a stream and of the connection, in bytes.
    pub windows: Option<(u32, u32)>,
    pub adaptive: bool,
    pub frame: Option<u32>,
    pub buffer: Option<usize>,
}
impl Settings {
    /// Such as default, adaptive or window=8388608:16777216,frame=65536.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for part in text.split(',') {
            let number = |text: &str| text.parse::<u32>().expect("a number");
            match part.split_once('=') {
                None if part == "default" => (),
                None if part == "adaptive" => settings.adaptive = true,
                Some(("window", value)) => {
                    let (stream, connection) = value.split_once(':').expect("two windows");
                    settings.windows = Some((number(stream), number(connection)));
                }
                Some(("frame", value)) => settings.frame = Some(number(value)),
                Some(("buffer", value)) => settings.buffer = Some(number(value) as usize),
                _ => panic!("unknown setting {part}"),
            }
        }
        settings
    }
}

/// The sending side of one connection.
pub enum Sender {
    Http1(http1::SendRequest<Empty<Bytes>>),
    Http2(http2::SendRequest<Empty<Bytes>>),
}

impl Sender {
    pub async fn open<T, E>(io: T, executor: E, http2: bool, settings: Settings) -> Result<Self>
    where
        T: Read + Write + Unpin + Send + 'static,
        E: Http2ClientConnExec<Empty<Bytes>, T> + Executor<Task> + Clone + Unpin + Send + 'static,
    {
        if !http2 {
            let mut builder = http1::Builder::new();
            if let Some(size) = settings.buffer {
                builder.max_buf_size(size);
            }
            let (sender, connection) = builder.handshake(io).await?;
            executor.execute(Box::pin(async move {
                let _ = connection.await;
            }));
            return Ok(Self::Http1(sender));
        }
        let mut builder = http2::Builder::new(executor.clone());
        if let Some((stream, connection)) = settings.windows {
            builder
                .initial_stream_window_size(stream)
                .initial_connection_window_size(connection);
        }
        if settings.adaptive {
            builder.adaptive_window(true);
        }
        if let Some(size) = settings.frame {
            builder.max_frame_size(size);
        }
        let (sender, connection) = builder.handshake(io).await?;
        executor.execute(Box::pin(async move {
            let _ = connection.await;
        }));
        Ok(Self::Http2(sender))
    }

    /// Ask the server for this many bytes.
    pub async fn get(&mut self, length: u64) -> Result<Response<Incoming>> {
        let response = match self {
            Self::Http1(sender) => {
                sender.ready().await?;
                let request = Request::get(format!("/{length}")).header(HOST, "localhost");
                sender.send_request(request.body(Empty::new())?).await?
            }
            Self::Http2(sender) => {
                sender.ready().await?;
                let request = Request::get(format!("https://localhost/{length}"));
                sender.send_request(request.body(Empty::new())?).await?
            }
        };
        assert!(response.status().is_success());
        Ok(response)
    }

    /// Receive this many bytes and throw them away.
    pub async fn download(&mut self, length: u64) -> Result<()> {
        let mut body = self.get(length).await?.into_body();
        let mut received = 0;
        while let Some(frame) = body.frame().await {
            received += frame?.data_ref().map_or(0, |data| data.len() as u64);
        }
        assert_eq!(received, length);
        Ok(())
    }
}

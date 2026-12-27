//! One chat room over WebSocket.
//!
//! The server sends text lines:
//!
//! ```text
//! msg SEQUENCE NAME TEXT
//! here COUNT NAMES...
//! lagged COUNT
//! ```
//!
//! Sequence numbers grow by one, so a gap is always explained by a `lagged`
//! line. A client that keeps falling behind is disconnected.
use crate::{limit::Limits, log, metrics::Metrics, tracked::Tracked};
use ritsu::{
    channel::{broadcast, watch},
    future::{either, Either},
    io::{AsyncRead, AsyncWrite},
    sync::CancellationToken,
};
use ritsu_http::{
    proto::{Headers, Status},
    Error, Exchange, Response,
};
use ritsu_tls::Transport;
use ritsu_ws::{
    frame::{Limits as FrameLimits, Role},
    handshake::{ServerOptions, UpgradeRequest},
    CloseCode, CloseFrame, Config, Message, WebSocket,
};
use std::{collections::BTreeMap, net::IpAddr, sync::Mutex, time::Duration};

/// Longest message of a client.
const MAX_TEXT: usize = 4096;
/// Messages kept for clients that fall behind.
const HISTORY: usize = 256;
/// A client may fall behind this often.
const MAX_LAGS: u32 = 3;

type Members = BTreeMap<u64, String>;

pub struct Room {
    /// The next sequence number. Held while publishing, so that the order of
    /// numbers is the order in the channel.
    next: Mutex<u64>,
    messages: broadcast::Sender<String>,
    members: watch::Sender<Members>,
    options: ServerOptions,
    limits: Option<Limits>,
}

/// Removes a member when its connection ends for any reason.
struct Seat<'a> {
    room: &'a Room,
    id: u64,
}
impl Drop for Seat<'_> {
    fn drop(&mut self) {
        self.room.members.send_modify(|members| {
            members.remove(&self.id);
        });
    }
}

/// Why this side ends the conversation.
enum End {
    /// The peer closed.
    Closed,
    Shutdown,
    TooSlow,
    Binary,
}

impl Room {
    pub fn new(hosts: Vec<String>, limits: Option<Limits>) -> Self {
        Self {
            next: Mutex::new(1),
            messages: broadcast::channel(HISTORY).0,
            members: watch::channel(Members::new()).0,
            options: ServerOptions {
                hosts,
                ..Default::default()
            },
            limits,
        }
    }

    pub fn sweep(&self) {
        if let Some(limits) = &self.limits {
            limits.sweep();
        }
    }

    pub fn members(&self) -> usize {
        self.members.latest().len()
    }

    fn publish(&self, from: &str, text: &str) {
        let mut next = self.next.lock().unwrap();
        // Fails only without receivers, but the author is one.
        let _ = self.messages.send(format!("msg {next} {from} {text}"));
        *next += 1;
    }

    fn join(&self, id: u64, name: &str) -> Seat<'_> {
        self.members.send_modify(|members| {
            members.insert(id, name.to_owned());
        });
        Seat { room: self, id }
    }

    /// Answer the upgrade request and talk until either side ends.
    pub async fn serve<S>(
        &self,
        metrics: &Metrics,
        id: u64,
        name: &str,
        mut exchange: Exchange<Tracked<S>>,
    ) -> Result<Status, Error>
    where
        S: Transport + AsyncRead + AsyncWrite,
    {
        let request = exchange.request();
        let answer = self.options.respond(&UpgradeRequest::new(
            request.method.as_str(),
            &request.target,
            request.headers.iter(),
        ));
        let upgrade = match answer {
            Ok(upgrade) => upgrade,
            Err(rejection) => {
                let status = Status::new(rejection.status()).unwrap_or(Status::BAD_REQUEST);
                let mut response = Response::text(status, format!("{rejection}\n"));
                for (name, value) in rejection.headers() {
                    response = response.header(name, value)?;
                }
                exchange.respond(response).await?;
                return Ok(status);
            }
        };
        let shutdown = exchange.shutdown_token();
        let ip = exchange.peer().map(|peer| peer.ip());
        let headers = Headers::from_pairs(upgrade.headers())?;
        let (tracked, early) = exchange.upgrade(headers).await?.into_parts();
        // The guard has to outlive the halves.
        let Tracked { stream, guard } = tracked;
        let config = Config {
            limits: FrameLimits {
                max_frame: MAX_TEXT,
                max_message: MAX_TEXT,
            },
            send_timeout: Some(Duration::from_secs(10)),
            close_timeout: Duration::from_secs(2),
            ..Config::default()
        };
        let socket = WebSocket::new(stream, Role::Server, config, early).map_err(Error::other)?;
        let seat = (metrics, id, name, ip);
        let result = self.talk(seat, socket, shutdown).await;
        drop(guard);
        result.map_err(Error::other)?;
        Ok(Status::SWITCHING_PROTOCOLS)
    }

    async fn talk<S>(
        &self,
        (metrics, id, name, ip): (&Metrics, u64, &str, Option<IpAddr>),
        socket: WebSocket<S>,
        shutdown: CancellationToken,
    ) -> Result<(), ritsu_ws::Error>
    where
        S: Transport + AsyncRead + AsyncWrite,
    {
        let bucket = match (&self.limits, ip) {
            (Some(limits), Some(ip)) => limits.bucket(ip),
            _ => None,
        };
        // Subscribe first, so that this client sees its own arrival.
        let mut feed = self.messages.subscribe();
        let mut presence = self.members.subscribe();
        let _seat = self.join(id, name);
        let (mut receiver, mut sender) = socket.into_split(S::into_halves);

        let receive = async {
            loop {
                match receiver.recv().await? {
                    None => return Ok::<_, ritsu_ws::Error>(End::Closed),
                    Some(Message::Binary(_)) => return Ok(End::Binary),
                    Some(Message::Text(text)) => {
                        // Not reading slows an eager client down.
                        if let Some(bucket) = &bucket {
                            let _ = bucket.acquire(1).await;
                        }
                        metrics.messages.add(1);
                        self.publish(name, &text);
                    }
                }
            }
        };
        let send = async {
            let mut lags = 0;
            loop {
                let line = ritsu::select! {
                    members = presence.changed() => match members {
                        Ok(members) => here(&members),
                        Err(_) => return Ok(End::Shutdown),
                    },
                    message = feed.recv() => match message {
                        Ok(message) => {
                            sender.send(message.as_str()).await?;
                            continue;
                        }
                        Err(broadcast::RecvError::Lagged(count)) => {
                            metrics.lagged.add(count);
                            lags += 1;
                            if lags > MAX_LAGS {
                                return Ok(End::TooSlow);
                            }
                            format!("lagged {count}")
                        }
                        Err(broadcast::RecvError::Closed) => return Ok(End::Shutdown),
                    },
                };
                sender.send(line.as_str()).await?;
            }
        };
        let stop = async {
            shutdown.cancelled().await;
            Ok(End::Shutdown)
        };
        let end = match either(stop, either(receive, send)).await {
            Either::Left(end) => end,
            Either::Right(Either::Left(end)) => end,
            Either::Right(Either::Right(end)) => end,
        };
        let end = match end {
            Ok(end) => end,
            Err(error) => {
                // While a send is blocked, nobody looks at the backlog. A
                // client that reads nothing at all therefore ends here.
                if matches!(error, ritsu_ws::Error::SendTimeout) {
                    metrics.evicted.add(1);
                }
                log::event("info", "chat connection failed", &[("error", &error)]);
                return Ok(());
            }
        };
        let frame: CloseFrame = match end {
            End::Closed => return Ok(()),
            End::Shutdown => CloseCode::GOING_AWAY.into(),
            End::Binary => CloseCode::UNSUPPORTED.into(),
            End::TooSlow => {
                metrics.evicted.add(1);
                CloseFrame::new(CloseCode::POLICY, "too slow").expect("a short reason")
            }
        };
        // A peer that is too slow will not answer in time either.
        let _ = receiver.close(frame).await;
        Ok(())
    }
}

fn here(members: &Members) -> String {
    let mut line = format!("here {}", members.len());
    // Bounded, however many clients there are.
    for name in members.values().take(100) {
        line.push(' ');
        line.push_str(name);
    }
    line
}

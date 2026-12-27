//! Opens connections on either runtime, each with its adapter.
use crate::{
    adapters::{Copying, Direct},
    tally::Counted,
    Protocol, Result, Sender, Settings,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use ritsu::io::{PollRead, PollWrite};
use ritsu_compat::{Compat, HyperExecutor};
use ritsu_tls::rustls::{pki_types::CertificateDer, ClientConfig, RootCertStore};
use std::{future::Future, net::SocketAddr, path::Path, sync::Arc};

/// The runtime and the way from its socket to hyper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Variant {
    Tokio,
    /// What ritsu-compat does.
    Ritsu,
    Own(usize),
    Thread(usize),
    Direct(usize),
}
impl Variant {
    /// Such as tokio, ritsu or thread-64, with a size in KiB.
    pub fn parse(name: &str) -> Self {
        let size = |text: &str| text.parse::<usize>().expect("a size in KiB") * 1024;
        match name.split_once('-') {
            None if name == "tokio" => Self::Tokio,
            None if name == "ritsu" => Self::Ritsu,
            Some(("own", most)) => Self::Own(size(most)),
            Some(("thread", most)) => Self::Thread(size(most)),
            Some(("direct", most)) => Self::Direct(size(most)),
            _ => panic!("unknown variant {name}"),
        }
    }
}

#[derive(Clone)]
pub struct Target {
    pub addr: SocketAddr,
    pub protocol: Protocol,
    pub settings: Settings,
    config: Arc<ClientConfig>,
}
impl Target {
    pub fn new(
        port: u16,
        protocol: Protocol,
        settings: Settings,
        certificate: &Path,
    ) -> Result<Self> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(std::fs::read(certificate)?))?;
        // The same configuration for both runtimes.
        let mut config = ritsu_tls::client_config(roots)?;
        config.alpn_protocols = protocol.alpn();
        Ok(Self {
            addr: ([127, 0, 0, 1], port).into(),
            protocol,
            settings,
            config: Arc::new(config),
        })
    }
}

/// Runs work on the workers of one runtime.
pub enum Runtime {
    Tokio(tokio::runtime::Runtime),
    Ritsu(ritsu::Runtime, Vec<HyperExecutor>, Variant),
}
impl Runtime {
    /// The name of a variant. With `+near` at its end, a connection and its
    /// consumer share a worker.
    pub fn new(name: &str, workers: usize) -> Result<Self> {
        let (name, near) = match name.strip_suffix("+near") {
            Some(name) => (name, true),
            None => (name, false),
        };
        let variant = Variant::parse(name);
        if variant == Variant::Tokio {
            let mut builder = tokio::runtime::Builder::new_multi_thread();
            let runtime = builder.worker_threads(workers).enable_all().build()?;
            return Ok(Self::Tokio(runtime));
        }
        let runtime = ritsu::Runtime::new(workers, 4096)?;
        let spawner = || runtime.spawner();
        let executors = if near {
            let executor = |worker| HyperExecutor::on_worker(spawner(), worker);
            (0..workers).map(executor).collect()
        } else {
            vec![HyperExecutor::new(spawner())]
        };
        Ok(Self::Ritsu(runtime, executors, variant))
    }

    /// Run one task on a worker for each number, and wait for all.
    pub fn each<F, T>(&self, count: usize, mut work: impl FnMut(Connect) -> F) -> Vec<T>
    where
        F: Future<Output = Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        match self {
            Self::Tokio(runtime) => {
                let tasks: Vec<_> = (0..count)
                    .map(|_| runtime.spawn(work(Connect::Tokio)))
                    .collect();
                tasks
                    .into_iter()
                    .map(|task| runtime.block_on(task).unwrap().unwrap())
                    .collect()
            }
            Self::Ritsu(runtime, executors, variant) => {
                let spawner = runtime.spawner();
                let tasks: Vec<_> = (0..count)
                    .map(|number| {
                        let worker = number % executors.len();
                        let task = work(Connect::Ritsu(executors[worker].clone(), *variant));
                        let task = match &executors[..] {
                            [_] => spawner.spawn(task),
                            _ => spawner.spawn_on(worker, task),
                        };
                        task.ok().unwrap()
                    })
                    .collect();
                tasks
                    .into_iter()
                    .map(|task| runtime.block_on(task).unwrap().unwrap())
                    .collect()
            }
        }
    }
}

/// Opens connections inside a task.
#[derive(Clone)]
pub enum Connect {
    Tokio,
    Ritsu(HyperExecutor, Variant),
}
impl Connect {
    pub async fn open(&self, target: &Target) -> Result<Sender> {
        let name = "localhost".try_into()?;
        let Target {
            protocol, config, ..
        } = target;
        match self {
            Self::Tokio => {
                let stream = tokio::net::TcpStream::connect(target.addr).await?;
                stream.set_nodelay(true)?;
                let executor = TokioExecutor::new();
                if protocol.tls {
                    let connector = tokio_rustls::TlsConnector::from(config.clone());
                    let stream = connector.connect(name, Counted::socket(stream)).await?;
                    let stream = TokioIo::new(Counted::plain(stream));
                    Sender::open(stream, executor, protocol.http2, target.settings).await
                } else {
                    let stream = TokioIo::new(Counted::socket(stream));
                    Sender::open(stream, executor, protocol.http2, target.settings).await
                }
            }
            Self::Ritsu(executor, variant) => {
                let stream = ritsu::io::TcpStream::connect(target.addr).await?;
                stream.set_nodelay(true)?;
                if protocol.tls {
                    let connector = ritsu_tls::Connector::new(config.clone());
                    let (reader, writer) = stream.into_split();
                    let halves = (Counted::socket(reader), Counted::socket(writer));
                    let stream = connector.connect(name, halves).await?;
                    adapt(Counted::plain(stream), executor, *variant, target).await
                } else {
                    adapt(Counted::socket(stream), executor, *variant, target).await
                }
            }
        }
    }
}

async fn adapt<T>(
    stream: T,
    executor: &HyperExecutor,
    variant: Variant,
    target: &Target,
) -> Result<Sender>
where
    T: PollRead + PollWrite + Unpin + 'static,
{
    let (executor, http2, settings) = (executor.clone(), target.protocol.http2, target.settings);
    match variant {
        Variant::Tokio => unreachable!("this runs on Ritsu"),
        Variant::Ritsu => Sender::open(Compat::new(stream), executor, http2, settings).await,
        Variant::Own(most) => {
            Sender::open(Copying::own(stream, most), executor, http2, settings).await
        }
        Variant::Thread(most) => {
            Sender::open(Copying::thread(stream, most), executor, http2, settings).await
        }
        Variant::Direct(most) => {
            let stream = TokioIo::new(Direct::new(stream, most));
            Sender::open(stream, executor, http2, settings).await
        }
    }
}

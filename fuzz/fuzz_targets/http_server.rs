#![no_main]
#[path = "../../crates/ritsu-http/tests/common/mod.rs"]
mod common;

use common::{within, Script, Step};
use ritsu_http::{proto::Status, Error, Exchange, Response, ServerConfig, ServerConnection};

async fn reply(mut exchange: Exchange<Script>) -> Result<(), Error> {
    let body = exchange.read_to_end(65536).await?;
    exchange.respond(Response::new(Status::OK).body(body)).await
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let (stream, _) = Script::new(data.chunks(127).map(|chunk| Step::Data(chunk.to_vec())));
    let _ = within(ServerConnection::new(stream, ServerConfig::default()).run(&reply));
});

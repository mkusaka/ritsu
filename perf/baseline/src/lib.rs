#[cfg(feature = "proto")]
pub fn prototype_builder(workers: usize) -> ritsu_core_proto::runtime::Builder {
    let builder = ritsu_core_proto::runtime::Builder::new(workers);
    #[cfg(feature = "proto-candidate")]
    let builder = builder
        .replacement_candidate(std::env::var("PROTO_CANDIDATE_LAYOUT").as_deref() == Ok("owned"));
    #[cfg(all(feature = "proto-shards", not(feature = "proto-candidate")))]
    let builder = if std::env::var_os("PROTO_OWN_EVENT_QUEUES").is_some() {
        builder.own_event_queues()
    } else {
        builder
    };
    builder
}

//! Runs the stored inputs of the fuzz targets with the stable compiler. Add an
//! input that made a target fail to its directory in /fuzz/corpus.
#[path = "common/h2_connection.rs"]
mod h2_connection;
#[path = "common/h2_frame.rs"]
mod h2_frame;
#[cfg(feature = "unstable-h3")]
#[path = "common/h3_frame.rs"]
mod h3_frame;
#[cfg(feature = "unstable-h3")]
#[path = "common/h3_request.rs"]
mod h3_request;
#[path = "common/hpack.rs"]
mod hpack;
#[path = "common/properties.rs"]
mod properties;

#[test]
fn stored_fuzz_inputs_hold_every_property() {
    let corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/corpus");
    for (name, run) in properties::TARGETS.into_iter().chain([
        ("h2_connection", h2_connection::exercise as fn(&[u8])),
        ("h2_frame", h2_frame::exercise),
        #[cfg(feature = "unstable-h3")]
        ("h3_frame", h3_frame::exercise),
        #[cfg(feature = "unstable-h3")]
        ("h3_request", h3_request::exercise),
        ("hpack", hpack::exercise),
    ]) {
        let mut count = 0;
        for entry in std::fs::read_dir(format!("{corpus}/{name}")).unwrap() {
            let path = entry.unwrap().path();
            // Shown only if a property fails.
            println!("{}", path.display());
            run(&std::fs::read(&path).unwrap());
            count += 1;
        }
        assert!(count > 0, "no stored input for {name}");
    }
}

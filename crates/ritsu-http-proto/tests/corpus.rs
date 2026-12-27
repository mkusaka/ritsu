//! Runs the stored inputs of the fuzz targets with the stable compiler. Add an
//! input that made a target fail to its directory in /fuzz/corpus.
#[path = "common/properties.rs"]
mod properties;

#[test]
fn stored_fuzz_inputs_hold_every_property() {
    let corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/corpus");
    for (name, run) in properties::TARGETS {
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

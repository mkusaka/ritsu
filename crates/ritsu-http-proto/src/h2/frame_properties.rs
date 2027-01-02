//! A generating model: emit the intended events first, then packetize
//! independently of the parser and feed arbitrary chunks across boundaries.
use super::frame::{Codec, Payload, PREFACE};
use alloc::{vec, vec::Vec};
use proptest::prelude::*;

#[derive(Debug, PartialEq)]
enum Event {
    Settings,
    Data(u32, Vec<u8>),
    Extension(u8),
    Grant(u32),
    Reset(u32),
    Ping([u8; 8]),
}

proptest! {
    #[test]
    fn model_trace(steps in prop::collection::vec((0..5u8,any::<u32>(),0..=255u8,prop::collection::vec(any::<u8>(),0..65)),1..24),
                   chunks in prop::collection::vec(1usize..128,1..16)) {
        let mut bytes = PREFACE.to_vec();
        bytes.extend([0,0,0,4,0,0,0,0,0]);
        let mut expected = vec![(bytes.len(),Event::Settings)];
        for (kind, value, pad, body) in steps {
            let stream = (value & 0x7fff_ffff) | 1;
            let (ty,flags,id,data,event) = match kind {
                0 => {
                    let mut padded = vec![pad];
                    padded.extend(&body);
                    padded.resize(padded.len() + pad as usize,0);
                    (0,8,stream,padded,Event::Data(stream,body))
                }
                1 => (pad.max(17),255,stream,body,Event::Extension(pad.max(17))),
                2 => (8,0,0,stream.to_be_bytes().to_vec(),Event::Grant(stream)),
                3 => (3,0,stream,value.to_be_bytes().to_vec(),Event::Reset(value)),
                _ => (6,0,0,vec![pad;8],Event::Ping([pad;8])),
            };
            bytes.extend(((data.len() as u32) * 256 + ty as u32).to_be_bytes());
            bytes.push(flags);
            bytes.extend((id | 0x8000_0000).to_be_bytes());
            bytes.extend(data);
            expected.push((bytes.len(),event));
        }
        let mut c = Codec::new();
        let mut actual = Vec::new();
        let mut at = 0;
        for count in chunks.into_iter().cycle() {
            let end = bytes.len().min(at+count);
            let (n,result) = c.receive(&bytes[at..end]);
            prop_assert!(n > 0 && n <= end-at);
            at += n;
            if let Some(f) = result.unwrap() {
                let event = match f.payload {
                    Payload::Settings(_) => Event::Settings,
                    Payload::Data(body) => Event::Data(f.stream,body.to_vec()),
                    Payload::Skipped(ty) => Event::Extension(ty),
                    Payload::WindowUpdate(v) => Event::Grant(v),
                    Payload::Reset(code) => Event::Reset(code),
                    Payload::Ping(v) => Event::Ping(v),
                    _ => panic!("unexpected event"),
                };
                actual.push((at,event));
            } else { prop_assert_eq!(at,end); }
            if at == bytes.len() { break; }
        }
        prop_assert_eq!(actual,expected);
        prop_assert_eq!(c.finish(),Ok(()));
    }

    #[test]
    fn committed_suffix(id in 1..=0x7fff_ffffu32, data in prop::collection::vec(any::<u8>(),0..1024), cut in any::<usize>()) {
        let mut c = Codec::new();
        assert!(c.advance(c.pending().len()));
        c.send(0,1,id,&data).unwrap();
        let mut model = ((data.len() as u32) << 8).to_be_bytes().to_vec();
        model.push(1);
        model.extend(id.to_be_bytes());
        model.extend(data);
        let n = cut % (model.len()+1);
        prop_assert!(c.advance(n));
        prop_assert_eq!(c.pending(),&model[n..]);
        prop_assert!(!c.advance(model.len()-n+1));
        prop_assert_eq!(c.pending(),&model[n..]);
    }
}

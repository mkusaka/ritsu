//! Compare the production hexadecimal fold with the former two-pass scanner.
use std::hint::black_box;
use std::time::Instant;

#[allow(dead_code)]
#[path = "../../../crates/ritsu-http/src/proto/plain.rs"]
mod plain;
#[allow(dead_code)]
mod framing {
    macro_rules! framing {
        ($($item:item)*) => { $($item)* };
    }
    include!("../../../crates/ritsu-http/src/proto/framing.rs");
}

fn baseline(line: &[u8]) -> Option<(u64, usize)> {
    let end = line.iter().position(|b| !b.is_ascii_hexdigit());
    let (digits, extension) = line.split_at(end.unwrap_or(line.len()));
    if digits.is_empty() || !matches!(extension, [] | [b';', ..]) {
        return None;
    }
    framing::number(digits, 16).map(|n| (n, digits.len()))
}

fn fused(line: &[u8]) -> Option<(u64, usize)> {
    let (size, end) = framing::chunk_prefix(line);
    size.map(|n| (n, end))
}

fn check(buf: &mut Vec<u8>, remaining: usize) -> usize {
    assert_eq!(baseline(buf), fused(buf), "{buf:?}");
    let mut count = 1;
    if remaining > 0 {
        for &byte in b"0aF9;:, +g\xff" {
            buf.push(byte);
            count += check(buf, remaining - 1);
            buf.pop();
        }
    }
    count
}

fn sample(lines: &[&[u8]], run: impl Fn(&[u8]) -> Option<(u64, usize)>) -> u128 {
    let start = Instant::now();
    for _ in 0..50_000 {
        for line in lines {
            black_box(run(black_box(line)));
        }
    }
    start.elapsed().as_nanos()
}

fn main() {
    println!("prefix decisions matched: {}", check(&mut Vec::new(), 5));
    let cases: &[(&str, &[&[u8]])] = &[
        ("short", &[b"a", b"1", b"3f", b"4000", b"ffff", b"0"]),
        ("extension", &[b"a;name", b"1234;name=value", b"0;k"]),
        ("wide", &[b"FFFFFFFFFFFFFFFF", b"000000000000003a"]),
        ("invalid", &[b"10000000000000000", b"1 ", b";", b"xyz"]),
    ];
    println!("case,round,lines,baseline_ns,fused_ns");
    for &(name, lines) in cases {
        for line in lines {
            assert_eq!(baseline(line), fused(line));
        }
        sample(lines, baseline);
        sample(lines, fused);
        for round in 0..12 {
            let (a, b) = if round % 2 == 0 {
                (sample(lines, baseline), sample(lines, fused))
            } else {
                let b = sample(lines, fused);
                (sample(lines, baseline), b)
            };
            println!("{name},{round},{},{a},{b}", lines.len() * 50_000);
        }
    }
}

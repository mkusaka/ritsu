"""Guard the call sites of the verified HTTP field and chunk folds."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
compact, body = helpers["compact"], helpers["body"]
proto = ROOT / "crates/ritsu-http-proto/src"

# The item loops themselves are now checked in proofs/framing.rs. Guard the
# version, field source and special responses outside the fold as well.
EXPECTED = {
    "fn raw(": "Entries(self.bytes())",
    "fn reserve(": "self.headers.text.reserve_exact(size);",
    "pub(super) fn parse(": """
        if let Some(size) = self.reservation(input) {
            self.incoming.reserve(size);
        }
        let (used, done) = self.feed(input, start)?;
        if done {
            return Ok((used, self.finish(Incoming::new())));
        }
        Ok((used, None))
    """,
    "fn write_head(": """
        #[cfg(feature = "std")]
        let date = (dated && (headers.is_empty() || !headers.contains("date"))).then_some(write_date);
        #[cfg(not(feature = "std"))]
        let date = {
            debug_assert!(!dated);
            None::<fn(&mut Vec<u8>)>
        };
        super::outgoing::write_head(
            out, start, headers.raw(), length, connection.map(str::as_bytes),
            connection == Some("Upgrade"), date,
        )
    """,
    "fn declared_framing(": "super::declared::declared(headers.raw(), version == Version::Http10)",
    "fn request_framing(": "Ok(declared_framing(version, headers)?.unwrap_or(Framing::Length(0)))",
    "fn response_framing(": """
        let tunnel = *method == Method::Connect && (200..300).contains(&head.status.code());
        if *method == Method::Head || head.status.is_bodiless() || tunnel {
            return Ok(Framing::Length(0));
        }
        Ok(declared_framing(head.version, &head.headers)?.unwrap_or(Framing::UntilClose))
    """,
}


def check(source):
    for name, expected in EXPECTED.items():
        if body(source, name) != compact(expected):
            raise ValueError(f"review HTTP field projection for {name}")


source = compact("\n".join((proto / name).read_text() for name in ("parse.rs", "incoming.rs", "scan.rs", "encode.rs")))
check(source)
for old, new in [
    ('Entries(self.bytes())', 'Entries(&[])'),
    ('(headers.is_empty()||!headers.contains("date"))', 'true'),
    ('headers.raw()', 'Entries(&[])'),
    ('reserve_exact(size)', 'reserve_exact(size+1)'),
    ('self.feed(input,start)', 'self.feed(&input[1..],start)'),
    ('ifdone{', 'if!done{'),
    ('connection.map(str::as_bytes)', 'None'),
    ('dated&&(headers.is_empty()||!headers.contains("date"))', 'dated'),
    ('debug_assert!(!dated)', 'debug_assert!(dated)'),
    ('version==Version::Http10', 'false'),
    ('Method::Connect', 'Method::Get'),
    ('Method::Head', 'Method::Get'),
    ('head.status.is_bodiless()', 'false'),
    ('Framing::UntilClose', 'Framing::Length(0)'),
]:
    try:
        check(source.replace(old, new))
    except ValueError:
        continue
    raise ValueError(f"accepted HTTP field mutation at {old}")
print("Checked HTTP framing calls and rejected fourteen mutations.")


def check_chunk(src):
    expected = """
        let (number, end) = chunk_prefix(line);
        #[cfg(verus_only)]
        proof! { prefix_end(line@,end as int,number); }
        let size = number.ok_or(ParseError::InvalidChunkSize)?;
        let extension = &line[end..];
        #[cfg(verus_only)]
        proof! { if extension.len() == 0 { super::extensions::empty(extension@); } }
        if !extension.is_empty() && !valid_extensions(extension) {
            return Err(ParseError::InvalidChunkExtension);
        }
        Ok((size, extension.len()))
    """
    if body(src, "fn chunk_size(") != compact(expected):
        raise ValueError("review HTTP chunk size and extension split")


chunk = compact((proto / "body.rs").read_text())
check_chunk(chunk)
for old, new in [
    ("chunk_prefix(line)", "chunk_prefix(&line[1..])"),
    ("&line[end..]", "&line[end+1..]"),
    ("!extension.is_empty()", "extension.is_empty()"),
    ("!valid_extensions(extension)", "false"),
    ("Ok((size,extension.len()))", "Ok((size,0))"),
]:
    try:
        check_chunk(chunk.replace(old, new))
    except ValueError:
        continue
    raise ValueError(f"accepted HTTP chunk mutation at {old}")
print("Checked the extension boundary and rejected five mutations.")

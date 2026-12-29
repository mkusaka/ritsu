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
    "fn raw(": "Entries(&self.text[..self.end])",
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


source = compact((proto / "parse.rs").read_text() + (proto / "incoming.rs").read_text())
check(source)
for old, new in [
    ('Entries(&self.text[..self.end])', 'Entries(&self.text[..0])'),
    ('headers.raw()', 'Entries(&[])'),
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
print("Checked HTTP framing calls and rejected seven mutations.")


def check_chunk(src):
    expected = """
        let (number, end) = chunk_prefix(line);
        #[cfg(verus_only)]
        proof! { prefix_end(line@,end as int,number); }
        let size = number.ok_or(ParseError::InvalidChunkSize)?;
        let extension = &line[end..];
        if !valid_extensions(extension) {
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
    ("!valid_extensions(extension)", "false"),
    ("Ok((size,extension.len()))", "Ok((size,0))"),
]:
    try:
        check_chunk(chunk.replace(old, new))
    except ValueError:
        continue
    raise ValueError(f"accepted HTTP chunk mutation at {old}")
print("Checked the extension boundary and rejected four mutations.")

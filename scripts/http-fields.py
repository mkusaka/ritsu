"""Check that HTTP framing clients still cover the decoder's field order."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
compact, body = helpers["compact"], helpers["body"]

EXPECTED = {
    "fn declared_framing(": r"""
    let length = content_length(headers)?;
    match boundary(
        length,
        headers.contains("transfer-encoding"),
        version == Version::Http10,
    ) {
        Boundary::Plain => return Ok(length.map(Framing::Length)),
        Boundary::Ambiguous => return Err(ParseError::AmbiguousLength),
        Boundary::InvalidVersion => return Err(ParseError::InvalidTransferEncoding),
        Boundary::CheckCoding => (),
    }
    let mut state = Coding::Start;
    for value in headers.get_all("transfer-encoding") {
        for token in value.split(|&b| b == b',').map(trim) {
            let chunked = token.eq_ignore_ascii_case(b"chunked");
            state = coding_step(state, chunked || is_token(token), chunked);
            if matches!(state, Coding::Invalid) {
                return Err(ParseError::InvalidTransferEncoding);
            }
        }
    }
    match state {
        Coding::Chunked => Ok(Some(Framing::Chunked)),
        Coding::Unsupported => Err(ParseError::UnsupportedTransferEncoding),
        _ => Err(ParseError::InvalidTransferEncoding),
    }
    """,
    "fn content_length(": r"""
    let mut length = None;
    for value in headers
        .get_all("content-length")
        .flat_map(|value| value.split(|&b| b == b','))
    {
        let value = number(trim(value), 10).ok_or(ParseError::InvalidContentLength)?;
        if !consistent(length, value) {
            return Err(ParseError::ConflictingContentLength);
        }
        length = Some(value);
    }
    Ok(length)
    """,
}


def check(source):
    for name, expected in EXPECTED.items():
        if body(source, name) != compact(expected):
            raise ValueError(f"review HTTP field projection for {name}")


source = compact((ROOT / "crates/ritsu-http-proto/src/parse.rs").read_text())
check(source)
for old, new in [
    ('headers.get_all("transfer-encoding")', 'headers.get_all("transfer-encoding").take(1)'),
    ('chunked||is_token(token)', 'true'),
    ('letmutstate=Coding::Start;', 'letmutstate=Coding::Other;'),
    ('version==Version::Http10', 'false'),
    ('number(trim(value),10)', 'number(trim(value),16)'),
    ('!consistent(length,value)', 'false'),
    ('headers.get_all("content-length")', 'headers.get_all("content-length").take(1)'),
]:
    try:
        check(source.replace(old, new))
    except ValueError:
        continue
    raise ValueError(f"accepted HTTP field mutation at {old}")
print("Checked HTTP field loops and rejected seven mutations.")


def check_chunk(src):
    expected = """
        let (number, end) = chunk_prefix(line);
        let size = number.ok_or(ParseError::InvalidChunkSize)?;
        let extension = &line[end..];
        if !valid_extensions(extension) {
            return Err(ParseError::InvalidChunkExtension);
        }
        Ok((size, extension.len()))
    """
    if body(src, "fn chunk_size(") != compact(expected):
        raise ValueError("review HTTP chunk size and extension split")


proto = ROOT / "crates/ritsu-http-proto/src"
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

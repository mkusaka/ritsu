//! Entry point attributes for Ritsu. Use them through the `macros` feature
//! of the `ritsu` crate as `#[ritsu::main]` and `#[ritsu::test]`.
//!
//! The annotated function moves unchanged into a synchronous function of the
//! same signature, so types, `?` and diagnostics behave as written.
#![forbid(unsafe_code)]

use proc_macro::{Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree};

/// Run an async function to completion on the calling thread.
///
/// The body may hold non-Send values. Without arguments it runs on a new
/// `LocalExecutor` and starts no worker threads. Create a `ritsu::Runtime`
/// inside the body for parallel work.
///
/// `workers` starts a `ritsu::Runtime` with that many worker threads and
/// default options, then passes the body to `Runtime::block_on`. The body and
/// its tasks submit work through `ritsu::runtime::Spawner::current`. When the
/// body returns, the runtime cancels unfinished tasks and joins its workers.
/// The function panics if a worker thread cannot start. Use
/// `ritsu::Runtime::builder` for other options.
///
/// ```
/// #[ritsu::main]
/// async fn main() -> std::io::Result<()> {
///     ritsu::time::sleep(std::time::Duration::from_millis(1)).await;
///     Ok(())
/// }
/// ```
///
/// ```
/// #[ritsu::main(workers = 2)]
/// async fn main() {
///     let runtime = ritsu::runtime::Spawner::current().unwrap();
///     let task = runtime.spawn(async { 42 }).unwrap();
///     assert_eq!(task.await, Ok(42));
/// }
/// ```
#[proc_macro_attribute]
pub fn main(args: TokenStream, item: TokenStream) -> TokenStream {
    match argument(args, "workers", "expected `workers = <positive integer>`") {
        Ok(None) => expand(item, false, LOCAL, None),
        Ok(Some(count)) => {
            let runner = format!(
                "::ritsu::Runtime::builder().workers({count}).build()\
                 .expect(\"failed to start the runtime\").block_on"
            );
            expand(item, false, &runner, None)
        }
        Err((span, message)) => error(span, message),
    }
}

const LOCAL: &str = "::ritsu::LocalExecutor::new().run_until";

/// Run an async function as a unit test on a new `LocalExecutor`.
///
/// `timeout_ms` optionally bounds the test. On expiry the test future is
/// dropped and the test panics. A poll that blocks its thread cannot be
/// interrupted. Other attributes such as `#[should_panic]` and `#[ignore]`
/// apply as usual.
///
/// ```
/// #[ritsu::test(timeout_ms = 5000)]
/// async fn yields() {
///     ritsu::coop::yield_now().await;
/// }
/// ```
#[proc_macro_attribute]
pub fn test(args: TokenStream, item: TokenStream) -> TokenStream {
    const USAGE: &str = "expected `timeout_ms = <positive integer>`";
    match argument(args, "timeout_ms", USAGE) {
        Ok(limit) => expand(item, true, LOCAL, limit.map(Literal::u64_suffixed)),
        Err((span, message)) => error(span, message),
    }
}

type Failure = (Span, &'static str);

/// Parse nothing or `name = <positive integer>` with an optional comma.
fn argument(
    args: TokenStream,
    expected: &str,
    usage: &'static str,
) -> Result<Option<u64>, Failure> {
    let mut args = args.into_iter();
    let Some(name) = args.next() else {
        return Ok(None);
    };
    if name.to_string() != expected {
        return Err((name.span(), usage));
    }
    match (args.next(), args.next()) {
        (Some(TokenTree::Punct(equals)), Some(TokenTree::Literal(value)))
            if equals.as_char() == '=' =>
        {
            let digits = value.to_string().replace('_', "");
            let Some(number) = digits.parse::<u64>().ok().filter(|&n| n > 0) else {
                return Err((value.span(), usage));
            };
            match args.next() {
                Some(TokenTree::Punct(comma)) if comma.as_char() == ',' => {}
                Some(extra) => return Err((extra.span(), usage)),
                None => {}
            }
            if let Some(extra) = args.next() {
                return Err((extra.span(), usage));
            }
            Ok(Some(number))
        }
        _ => Err((name.span(), usage)),
    }
}

/// Split `attributes visibility async fn name() -> Output { body }`.
fn expand(item: TokenStream, is_test: bool, runner: &str, limit: Option<Literal>) -> TokenStream {
    let tokens: Vec<TokenTree> = item.into_iter().collect();
    let start = tokens.windows(2).position(|pair| {
        matches!(&pair[0], TokenTree::Ident(word) if word.to_string() == "async")
            && matches!(&pair[1], TokenTree::Ident(word) if word.to_string() == "fn")
    });
    let Some(start) = start else {
        let span = tokens.first().map_or_else(Span::call_site, TokenTree::span);
        return error(span, "expected an async function");
    };
    let (Some(name), Some(arguments), Some(TokenTree::Group(body))) =
        (tokens.get(start + 2), tokens.get(start + 3), tokens.last())
    else {
        return error(
            tokens[start].span(),
            "expected an async function with a body",
        );
    };
    match arguments {
        TokenTree::Group(list)
            if list.delimiter() == Delimiter::Parenthesis && list.stream().is_empty() => {}
        other => {
            return error(
                other.span(),
                "the function must have no generics or arguments",
            )
        }
    }
    if body.delimiter() != Delimiter::Brace {
        return error(body.span(), "expected a function body");
    }

    let call: TokenStream = [name.clone(), arguments.clone()].into_iter().collect();
    let run = match limit {
        None => call,
        Some(millis) => {
            let mut inner = path("::core::time::Duration::from_millis");
            inner.extend([group(
                Delimiter::Parenthesis,
                TokenTree::from(millis).into(),
            )]);
            inner.extend([punct(',')]);
            inner.extend(call);
            let mut wrapped: TokenStream = [word("async")].into_iter().collect();
            let mut block = path("::ritsu::time::timeout");
            block.extend([group(Delimiter::Parenthesis, inner)]);
            block.extend(path(".await.expect(\"test timed out\")"));
            wrapped.extend([group(Delimiter::Brace, block)]);
            wrapped
        }
    };
    let mut outer: TokenStream = tokens[start..].iter().cloned().collect();
    outer.extend(path(runner));
    outer.extend([group(Delimiter::Parenthesis, run)]);

    let mut result = TokenStream::new();
    if is_test {
        result.extend(path("#[::core::prelude::v1::test]"));
    }
    // Attributes and visibility stay on the synchronous function.
    result.extend(tokens[..start].iter().cloned());
    result.extend(tokens[start + 1..tokens.len() - 1].iter().cloned());
    result.extend([group(Delimiter::Brace, outer)]);
    result
}

fn path(source: &str) -> TokenStream {
    source.parse().expect("valid internal tokens")
}
fn word(name: &str) -> TokenTree {
    Ident::new(name, Span::call_site()).into()
}
fn punct(value: char) -> TokenTree {
    Punct::new(value, Spacing::Alone).into()
}
fn group(delimiter: Delimiter, stream: TokenStream) -> TokenTree {
    Group::new(delimiter, stream).into()
}
fn error(span: Span, message: &str) -> TokenStream {
    let mut tokens = path("::core::compile_error!");
    let text = TokenTree::from(Literal::string(message));
    tokens.extend([group(Delimiter::Parenthesis, text.into()), punct(';')]);
    tokens
        .into_iter()
        .map(|mut token| {
            token.set_span(span);
            token
        })
        .collect()
}

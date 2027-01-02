//! `#[tasks::test]`, which takes the place of `#[tokio::test]`.
use proc_macro::{Delimiter, Group, Ident, Span, TokenStream, TokenTree};

/// The async function is a test that `tasks::simulated` runs.
#[proc_macro_attribute]
pub fn test(_: TokenStream, item: TokenStream) -> TokenStream {
    let mut tokens: Vec<TokenTree> = item.into_iter().collect();
    let is_async = |t: &TokenTree| matches!(t, TokenTree::Ident(i) if i.to_string() == "async");
    let (Some(at), Some(TokenTree::Group(body))) = (tokens.iter().position(is_async), tokens.pop())
    else {
        panic!("#[tasks::test] stands before an async function");
    };
    tokens.remove(at);
    let mut run: TokenStream = "::tasks::simulated".parse().unwrap();
    let mut work: TokenStream = TokenTree::from(Ident::new("async", Span::call_site())).into();
    work.extend([TokenTree::from(body)]);
    run.extend([TokenTree::from(Group::new(Delimiter::Parenthesis, work))]);
    let mut all: TokenStream = "#[::core::prelude::v1::test]".parse().unwrap();
    all.extend(tokens);
    all.extend([TokenTree::from(Group::new(Delimiter::Brace, run))]);
    all
}

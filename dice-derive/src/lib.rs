//! Procedural macros for the dice-rs crate.
//!
//! This crate provides the [`dice_event`] attribute macro for implementing
//! the `DiceEvent` trait on event structs.

use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, spanned::Spanned, Expr, Fields, Item};

/// Derive the `DiceEvent` trait for an event struct.
///
/// This attribute macro implements `DiceEvent` for the annotated struct,
/// setting its `ID` constant to the provided event type ID.
///
/// # Usage
///
/// ```ignore
/// use dice_rs::{DiceEvent, TypeId};
/// use dice_derive::dice_event;
///
/// // For unit structs (marker events with no payload):
/// #[repr(C)]
/// #[derive(Copy, Clone, Debug)]
/// #[dice_event(EVENT_THREAD_START)]
/// pub struct ThreadStartEvent;
///
/// // For structs with fields:
/// #[repr(C)]
/// #[derive(Copy, Clone, Debug)]
/// #[dice_event(EVENT_MALLOC)]
/// pub struct MallocEvent {
///     pub size: usize,
///     pub ret: *const (),
/// }
/// ```
///
/// # Behavior
///
/// - **Unit structs**: The macro implements `fallback()` to return `Some(&Self)`,
///   allowing dice to pass null pointers for marker events. This is safe because
///   unit structs have no fields to read.
///
/// - **Structs with fields**: The macro uses the default `fallback()` implementation
///   which returns `None`. If dice passes a null pointer for such an event,
///   `from_raw` will return `None`.
///
/// # Requirements
///
/// The struct should be marked `#[repr(C)]` to ensure memory layout compatibility
/// with dice's C event structures.
///
/// # Parameters
///
/// - `event_id`: An expression that evaluates to a `TypeId` (typically a constant
///   from `dice_rs::events::raw`, e.g., `raw::EVENT_MALLOC`).
#[proc_macro_attribute]
pub fn dice_event(attr: TokenStream, item: TokenStream) -> TokenStream {
    let id_expr = parse_macro_input!(attr as Expr);

    let input = parse_macro_input!(item as Item);

    let (ident, generics, _where_clause, is_unit) = match &input {
        Item::Struct(s) => {
            let ident = s.ident.clone();
            let generics = s.generics.clone();
            let (_, _, where_clause) = generics.split_for_impl();
            let is_unit = matches!(s.fields, Fields::Unit);
            (ident, s.generics.clone(), where_clause.cloned(), is_unit)
        }
        _ => {
            let err = syn::Error::new(
                input.span(),
                "#[dice_event(...)] can only be used on structs",
            );
            return err.to_compile_error().into();
        }
    };

    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    let impl_tokens = if is_unit {
        quote! {
            impl #impl_generics DiceEvent for #ident #ty_generics #where_clause {
                const ID: TypeId = (#id_expr) as TypeId;

                fn fallback<'a>() -> ::core::option::Option<&'a mut Self> {
                    ::core::option::Option::None
                }
            }
        }
    } else {
        quote! {
            impl #impl_generics DiceEvent for #ident #ty_generics #where_clause {
                const ID: TypeId = (#id_expr) as TypeId;
            }
        }
    };

    TokenStream::from(quote! {
        #input
        #impl_tokens
    })
}


/// Normalize symbolic chain and event paths for the generated Roll route
/// macro. Keep the original expressions/types for compile-time ID checks.
/// This accepts invisible groups introduced by forwarding expr/ty fragments
/// through macro_rules!, unlike matching an ident in macro_rules! itself.
#[doc(hidden)]
#[proc_macro]
pub fn dice_route_tokens(input: TokenStream) -> TokenStream {
    use proc_macro2::{Delimiter, TokenTree};
    use syn::{Type, Expr};

    fn expand(input: proc_macro2::TokenStream) -> syn::Result<proc_macro2::TokenStream> {
        let span = proc_macro2::Span::call_site();
        let mut args = input.into_iter();
        let mut group = || match args.next() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => Ok(g.stream()),
            _ => Err(syn::Error::new(span, "expected parenthesized Roll route argument")),
        };
        let dispatch = group()?;
        let chain = group()?;
        let slot = group()?;
        let event = group()?;
        let condition = group()?;
        let handler = group()?;
        if args.next().is_some() {
            return Err(syn::Error::new(span, "unexpected Roll route argument"));
        }

        fn chain_name(expr: &Expr) -> Option<&syn::Ident> {
            match expr {
                Expr::Group(g) => chain_name(&g.expr),
                Expr::Paren(p) => chain_name(&p.expr),
                Expr::Path(p) if p.qself.is_none() => p.path.segments.last().map(|s| &s.ident),
                _ => None,
            }
        }
        fn event_name(ty: &Type) -> Option<&syn::Ident> {
            match ty {
                Type::Group(g) => event_name(&g.elem),
                Type::Paren(p) => event_name(&p.elem),
                Type::Path(p) if p.qself.is_none() => p.path.segments.last().map(|s| &s.ident),
                _ => None,
            }
        }
        let chain_expr: Expr = syn::parse2(chain.clone())?;
        let event_type: Type = syn::parse2(event.clone())?;
        let chain_ident = chain_name(&chain_expr).ok_or_else(||
            syn::Error::new_spanned(&chain_expr, "declared Roll subscriptions need a Chain variant"))?;
        let event_ident = event_name(&event_type).ok_or_else(||
            syn::Error::new_spanned(&event_type, "declared Roll subscriptions need a named event type"))?;

        Ok(quote! {
            #dispatch! {
                #slot, #chain_ident, #event_ident,
                #chain, #event, #condition, #handler
            }
        })
    }

    match expand(input.into()) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

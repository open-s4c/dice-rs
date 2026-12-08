//! Typed subscription macros and Roll binding implementations.

// Only slot constants and route-to-symbol mappings are generated. Both binding
// modes use the same mapping from the final Roll header.
include!(concat!(env!("OUT_DIR"), "/roll_subscriptions.rs"));

/// Create a callback and subscribe it to a dice event chain.
///
/// This macro provides a safe way to register Rust callbacks with dice's C pubsub system.
/// It handles the FFI boundary, type safety, and lifetime management automatically.
///
/// # Syntax
///
/// ```ignore
/// subscribe_scoped!(chain, priority, |event: &EventType, metadata| {
///     // callback body
///     DiceResult::Ok
/// });
/// ```
///
/// # Safety Mechanism
///
/// The macro uses a **guard pattern** to enforce safety at compile time. The guard is a
/// type annotation that the callback body must satisfy:
///
/// ```ignore
/// let _guard: fn(&$t, &mut Metadata) -> DiceResult = |$e, $m| $body;
/// ```
///
/// This provides two critical guarantees:
///
/// 1. **No variable capture**: A `fn` pointer cannot capture local variables from the
///    enclosing scope. Closures that capture variables cannot coerce to `fn` pointers,
///    causing a compile-time error. This prevents use-after-free bugs if the callback
///    were to outlive captured data.
///
/// 2. **Correct types and lifetimes**: The body must use exactly `&$t` and `&mut Metadata`
///    with their natural (inferred) lifetimes. Without this guard, one could shadow these
///    bindings with incorrect types or artificially extended lifetimes (e.g., transmuting
///    to `&'static mut Metadata`), which would be undefined behavior.
///
/// The guard itself is never executed at runtime - it exists solely to trigger compile-time
/// type checking.
///
/// # Panics
///
/// Panics if `priority <= 4`. Priorities 1-4 are reserved for dice-internal use.
///
/// # Example
///
/// ```ignore
/// use dice_rs::{subscribe_scoped, Chain, DiceResult, events::MallocEvent};
///
/// let result = subscribe_scoped!(Chain::CaptureAfter, 10, |ev: &MallocEvent, _mt| {
///     println!("malloc({}) = {:?}", ev.size, ev.ret);
///     DiceResult::Ok
/// });
/// ```
#[macro_export]
macro_rules! subscribe_scoped {
    ($chain:expr, $prio:expr, |$e:ident: Option<&mut $t:ty>, $m:ident| $body:block) => {{
        assert!($prio > 4, "Priority must be greater than 4 (1-4 are reserved for dice internals)");
        $crate::__dice_trampoline!(__trampoline, |$e: Option<&mut $t>, $m| $body);
        unsafe {
            $crate::raw::dice_rs_subscribe(
                $chain, <$t as $crate::DiceEvent>::ID, Some(__trampoline), $prio,
            )
        }
    }};
}

/// Define the typed ABI trampoline shared by linked and dynamic subscribers.
#[doc(hidden)]
#[macro_export]
macro_rules! __dice_trampoline {
    ($name:ident, |$e:ident: Option<&mut $t:ty>, $m:ident| $body:block) => {
        // A noncapturing function pointer checks the callback's lifetimes.
        const _: fn(Option<&mut $t>, &mut $crate::Metadata) -> $crate::DiceResult =
            |mut $e: Option<&mut $t>, $m: &mut $crate::Metadata| $body;

        #[inline]
        unsafe extern "C" fn $name(
            chain: $crate::Chain,
            _ty: $crate::TypeId,
            event: *mut core::ffi::c_void,
            md: *mut $crate::Metadata,
        ) -> $crate::DiceResult {
            let __chain = chain;
            let mut $e = unsafe { <$t as $crate::DiceEvent>::from_raw(event.cast()) };
            let Some($m) = (unsafe { md.as_mut() }) else {
                return $crate::DiceResult::Invalid;
            };
            $body
        }
    };
}

/// Create a callback and subscribe it to dice.
/// this is a convenience macro over `subscribe_scoped` which allows usage in global scope
/// and subscribes at startup of the program using a startup constructors.
/// `Once` ensures numeric-priority registration happens only once.
///
/// Use `slot NAME` instead of a numeric priority for an exact declared Roll
/// route. DICE_RS_BINDING selects static or dynamic binding for named slots.
/// A static handler evaluates its activation condition at invocation; a
/// dynamic subscriber evaluates it at registration.
#[macro_export]
macro_rules! subscribe {
    // Declared Roll slots: binding selected by dice-rs/build.rs. The
    // normalizer accepts paths even through forwarded expr/ty fragments.
    ($chain:expr, slot $slot:ident, $cond:expr, |$e:ident: Option<&mut $t:ty>, $m:ident| $body:block) => {
        const _: () = {
            $crate::__dice_trampoline!(__trampoline, |$e: Option<&mut $t>, $m| $body);
            $crate::dice_route_tokens!(
                ($crate::__dice_declared_route) ($chain) ($slot) ($t) ($cond) (__trampoline)
            );
        };
    };
    ($chain:expr, slot $slot:ident, |$e:ident: Option<&mut $t:ty>, $m:ident| $body:block) => {
        $crate::subscribe!($chain, slot $slot, true, |$e: Option<&mut $t>, $m| $body);
    };

    // A numeric expression retains the dynamic API, including extension slots.
    ($chain:expr, $slot:expr, $cond:expr, |$e:ident: Option<&mut $t:ty>, $m:ident| $body:block) => {
        const _: () = {
            #[allow(non_snake_case)]
            #[::ctor::ctor]
            fn __dice_subscribe_ctor() {
                if !$cond {
                    return;
                }
                use std::sync::Once;
                static INIT: Once = Once::new();

                INIT.call_once(|| {
                    let _ = $crate::subscribe_scoped!($chain, $slot, |$e: Option<&mut $t>, $m| $body);
                });
            }
        };
    };

    ($chain:expr, $slot:expr, |$e:ident: Option<&mut $t:ty>, $m:ident| $body:block) => {
        $crate::subscribe!($chain, $slot, true, |$e: Option<&mut $t>, $m| $body);
    };
}

/// Check the resolved IDs even when the route was selected by symbolic names.
#[doc(hidden)]
#[macro_export]
macro_rules! __dice_bind {
    ($slot:literal, $chain_id:literal, $event_id:literal,
     $symbol:literal, [$($bound:literal)?],
     $chain:expr, $event:ty, $condition:expr, $handler:ident) => {
        const _: () = {
            assert!(($chain as $crate::ChainId) == $chain_id);
            assert!(<$event as $crate::DiceEvent>::ID == $event_id);
        };
        $crate::__dice_bind_impl!($slot, $symbol, [$($bound)?],
            $chain, $event, $condition, $handler);
    };
}

// The cfg selects which macro definition dice-rs exports. It is deliberately
// outside the macro body: downstream crates need no matching cfg flag.
#[cfg(dice_static)]
#[doc(hidden)]
#[macro_export]
macro_rules! __dice_bind_impl {
    ($slot:literal, $symbol:literal, [$($bound:literal)?],
     $chain:expr, $event:ty, $condition:expr, $handler:ident) => {
        #[unsafe(export_name = $symbol)]
        pub unsafe extern "C" fn __dice_linked(
            chain: $crate::Chain,
            ty: $crate::TypeId,
            event: *mut core::ffi::c_void,
            md: *mut $crate::Metadata,
        ) -> $crate::DiceResult {
            if !($condition) {
                return $crate::DiceResult::Ok;
            }
            unsafe { $handler(chain, ty, event, md) }
        }

        $(
            #[unsafe(export_name = $bound)]
            pub extern "C" fn __dice_bound() -> bool {
                true
            }
        )?
    };
}

#[cfg(not(dice_static))]
#[doc(hidden)]
#[macro_export]
macro_rules! __dice_bind_impl {
    ($slot:literal, $symbol:literal, [$($bound:literal)?],
     $chain:expr, $event:ty, $condition:expr, $handler:ident) => {
        #[::ctor::ctor]
        fn __dice_register() {
            if !($condition) {
                return;
            }
            let result = unsafe {
                $crate::raw::dice_rs_subscribe(
                    $chain, <$event as $crate::DiceEvent>::ID, Some($handler), $slot,
                )
            };
            assert_eq!(result, 0, "Dice declared subscription failed");
        }
    };
}

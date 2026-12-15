#![cfg(feature = "roll-subscription-test")]

use dice_rs::{Chain, DiceEvent, DiceResult, Metadata, events::RsTestEvent, subscribe};
use std::sync::atomic::{AtomicUsize, Ordering};

static SEEN: AtomicUsize = AtomicUsize::new(0);

// Exercise exactly the expr/ty forwarding used by downstream handler lists.
macro_rules! observer {
    ($chain:expr, $event:ty) => {
        subscribe!($chain, slot TEST_OBSERVER, |_event: Option<&mut $event>, meta| {
            if dice_rs::thread::self_id(meta) != 0 {
                SEEN.fetch_add(1, Ordering::SeqCst);
            }
            DiceResult::Ok
        });
    };
}

observer!(Chain::CaptureEvent, dice_rs::events::RsTestEvent);

// An extension must follow the configured slot in both binding modes.
subscribe!(Chain::CaptureEvent, 9000, |_event: Option<&mut RsTestEvent>, _meta| {
    if SEEN.load(Ordering::SeqCst) == 1 {
        SEEN.store(2, Ordering::SeqCst);
    } else {
        SEEN.store(usize::MAX, Ordering::SeqCst);
    }
    DiceResult::Ok
});

#[test]
fn declared_then_extension() {
    // Metadata contains a boolean and a zero-sized marker. A zero value is
    // valid for the initial interceptor publication; self supplies its own
    // metadata to capture handlers.
    let mut md = unsafe { std::mem::MaybeUninit::<Metadata>::zeroed().assume_init() };
    unsafe {
        dice_rs::raw::ps_publish(
            Chain::InterceptEvent, RsTestEvent::ID, std::ptr::null(), &mut md,
        );
    }
    assert_eq!(SEEN.load(Ordering::SeqCst), 2);
}

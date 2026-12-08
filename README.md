# dicers
Rust wrapper for Dice

> [!NOTE]
> [Dice](https://github.com/open-s4c/dice) is a lightweight, extensible C framework for capturing and distributing execution events in multithreaded programs. Designed for low overhead and high flexibility, Dice enables powerful tooling for runtime monitoring, concurrency testing, and deterministic replay using a modular publish-subscribe (pubsub) architecture.

## use
build the object file and link

build and run the record example
```
gcc -std=c11 -O1 -g -pthread -fsanitize=thread tests/atomic_stable.c -o tests/atomic_stable
cargo build && cc -shared  -Wl,--whole-archive target/debug/librecorder.a -Wl,--no-whole-archive -o target/debug/librecorder.so && TSANO_LIBDIR=target/debug ./dice/deps/tsano/tsano LD_PRELOAD=target/debug/librecorder.so ./tests/atomic_stable
```

## run examples:

> [!WARNING]
> when compiling with clang, we additionally require `-shared-libsan`

for llvm these flags may also be nice if only atomics are of focus for interception
```
-mllvm -tsan-instrument-memory-accesses=0
```

### malloc_exmaple:
simplest malloc test case
```
gcc -std=c11 -O1 -g tests/malloc_example.c -o tests/malloc_example
cc -shared  -Wl,--whole-archive target/debug/libdice_rs.a -Wl,--no-whole-archive -o target/debug/libdice.so

LD_PRELOAD=target/debug/libdice.so ./tests/malloc_example
```

### atomic_racecon
race condition
```
g++ -std=c++17 -O1 -g -fsanitize=thread -fno-omit-frame-pointer -pthread tests/atomic_racecon.cc -o tests/atomic_racecon
```

### atomic_stable
tests atomic operations and thread shedules while keeping the result stable
```
gcc -std=c11 -O1 -g -pthread -fsanitize=thread tests/atomic_stable.c -o tests/atomic_stable
```



### Declared Roll subscriptions

Declare the slot and exact routes in your Roll configuration, for example:

```scheme
(module observer
  (after (dice self))
  (subscribes (CHAIN_CAPTURE_EVENT EVENT_SELF_INIT)))
```

Use the generated slot name (without the `SLOT_` prefix):

```rust
subscribe!(Chain::CaptureEvent, slot OBSERVER,
    |_event: Option<&mut SelfInitEvent>, _meta| { DiceResult::Ok });
```

`DICE_RS_BINDING=dynamic` (default) registers the typed trampoline in the
declared slot using a constructor. `DICE_RS_BINDING=static` exports the
corresponding strong Roll handler and binding marker, without registration.
The binding implementation is selected when dice-rs itself is compiled, so all
crates using that build receive the same macro implementation. Dynamic
mode requires callback-enabled slots. Subscriptions are unconditional in both
modes; put application-specific activation checks in the callback body.
Static handlers must be safe before any constructors run. Link all needed Rust objects
(e.g. whole-archive when embedding a Rust staticlib); callback-disabled slots
additionally require a linked implementation.

Named slots and event paths must identify exact declared routes. The generated
macro checks their numeric IDs against the types. Existing numeric priority
subscriptions and `subscribe_scoped!` remain dynamic, including extension
callbacks; extensions run after the generated dispatch sequence. Static binding
does not make such callbacks available before their registration.

Use one consistent final Roll configuration for the runtime and all Rust crates.

//! Generate Rust bindings for exact subscription routes from the same
//! generated Roll header used by the C runtime. No numeric IDs are maintained
//! in the Rust source and no downstream source scanning is needed.

use std::{
    collections::{BTreeMap, BTreeSet},
    env, error::Error, fmt::Write, fs, path::Path,
};
use regex::Regex;

pub fn generate(header: &Path) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=roll_subscriptions.rs");
    println!("cargo:rerun-if-changed=autogen.rs");

    let out = std::path::PathBuf::from(env::var("OUT_DIR")?);
    let source = fs::read_to_string(header)?;
    let bindings = fs::read_to_string(out.join("bindings.rs"))?;
    let constants: BTreeMap<String, u32> = Regex::new(r"(?m)^#define (\w+) (\d+)\s*$")?
        .captures_iter(&source)
        .map(|c| Ok((c[1].to_owned(), c[2].parse::<u32>()?)))
        .collect::<Result<_, std::num::ParseIntError>>()?;
    // Only the six Chain variants currently exposed by dice-rs.
    let chains: BTreeMap<u32, &str> = [
        ("CHAIN_INTERCEPT_EVENT", "InterceptEvent"),
        ("CHAIN_INTERCEPT_BEFORE", "InterceptBefore"),
        ("CHAIN_INTERCEPT_AFTER", "InterceptAfter"),
        ("CHAIN_CAPTURE_EVENT", "CaptureEvent"),
        ("CHAIN_CAPTURE_BEFORE", "CaptureBefore"),
        ("CHAIN_CAPTURE_AFTER", "CaptureAfter"),
    ].into_iter().filter_map(|(name, variant)| constants.get(name).map(|id| (*id, variant))).collect();
    let slots: BTreeMap<u32, &str> = constants.iter()
        .filter_map(|(name, id)| name.strip_prefix("SLOT_").map(|name| (*id, name)))
        .collect();
    // Use the event types actually produced by bindgen/autogen, including
    // aliases and marker events, rather than guessing a Rust type from an ID.
    let mut events: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let event_types = Regex::new(r"(?s)#\[dice_event\(raw::(EVENT_\w+)\)\].*?\bpub struct (\w+)")?;
    event_types
        .captures_iter(&bindings)
        .filter_map(|c| constants.get(&c[1]).map(|id| (*id, c[2].to_owned())))
        .for_each(|(id, name)| {
            events.entry(id).or_default().insert(name);
        });

    let mut generated = String::from("// Generated from the final Roll header.\npub mod slots {\n");
    slots
        .iter()
        .try_for_each(|(id, name)| writeln!(generated, "    pub const {name}: i32 = {id};"))?;
    generated.push_str("}\n");
    generated.push_str("#[doc(hidden)]\n#[macro_export]\nmacro_rules! __dice_declared_route {\n");
    let routes = Regex::new(r"(?m)^#define dice_subscribes_(\d+)_(\d+)_(\d+) 1\s*$")?;
    let callbacks = constants.get("DICE_CALLBACKS") == Some(&1);
    let routes = routes
        .captures_iter(&source)
        .map(|c| Ok((c[1].parse::<u32>()?, c[2].parse::<u32>()?, c[3].parse::<u32>()?)))
        .collect::<Result<Vec<_>, std::num::ParseIntError>>()?;

    let mut seen = BTreeSet::new();
    routes
        .into_iter()
        // Typed subscriptions match exact routes, not untyped wildcards.
        .filter_map(|(chain, event, slot)| {
            Some((chain, event, slot, *chains.get(&chain)?, events.get(&event)?, *slots.get(&slot)?))
        })
        .flat_map(|(chain, event, slot, chain_name, event_names, slot_name)| {
            event_names.iter().map(move |event_name| {
                (chain, event, slot, chain_name, event_name, slot_name)
            })
        })
        .filter(|(_, _, _, chain_name, event_name, slot_name)| {
            seen.insert((*slot_name, *chain_name, *event_name))
        })
        .try_for_each(|(chain, event, slot, chain_name, event_name, slot_name)| {
            let bound = callbacks
                .then(|| format!("\"dice_bound_{chain}_{event}_{slot}\""))
                .unwrap_or_default();

            // The generated macro is only a lookup table; the binding
            // implementations live in src/subscription.rs.
            writeln!(
                generated,
                "    ({slot_name}, {chain_name}, {event_name}, $chain:expr, $event:ty, $handler:ident) => {{\n        $crate::__dice_bind!({slot}, {chain}, {event}, \"dice_slot_{chain}_{event}_{slot}\", [{bound}], $chain, $event, $handler);\n    }};"
            )
        })?;
    generated.push_str(r#"    ($slot:ident, $chain:ident, $event:ident, $($rest:tt)*) => {
        compile_error!(concat!("undeclared Roll subscription: ", stringify!($slot), " / ", stringify!($chain), " / ", stringify!($event)));
    };
}
"#);
    fs::write(out.join("roll_subscriptions.rs"), generated)?;
    Ok(())
}

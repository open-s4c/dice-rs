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
    let constants: BTreeMap<&str, u32> = Regex::new(r"(?m)^#define (\w+) (\d+)\s*$")?
        .captures_iter(&source)
        .map(|c| Ok((c.get(1).unwrap().as_str(), c[2].parse::<u32>()?)))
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
    let mut events: BTreeMap<u32, BTreeSet<&str>> = BTreeMap::new();
    let event_types = Regex::new(r"(?s)#\[dice_event\(raw::(EVENT_\w+)\)\].*?\bpub struct (\w+)")?;
    event_types
        .captures_iter(&bindings)
        .filter_map(|c| constants.get(&c[1]).map(|id| (*id, c.get(2).unwrap().as_str())))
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
    let mut seen = BTreeSet::new();
    routes
        .captures_iter(&source)
        .try_for_each(|c| -> Result<(), Box<dyn Error>> {
            let chain = c[1].parse::<u32>()?;
            let event = c[2].parse::<u32>()?;
            let slot = c[3].parse::<u32>()?;

            // Typed subscriptions match exact routes, not untyped wildcards.
            let (Some(&chain_name), Some(event_names), Some(&slot_name)) =
                (chains.get(&chain), events.get(&event), slots.get(&slot))
            else {
                return Ok(());
            };

            event_names
                .iter()
                .filter(|&&event_name| seen.insert((slot_name, chain_name, event_name)))
                .try_for_each(|event_name| {
                    // Write directly to the generated source, without a
                    // temporary string for the optional binding marker.
                    write!(
                        generated,
                        "    ({slot_name}, {chain_name}, {event_name}, $chain:expr, $event:ty, $handler:ident) => {{\n        $crate::__dice_bind!({slot}, {chain}, {event}, \"dice_slot_{chain}_{event}_{slot}\", ["
                    )?;
                    if callbacks {
                        write!(generated, "\"dice_bound_{chain}_{event}_{slot}\"")?;
                    }
                    writeln!(generated, "], $chain, $event, $handler);\n    }};")
                })?;
            Ok(())
        })?;
    generated.push_str(r#"    ($slot:ident, $chain:ident, $event:ident, $($rest:tt)*) => {
        compile_error!(concat!("undeclared Roll subscription: ", stringify!($slot), " / ", stringify!($chain), " / ", stringify!($event)));
    };
}
"#);
    fs::write(out.join("roll_subscriptions.rs"), generated)?;
    Ok(())
}

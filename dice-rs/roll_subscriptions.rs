//! Generate Rust bindings for exact subscription routes from the same
//! generated Roll header used by the C runtime. No numeric IDs are maintained
//! in the Rust source and no downstream source scanning is needed.

use std::{
    collections::{BTreeMap, BTreeSet},
    env, error::Error, fmt::Write, fs, path::Path,
};
use regex::Regex;

pub fn generate(header: &Path) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=DICE_RS_BINDING");
    println!("cargo:rerun-if-changed=roll_subscriptions.rs");
    println!("cargo:rerun-if-changed=autogen.rs");
    let binding = match env::var("DICE_RS_BINDING") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => "dynamic".into(),
        Err(err) => return Err(err.into()),
    };
    if !matches!(binding.as_str(), "static" | "dynamic") {
        return Err(format!("invalid DICE_RS_BINDING={binding:?}; expected static or dynamic").into());
    }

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
    for c in event_types.captures_iter(&bindings) {
        if let Some(id) = constants.get(&c[1]) {
            events.entry(*id).or_default().insert(c[2].to_owned());
        }
    }

    let mut generated = String::from("// Generated from the final Roll header.\npub mod slots {\n");
    for (id, name) in &slots {
        writeln!(generated, "    pub const {name}: i32 = {id};")?;
    }
    generated.push_str("}\n");
    generated.push_str("#[doc(hidden)]\n#[macro_export]\nmacro_rules! __dice_declared_route {\n");
    let routes = Regex::new(r"(?m)^#define dice_subscribes_(\d+)_(\d+)_(\d+) 1\s*$")?;
    let mut seen = BTreeSet::new();
    for c in routes.captures_iter(&source) {
        let chain: u32 = c[1].parse()?;
        let event: u32 = c[2].parse()?;
        let slot: u32 = c[3].parse()?;
        // Rust's typed subscriptions are exact-event subscriptions. A wildcard
        // static handler needs a different, untyped API.
        if let (Some(chain_name), Some(event_names), Some(slot_name)) =
            (chains.get(&chain), events.get(&event), slots.get(&slot))
        {
            for event_name in event_names {
                if !seen.insert((*slot_name, *chain_name, event_name.clone())) {
                    continue;
                }
                writeln!(generated, "    ({slot_name}, {chain_name}, {event_name}, $chain:expr, $event:ty, $condition:expr, $handler:ident) => {{")?;
                writeln!(generated, "        const _: () = {{ assert!(($chain as $crate::ChainId) == {chain}); assert!(<$event as $crate::DiceEvent>::ID == {event}); }};")?;
                if binding == "static" {
                    writeln!(generated, "        #[unsafe(export_name = \"dice_slot_{chain}_{event}_{slot}\")]")?;
                    generated.push_str(r#"        pub unsafe extern "C" fn __dice_linked(
            chain: $crate::Chain, ty: $crate::TypeId,
            event: *mut core::ffi::c_void, md: *mut $crate::Metadata,
        ) -> $crate::DiceResult {
            if !($condition) { return $crate::DiceResult::Ok; }
            unsafe { $handler(chain, ty, event, md) }
        }
"#);
                    if constants.get("DICE_CALLBACKS") == Some(&1) {
                        writeln!(generated, "        #[unsafe(export_name = \"dice_bound_{chain}_{event}_{slot}\")]")?;
                        generated.push_str("        pub extern \"C\" fn __dice_bound() -> bool { true }\n");
                    }
                } else {
                    generated.push_str("        #[::ctor::ctor]\n        fn __dice_register() {\n");
                    generated.push_str("            if !($condition) { return; }\n");
                    writeln!(generated, "            let result = unsafe {{ $crate::raw::dice_rs_subscribe($chain, <$event as $crate::DiceEvent>::ID, Some($handler), {slot}) }};")?;
                    generated.push_str("            assert_eq!(result, 0, \"Dice declared subscription failed\");\n        }\n");
                }
                generated.push_str("    };\n");
            }
        }
    }
    generated.push_str(r#"    ($slot:ident, $chain:ident, $event:ident, $($rest:tt)*) => {
        compile_error!(concat!("undeclared Roll subscription: ", stringify!($slot), " / ", stringify!($chain), " / ", stringify!($event)));
    };
}
"#);
    fs::write(out.join("roll_subscriptions.rs"), generated)?;
    Ok(())
}

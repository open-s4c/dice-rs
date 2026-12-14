use ar::GnuBuilder;
use std::{
    env,
    error::Error,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
};
use serde_json::Value;

mod autogen;
mod roll_subscriptions;

fn main() -> Result<(), Box<dyn Error>> {
    configure_binding()?;

    // C compilation and Rust bindgen must consume the same Roll header.
    println!("cargo:rerun-if-env-changed=DICE_ROLL_HEADER");
    let header = if env::var_os("CARGO_FEATURE_MANUAL_LINK").is_some() {
        let header = PathBuf::from(env::var("DICE_ROLL_HEADER")?).canonicalize()?;
        println!("cargo:rerun-if-changed={}", header.display());
        header
    } else {
        build_dice()?
    };
    if !header.is_file() {
        return Err(format!("Dice Roll header not found: {}", header.display()).into());
    }
    autogen::generate(Some(&header));
    roll_subscriptions::generate(&header)?;
    build_roll_subscription_shim(&header)?;
    build_dice_plugin("shim")?;
    Ok(())
}

/// Select the exported macro definition when compiling dice-rs, not when
/// expanding it in a downstream crate.
fn configure_binding() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=DICE_RS_BINDING");
    println!("cargo:rustc-check-cfg=cfg(dice_static)");
    match env::var("DICE_RS_BINDING") {
        Ok(binding) if binding == "static" => println!("cargo:rustc-cfg=dice_static"),
        Ok(binding) if binding == "dynamic" => {}
        Err(env::VarError::NotPresent) => {}
        Ok(binding) => {
            return Err(format!("invalid DICE_RS_BINDING={binding:?}; expected static or dynamic").into());
        }
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

/// The C shim is compiled against the same Roll header as the runtime. It
/// passes DICE_CONFIG_ID to the strict ABI subscription entry point, avoiding
/// cross-configuration subscriptions from Rust.
fn build_roll_subscription_shim(header: &Path) -> Result<(), Box<dyn Error>> {
    let manifest_dir = get_manifest_dir();
    let dice_src = manifest_dir.join("..").join("dice");
    cc::Build::new()
        .file(manifest_dir.join("roll_subscription.c"))
        .include(header.parent().ok_or("missing Roll header directory")?)
        .include(dice_src.join("include"))
        .include(dice_src.join("deps").join("libvsync").join("include"))
        .define("_GNU_SOURCE", None)
        .flag_if_supported("-std=c11")
        .compile("dice_roll_subscription");
    println!("cargo:rerun-if-changed=roll_subscription.c");
    Ok(())
}

/// Obtain the exact artifacts of a CMake target in the selected build profile.
/// The File API index references the current codemodel, which in turn references
/// the target's JSON file. Do not glob object files or guess object file names.
fn cmake_artifacts(
    build_dir: &Path,
    target_name: &str,
    target_type: &str,
    mut visit: impl FnMut(PathBuf),
) -> Result<(), Box<dyn Error>> {
    let reply_dir = build_dir.join(".cmake/api/v1/reply");
    let index = fs::read_dir(&reply_dir)?
        .try_fold(None, |latest: Option<PathBuf>, entry| {
            let path = entry?.path();
            let is_index = path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("index-") && name.ends_with(".json"));
            Ok::<_, std::io::Error>(
                if is_index && latest.as_ref().is_none_or(|current| &path > current) {
                    Some(path)
                } else {
                    latest
                },
            )
        })?
        .ok_or("CMake File API reply index not found")?;

    let read_json = |path: &Path| -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_reader(File::open(path)?)?)
    };
    let index = read_json(&index)?;
    let model_file = index["reply"]["codemodel-v2"]["jsonFile"]
        .as_str()
        .ok_or("CMake File API codemodel v2 reply not found")?;
    let model = read_json(&reply_dir.join(model_file))?;
    let config = model["configurations"]
        .as_array()
        .and_then(|configs| {
            configs.iter().find(|config| config["name"].as_str() == Some(cmake_profile()))
        })
        .ok_or_else(|| format!("CMake configuration {} not found", cmake_profile()))?;
    let target = config["targets"]
        .as_array()
        .and_then(|targets| {
            targets.iter().find(|target| target["name"].as_str() == Some(target_name))
        })
        .ok_or_else(|| format!("CMake target {target_name} not found"))?;
    let target_file = target["jsonFile"].as_str().ok_or("CMake target JSON file not found")?;
    let target = read_json(&reply_dir.join(target_file))?;
    if target["type"].as_str() != Some(target_type) {
        return Err(format!("Unexpected CMake target type for {target_name}: {}", target["type"]).into());
    }
    let artifacts = target["artifacts"]
        .as_array()
        .ok_or_else(|| format!("No CMake artifacts listed for {target_name}"))?;

    artifacts.iter().try_for_each(|artifact| {
        let path = artifact["path"].as_str().ok_or("Missing CMake artifact path")?;
        let path = build_dir.join(path);
        if !path.is_file() {
            return Err(format!("CMake artifact not found: {}", path.display()).into());
        }
        visit(path);
        Ok(())
    })
}

/// Select build targets independently of the Roll configuration.
fn selected_targets() -> Vec<String> {
    const PREFIX: &str = "dice-roll-";

    println!("cargo:rerun-if-env-changed=DICE_MODULES");
    let configured = env::var("DICE_MODULES").unwrap_or_default();

    let builtin = [
        "cxa", "malloc", "memcpy", "mman", "pthread_cond", "pthread_create",
        "pthread_mutex", "pthread_rwlock", "self", "sem", "stacktrace", "tsan",
    ]
    .into_iter()
    .filter(|module| env::var_os(format!("CARGO_FEATURE_DICE_{}", module.to_uppercase())).is_some());

    let external = configured
        .split(';')
        .map(str::trim)
        .map(|module| module.strip_prefix("dice_").or_else(|| module.strip_prefix("dice-")).unwrap_or(module))
        .filter(|module| !module.is_empty());

    builtin
        .chain(external)
        .fold(vec!["dice-roll-core".to_owned()], |mut targets, module| {
            let normalized = || module.chars().map(|c| if c == '-' { '_' } else { c });
            if !targets[1..].iter().any(|target| target[PREFIX.len()..].chars().eq(normalized())) {
                // Allocate only the final target name, after deduplication.
                let mut target = String::with_capacity(PREFIX.len() + module.len());
                target.push_str(PREFIX);
                target.extend(normalized());
                targets.push(target);
            }
            targets
        })
}

/// Build the configured Dice core and selected module targets.
fn build_dice() -> Result<PathBuf, Box<dyn Error>> {
    let manifest_dir = get_manifest_dir();
    let dice_src = manifest_dir.join("..").join("dice");
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let dice_out = out_dir.join("dice");
    let build_root = dice_out.join("build");

    // Request the codemodel before CMake configures. A dedicated native build
    // directory keeps this query and its replies separate from the shim.
    let query_dir = build_root.join(".cmake/api/v1/query");
    fs::create_dir_all(&query_dir)?;
    File::create(query_dir.join("codemodel-v2"))?;

    let mut cfg = config_cmake(&dice_src)?;
    cfg.out_dir(&dice_out);
    let targets = selected_targets();

    // Configure the project once. The selected modules are build targets,
    // not part of the CMake cache or the generated Roll configuration.
    cfg.build_target(&targets[0]).build();
    cfg.always_configure(false);
    targets.iter().skip(1).for_each(|target| {
        cfg.build_target(target).build();
    });

    let header = build_root.join("dice-roll-core-dice").join("dice.h");
    if !header.is_file() {
        return Err(format!("Dice Roll header was not generated: {}", header.display()).into());
    }
    let mut paths = Vec::new();
    targets.iter().try_for_each(|target| {
        cmake_artifacts(&build_root, target, "OBJECT_LIBRARY", |path| paths.push(path))
    })?;
    if paths.is_empty() {
        return Err("Dice Roll produced no runtime object files".into());
    }
    let lib_dir = out_dir.join("lib");
    fs::create_dir_all(&lib_dir)?;
    let archive = File::create(lib_dir.join("libdice.a"))?;
    let names = paths.iter()
        .map(|p| p.file_name().expect("object filename").as_encoded_bytes().to_vec())
        .collect();
    let mut ar = GnuBuilder::new(archive, names);
    paths.into_iter().try_for_each(|path| ar.append_path(path))?;
    drop(ar);
    let status = Command::new("ranlib")
        .arg(lib_dir.join("libdice.a"))
        .status()?;
    if !status.success() {
        return Err("ranlib failed for the rolled Dice archive".into());
    }
    println!("cargo:rustc-link-search={}", lib_dir.display());

    cfg.build_target("tsano").build();
    let mut tsano = None;
    cmake_artifacts(&build_root, "tsano", "SHARED_LIBRARY", |path| {
        if tsano.is_none() && matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("libtsano.so" | "libtsano.dylib")
        ) {
            tsano = Some(path);
        }
    })?;
    let tsano = tsano.ok_or("Could not locate the built libtsano shared library")?;
    fs::copy(
        &tsano,
        out_dir.join("..").join("..").join("..").join(tsano.file_name().ok_or("Missing tsano filename")?),
    )?;
    println!("cargo:rerun-if-changed={}", dice_src.display());
    Ok(header)
}

fn cmake_profile() -> &'static str {
    if env::var("PROFILE").as_deref() == Ok("release") {
        "Release"
    } else {
        "Debug"
    }
}

fn config_cmake(path: &Path) -> Result<cmake::Config, Box<dyn Error>> {
    let mut cfg = cmake::Config::new(path);
    cfg.profile(cmake_profile())
        .define("DICE_ALLOC_STRICT_ALIGN8", "ON")
        .define("CMAKE_POSITION_INDEPENDENT_CODE", "ON")
        .define("DICE_LTO", if cfg!(feature = "lto") { "ON" } else { "OFF" })
        .define(
            "DICE_INTERPOSE_MEMCPY",
            if cfg!(feature = "interpose-memcpy") { "ON" } else { "OFF" },
        );

    let log_level = [
        (cfg!(feature = "log-debug"), "DEBUG"),
        (cfg!(feature = "log-info"), "INFO"),
        (cfg!(feature = "log-fatal"), "FATAL"),
    ]
    .into_iter()
    .find_map(|(enabled, level)| enabled.then_some(level));

    if let Some(level) = log_level {
        cfg.define("DICE_LOG_LEVEL", level);
    }

    let sanitizer = [
        (cfg!(feature = "san-thread"), "thread"),
        (cfg!(feature = "san-address"), "address"),
        (cfg!(feature = "san-undefined"), "undefined"),
    ]
    .into_iter()
    .find_map(|(enabled, sanitizer)| enabled.then_some(sanitizer))
    .unwrap_or_default();

    cfg.define("DICE_SANITIZER", sanitizer);

    let cmake_env_vars = [
        ("DICE_C_COMPILER", "CMAKE_C_COMPILER"),
        ("DICE_CXX_COMPILER", "CMAKE_CXX_COMPILER"),
        ("DICE_MEMPOOL_SIZE", "DICE_MEMPOOL_SIZE"),
        ("DICE_MEMSET", "DICE_MEMSET"),
        ("DICE_MODULE_DIRS", "DICE_MODULE_DIRS"),
        ("DICE_ROLL_CONFIG", "DICE_ROLL_CONFIG"),
        ("DICE_ROLL_IMPORTS", "DICE_ROLL_IMPORTS"),
        ("DICE_ROLL_IMPORT_PATHS", "DICE_ROLL_IMPORT_PATHS"),
    ];

    cmake_env_vars
        .into_iter()
        .inspect(|(var, _)| println!("cargo:rerun-if-env-changed={var}"))
        .map(|(var, key)| (var, key, env::var_os(var)))
        .map(|(var, key, value)| {
            match var {
                "DICE_ROLL_CONFIG" => value
                    .map(PathBuf::from)
                    .unwrap_or_else(|| get_manifest_dir().join("roll.dice"))
                    .canonicalize()
                    .inspect(|path| println!("cargo:rerun-if-changed={}", path.display()))
                    .map(|path| Some(path.into_os_string())),
                // Clear stale CMake cache entries when an override is removed.
                "DICE_MODULE_DIRS" | "DICE_ROLL_IMPORT_PATHS" | "DICE_ROLL_IMPORTS" => {
                    Ok(Some(value.unwrap_or_default()))
                }
                _ => Ok(value),
            }
            .map(|value| value.map(|value| (key, value)))
        })
        .filter_map(Result::transpose)
        .try_for_each(|result| {
            result.map(|(key, value)| {
                cfg.define(key, value);
            })
        })?;

    env::var("DICE_MODULE_DIRS")
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .for_each(|dir| println!("cargo:rerun-if-changed={dir}"));

    // CMake tracks Roll's import graph during its own incremental build.
    // Cargo must also rerun the build script when an import root changes.
    env::var("DICE_ROLL_IMPORT_PATHS")
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|root| !root.is_empty())
        .map(|root| root.split_once('=').map_or(root, |(_, path)| path))
        .for_each(|path| println!("cargo:rerun-if-changed={path}"));

    Ok(cfg)
}

fn build_dice_plugin(plugin_name: &str) -> Result<(), Box<dyn Error>> {
    let manifest_dir = get_manifest_dir();
    let plugin_dir = manifest_dir.join(plugin_name);
    let mut cfg = config_cmake(&plugin_dir)?;
    // Do not let the shim reconfigure the runtime's native build directory.
    let plugin_out_dir = cfg
        .out_dir(PathBuf::from(env::var("OUT_DIR")?).join(plugin_name))
        .define("LOG_PREFIX", "\"dice-rs: \"")
        .build_target(plugin_name)
        .build();

    println!(
        "cargo:rustc-link-search={}",
        plugin_out_dir.join("build").display()
    );

    println!("cargo:rerun-if-changed={}", plugin_dir.display());
    let dice_src = manifest_dir.join("..").join("dice");
    println!(
        "cargo:rerun-if-changed={}",
        dice_src.join("include").display()
    );

    Ok(())
}

pub fn get_manifest_dir() -> PathBuf {
    PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("Cargo sets this environment variable"))
}

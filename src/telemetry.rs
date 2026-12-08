use tracing_subscriber::{EnvFilter, fmt};

/// Initialise structured logging. `RUST_LOG` overrides the defaults.
pub fn init(verbose: bool) {
    let default = if verbose {
        "hilo=debug,info"
    } else {
        "hilo=info,warn"
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    let _ = fmt().with_env_filter(filter).with_target(false).try_init();
}

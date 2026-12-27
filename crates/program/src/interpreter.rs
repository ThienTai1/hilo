//! QuickJS context setup, script evaluation, and the JavaScript prelude.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use rquickjs::{Ctx, Exception, Function, Value as JsValue};

use super::bridge::Bridge;
use super::helpers::{classify_js_error, failure_error, js_to_json, render_result};
use super::text::{truncate_bytes, truncate_prefix};
use super::{Cancellation, Limits, Output, ProgramError};

#[allow(clippy::too_many_arguments)]
pub(super) fn run_in_context<'js>(
    ctx: &Ctx<'js>,
    script: &str,
    tools: &[&str],
    bridge: &Bridge,
    limits: &Limits,
    cancellation: &Arc<dyn Cancellation>,
    started: Instant,
    blocked_ms: &Arc<AtomicU64>,
) -> Result<Output, ProgramError> {
    let named: Arc<Vec<String>> = Arc::new(tools.iter().map(|name| (*name).to_string()).collect());
    let printed = Arc::new(Mutex::new(String::new()));

    {
        let bridge = bridge.clone();
        let named = Arc::clone(&named);
        let call = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  name: String,
                  arguments: JsValue<'js>|
                  -> rquickjs::Result<String> {
                if !named.iter().any(|tool| tool == &name) {
                    let message = format!("unknown tool '{name}'; available: {}", named.join(", "));
                    return Err(Exception::throw_message(&ctx, &message));
                }
                let arguments = js_to_json(&ctx, &arguments)
                    .map_err(|message| Exception::throw_message(&ctx, &message))?;
                if !arguments.is_object() {
                    return Err(Exception::throw_message(
                        &ctx,
                        "tool arguments must be a JSON object",
                    ));
                }
                bridge
                    .call(&name, arguments)
                    .map_err(|message| Exception::throw_message(&ctx, &message))
            },
        )
        .map_err(|error| ProgramError::failed(format!("failed to install tool bridge: {error}")))?;
        ctx.globals().set("__hilo_call", call).map_err(|error| {
            ProgramError::failed(format!("failed to install tool bridge: {error}"))
        })?;
    }

    {
        let printed = Arc::clone(&printed);
        let cap = limits.max_output_bytes.saturating_mul(2);
        let print = Function::new(ctx.clone(), move |text: String| {
            if let Ok(mut buffer) = printed.lock() {
                let room = cap.saturating_sub(buffer.len());
                if room > 0 {
                    let piece = truncate_prefix(&text, room);
                    buffer.push_str(piece);
                    if buffer.len() < cap {
                        buffer.push('\n');
                    }
                }
            }
        })
        .map_err(|error| {
            ProgramError::failed(format!("failed to install print handler: {error}"))
        })?;
        ctx.globals().set("__hilo_print", print).map_err(|error| {
            ProgramError::failed(format!("failed to install print handler: {error}"))
        })?;
    }

    let names_json = serde_json::to_string(tools)
        .map_err(|error| ProgramError::failed(format!("failed to describe tools: {error}")))?;
    let prelude = PRELUDE.replace("__HILO_TOOLS__", &names_json);
    if let Err(error) = ctx.eval::<JsValue, _>(prelude) {
        let failure = classify_js_error(ctx, error);
        return Err(ProgramError::failed(format!(
            "failed to initialise script runtime: {}",
            failure.message
        )));
    }

    let value = match ctx.eval::<JsValue, _>(script) {
        Ok(value) => value,
        Err(error) => {
            let failure = classify_js_error(ctx, error);
            if failure.syntax {
                // A bare script cannot use top-level `return`; a wrapped one
                // cannot end with a bare expression. Accept whichever style
                // the model wrote without re-running any side effects.
                let wrapped = format!("(function () {{\n{script}\n}})()");
                match ctx.eval::<JsValue, _>(wrapped) {
                    Ok(value) => value,
                    Err(inner) => {
                        let inner = classify_js_error(ctx, inner);
                        let message = if inner.syntax {
                            format!("script failed to compile:\n{}", failure.message)
                        } else {
                            inner.message
                        };
                        return Err(failure_error(
                            message,
                            cancellation,
                            started,
                            blocked_ms,
                            limits,
                        ));
                    }
                }
            } else {
                return Err(failure_error(
                    failure.message,
                    cancellation,
                    started,
                    blocked_ms,
                    limits,
                ));
            }
        }
    };

    let mut text = String::new();
    if let Ok(buffer) = printed.lock() {
        let buffer = buffer.trim_end();
        if !buffer.is_empty() {
            text.push_str(buffer);
            text.push('\n');
        }
    }
    let rendered = render_result(ctx, &value);
    if !rendered.trim().is_empty() {
        text.push_str(&rendered);
    }
    if text.trim().is_empty() {
        text.push_str("(the script returned no output)");
    }

    Ok(Output {
        text: truncate_bytes(&text, limits.max_output_bytes),
        calls: bridge.calls.load(Ordering::Relaxed),
    })
}

/// Script-side prelude. It removes the raw Rust bridge globals and the clock,
/// then installs only `tool`, the per-tool functions, and `print`/`console`.
/// Must run before model-authored code and must not fetch anything.
const PRELUDE: &str = r#"(function () {
  "use strict";
  const names = __HILO_TOOLS__;
  const known = new Set(names);
  const rawCall = globalThis.__hilo_call;
  const rawPrint = globalThis.__hilo_print;
  delete globalThis.__hilo_call;
  delete globalThis.__hilo_print;
  delete globalThis.Date;

  const format = (value) => {
    if (typeof value === "string") return value;
    try {
      const json = JSON.stringify(value);
      return json === undefined ? String(value) : json;
    } catch (_) {
      return String(value);
    }
  };
  const print = (...args) => rawPrint(args.map(format).join(" "));
  globalThis.print = print;
  globalThis.console = Object.freeze({
    log: print,
    info: print,
    warn: print,
    error: print,
    debug: print
  });

  const call = (name, args) => rawCall(name, args === undefined ? {} : args);
  globalThis.tool = function (name, args) {
    if (!known.has(name)) {
      throw new Error("unknown tool '" + String(name) + "'; available: " + names.join(", "));
    }
    return call(name, args);
  };

  const helpers = {
    read(path, limit) {
      const args = { path };
      if (limit !== undefined) args.limit = limit;
      return call("read", args);
    },
    write(path, content) {
      return call("write", { path, content });
    },
    edit(path, oldText, newText) {
      return call("edit", { path, old_string: oldText, new_string: newText });
    },
    bash(command) {
      return call("bash", { command });
    },
    web_search(query, max_results) {
      const args = { query };
      if (max_results !== undefined) args.max_results = max_results;
      return call("web_search", args);
    },
    web_fetch(url, format) {
      const args = { url };
      if (format !== undefined) args.format = format;
      return call("web_fetch", args);
    }
  };

  for (const name of names) {
    const helper = Object.prototype.hasOwnProperty.call(helpers, name) ? helpers[name] : null;
    if (helper) {
      globalThis[name] = function (first, ...rest) {
        if (
          rest.length === 0 &&
          first !== null &&
          typeof first === "object" &&
          !Array.isArray(first)
        ) {
          return call(name, first);
        }
        return helper(first, ...rest);
      };
    } else {
      globalThis[name] = function (args) {
        return call(name, args);
      };
    }
  }
})();"#;

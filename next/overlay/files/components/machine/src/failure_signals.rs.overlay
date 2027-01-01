//! Failure observation for already-decided Machine outcomes. These helpers
//! neither retry an effect nor turn an uncertain result into success.
use signal_codes::{DiscardReason, SignalCode, io_cause, record_failure};

fn cause(error: &anyhow::Error) -> String {
    if let Some(io) = error.downcast_ref::<std::io::Error>() {
        io_cause(io)
    } else if let Some(json) = error.downcast_ref::<serde_json::Error>() {
        format!("json_{:?}", json.classify())
    } else {
        // anyhow context and Display may contain paths, identities or content.
        crate::logs::failure_reason(error).into()
    }
}

pub(crate) fn report(error: &anyhow::Error, code: SignalCode, phase: &'static str) {
    record_failure(code, phase, &cause(error));
}

pub(crate) fn observe<T>(result: anyhow::Result<T>, code: SignalCode, phase: &'static str) {
    if let Err(error) = result {
        report(&error, code, phase);
    }
}

pub(crate) fn observed<T>(
    result: anyhow::Result<T>,
    code: SignalCode,
    phase: &'static str,
) -> anyhow::Result<T> {
    result.inspect_err(|error| report(error, code, phase))
}

pub(crate) fn observe_io<T>(result: std::io::Result<T>, code: SignalCode, phase: &'static str) {
    if let Err(error) = result {
        if error.kind() == std::io::ErrorKind::NotFound {
            signal_codes::discard(Err::<(), _>(error), DiscardReason::ExpectedAbsence);
        } else {
            record_failure(code, phase, &io_cause(&error));
        }
    }
}

/// Runner-only: record the bounded cause in the configured Machine store
/// without initializing capture in the single-threaded PID init helper.
#[cfg(target_os = "linux")]
pub(crate) fn report_standalone(
    directory: &std::path::Path,
    code: SignalCode,
    phase: &'static str,
    classified: &str,
) {
    if let Err(error) =
        crate::logs::append_standalone_failure(directory.to_owned(), code, phase, classified)
    {
        // Preserve the existing stderr fallback when the diagnostic store
        // itself cannot accept a record; never include an error's Display.
        use std::io::Write as _;
        let sink = cause(&error);
        signal_codes::discard(
            writeln!(
                std::io::stderr(),
                "event_name={} phase={phase} error_kind={classified} evidence_sink={sink}",
                code.as_str()
            ),
            DiscardReason::ChannelClosed,
        );
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn observed_standalone<T>(
    result: anyhow::Result<T>,
    code: SignalCode,
    phase: &'static str,
    directory: &std::path::Path,
) -> anyhow::Result<T> {
    result.inspect_err(|error| report_standalone(directory, code, phase, &cause(error)))
}
#[cfg(target_os = "linux")]
pub(crate) fn observe_standalone<T>(
    result: anyhow::Result<T>,
    code: SignalCode,
    phase: &'static str,
    directory: &std::path::Path,
) {
    if let Err(error) = result {
        report_standalone(directory, code, phase, &cause(&error));
    }
}

//! OS signal handling.
//!
//! The first Ctrl+C or SIGTERM cancels the shared [`CancellationToken`], which
//! starts a graceful shutdown. A second signal exits immediately.

use tokio_util::sync::CancellationToken;

/// Waits for Ctrl+C or, on Unix, SIGTERM.
pub async fn signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "failed to listen for Ctrl+C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => tracing::info!("received Ctrl+C"),
        () = terminate => tracing::info!("received SIGTERM"),
    }
}

/// Spawns a task that cancels `token` on the first signal and exits the
/// process on the second one.
pub fn spawn_signal_handler(token: CancellationToken) {
    tokio::spawn(async move {
        signal().await;
        tracing::info!("shutting down gracefully, send the signal again to force exit");
        token.cancel();

        signal().await;
        tracing::warn!("second signal received, exiting immediately");
        std::process::exit(130);
    });
}

//! HTTP server with graceful shutdown.

use std::future::IntoFuture;
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// Serves `router` until `shutdown` is cancelled, then waits up to `grace`
/// for in-flight requests before returning.
pub async fn serve(
    router: Router,
    addr: SocketAddr,
    shutdown: CancellationToken,
    grace: Duration,
) -> io::Result<()> {
    let listener = TcpListener::bind(addr).await?;
    tracing::info!(addr = %listener.local_addr()?, "http server listening");

    let signal = shutdown.clone();
    // ConnectInfo<SocketAddr> gives handlers and middleware the peer address.
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(listener, service)
        .with_graceful_shutdown(async move { signal.cancelled().await })
        .into_future();
    let mut server = std::pin::pin!(server);

    tokio::select! {
        result = &mut server => return result,
        () = shutdown.cancelled() => {}
    }

    match tokio::time::timeout(grace, server).await {
        Ok(result) => {
            tracing::info!("http server stopped");
            result
        }
        Err(_) => {
            tracing::warn!(
                grace_secs = grace.as_secs(),
                "graceful shutdown timed out, dropping remaining connections"
            );
            Ok(())
        }
    }
}

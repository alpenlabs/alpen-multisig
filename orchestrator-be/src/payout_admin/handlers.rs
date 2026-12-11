use super::*;
use auth::Auth;
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};

/// Mounts the challenge, session verification, bundle and Past routes on the shared service.
pub fn router(service: Arc<Service>) -> Router {
    Router::new()
        .route(CHALLENGE, post(auth::challenge))
        .route(VERIFY, post(auth::verify))
        .route(BUNDLES, post(receive).get(list))
        .route(PAST, get(past))
        .with_state(service)
}

async fn list(_: Auth, State(service): State<Arc<Service>>) -> Result<Json<Vec<BundleFile>>> {
    Ok(Json(service.list().await?))
}

async fn past(_: Auth, State(service): State<Arc<Service>>) -> Result<Json<Vec<PastTransaction>>> {
    Ok(Json(service.past().await?))
}

async fn receive(
    _: Auth,
    State(service): State<Arc<Service>>,
    Json(file): Json<BundleFile>,
) -> Result<Json<BundleFile>> {
    Ok(Json(service.receive(file, SystemTime::now()).await?))
}
